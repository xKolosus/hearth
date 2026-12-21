//! The Team block's rows, decided without drawing: which rows are shown, how finished work folds, what each row's
//! status mark and activity line say, and which tree lines each row draws. `lead_tree` gives the order and the
//! depths; this module only decides what is visible of it.

use chrono::{DateTime, Utc};
#[cfg(test)]
use chrono::Duration;
use hearth_core::delegation::{is_running, LeadTree, Via};
use hearth_core::serve::{SlotView, StatusView};
use hearth_core::{format_tokens, truncate_clean, SessionRecord};
#[cfg(test)]
use hearth_core::Provider;
use std::collections::HashSet;

use super::subagents::clean_subagent_preview;

/// A child that has not worked for this long, and needs nothing from the person, counts as finished.
#[cfg(test)]
pub(super) const FINISHED_AFTER_MINUTES: i64 = 30;
/// Finished siblings fold into one row only when there are at least this many.
#[cfg(test)]
pub(super) const MIN_FINISHED_FOLD: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowStatus {
    Running,
    /// Waiting for a slot it asked Anvil for.
    Waiting,
    /// Not started yet.
    Queued,
    Done,
    /// A question is open for the person.
    Needs,
}

pub(super) struct RowItem<'a> {
    pub session: &'a SessionRecord,
    pub depth: usize,
    pub via: Via,
    pub status: RowStatus,
    /// Sessions under this one in the tree, listed or not.
    pub kids: usize,
    pub folded: bool,
    pub activity: String,
}

pub(super) struct FinishedItem {
    pub depth: usize,
    pub parent: String,
    pub count: usize,
    pub titles: Vec<String>,
    pub tokens: u64,
    pub newest: Option<DateTime<Utc>>,
    pub open: bool,
}

pub(super) enum Item<'a> {
    Row(RowItem<'a>),
    #[cfg_attr(not(test), allow(dead_code))]
    Finished(FinishedItem),
    /// Sessions below the depth cap.
    #[cfg_attr(not(test), allow(dead_code))]
    Deeper(usize),
}

impl Item<'_> {
    pub fn depth(&self) -> usize {
        match self {
            Item::Row(r) => r.depth,
            Item::Finished(f) => f.depth,
            Item::Deeper(_) => 1,
        }
    }
}

/// What a row draws at one tree level, left of its status mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seg {
    Empty,
    /// A vertical line for an ancestor with more siblings below.
    Through,
    /// The row's own level with siblings below: a full vertical line and an elbow into the row.
    Tee,
    /// The last child: the vertical stops at the row's middle.
    Corner,
}

/// Everything the Team block needs to decide what to show.
pub(super) struct TeamCtx<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    pub now: DateTime<Utc>,
    pub anvil: Option<&'a StatusView>,
    pub folded: &'a HashSet<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub finished_open: &'a HashSet<String>,
}

struct Node {
    idx: usize,
    kids: Vec<Node>,
}

fn parse(rows: &[hearth_core::delegation::TreeRow<'_>], pos: &mut usize, depth: usize) -> Vec<Node> {
    let mut out = Vec::new();
    while *pos < rows.len() && rows[*pos].depth == depth {
        let idx = *pos;
        *pos += 1;
        out.push(Node { idx, kids: parse(rows, pos, depth + 1) });
    }
    out
}

#[cfg(test)]
fn count(n: &Node) -> usize {
    n.kids.iter().map(|k| 1 + count(k)).sum()
}

/// Whether a row is still live or needs attention (anything except `Done`).
pub(super) fn is_live_status(status: RowStatus) -> bool {
    !matches!(status, RowStatus::Done)
}

/// Number of descendants (depth >= 1) whose status is live or needs attention.
pub(super) fn active_descendant_count(tree: &LeadTree<'_>, anvil: Option<&StatusView>) -> usize {
    tree.rows
        .iter()
        .skip(1)
        .filter(|r| is_live_status(row_status(r.session, own_queued_slot(r.session, anvil))))
        .count()
}

/// Rows under the lead for the in-conversation Team card: only live / attention-needed subtrees,
/// keeping ancestors of live descendants so the tree hierarchy stays intact, with no `Finished` folds.
pub(super) fn active_team_items<'a>(tree: &LeadTree<'a>, ctx: &TeamCtx<'_>) -> Vec<Item<'a>> {
    let mut pos = 1;
    let nodes = parse(&tree.rows, &mut pos, 1);
    let mut out = Vec::new();
    emit_active(tree, ctx, &nodes, &mut out);
    out
}

fn has_live(tree: &LeadTree<'_>, ctx: &TeamCtx<'_>, n: &Node) -> bool {
    let s = tree.rows[n.idx].session;
    let slot = own_queued_slot(s, ctx.anvil);
    is_live_status(row_status(s, slot)) || n.kids.iter().any(|k| has_live(tree, ctx, k))
}

fn live_descendants(tree: &LeadTree<'_>, ctx: &TeamCtx<'_>, n: &Node) -> usize {
    n.kids
        .iter()
        .map(|k| {
            let s = tree.rows[k.idx].session;
            let slot = own_queued_slot(s, ctx.anvil);
            usize::from(is_live_status(row_status(s, slot))) + live_descendants(tree, ctx, k)
        })
        .sum()
}

fn emit_active<'a>(tree: &LeadTree<'a>, ctx: &TeamCtx<'_>, nodes: &[Node], out: &mut Vec<Item<'a>>) {
    for n in nodes {
        if !has_live(tree, ctx, n) {
            continue;
        }
        let row = &tree.rows[n.idx];
        let s = row.session;
        let slot = own_queued_slot(s, ctx.anvil);
        let status = row_status(s, slot);
        let kids = live_descendants(tree, ctx, n);
        let folded = kids > 0 && ctx.folded.contains(&s.id);
        out.push(Item::Row(RowItem {
            session: s,
            depth: row.depth,
            via: row.via,
            status,
            kids,
            folded,
            activity: activity_line(s, status, slot),
        }));
        if !folded {
            emit_active(tree, ctx, &n.kids, out);
        }
    }
}

/// Rows under the lead for display: depth 1 and deeper, in the tree's order, with the finished ones folded.
#[cfg(test)]
pub(super) fn team_items<'a>(tree: &LeadTree<'a>, ctx: &TeamCtx<'_>) -> Vec<Item<'a>> {
    let mut pos = 1;
    let nodes = parse(&tree.rows, &mut pos, 1);
    let mut out = Vec::new();
    let lead = tree.rows.first().map(|r| r.session.id.as_str()).unwrap_or("");
    emit(tree, ctx, &nodes, 1, lead, &mut out);
    if tree.hidden_deeper > 0 {
        out.push(Item::Deeper(tree.hidden_deeper));
    }
    out
}

#[cfg(test)]
fn emit<'a>(tree: &LeadTree<'a>, ctx: &TeamCtx<'_>, nodes: &[Node], depth: usize, parent: &str, out: &mut Vec<Item<'a>>) {
    let finished: Vec<&Node> = nodes.iter().filter(|n| is_finished(tree, ctx, n)).collect();
    if finished.len() < MIN_FINISHED_FOLD {
        for n in nodes {
            emit_node(tree, ctx, n, out);
        }
        return;
    }
    let open = ctx.finished_open.contains(parent);
    for n in nodes.iter().filter(|n| !finished.iter().any(|f| f.idx == n.idx)) {
        emit_node(tree, ctx, n, out);
    }
    if open {
        for n in &finished {
            emit_node(tree, ctx, n, out);
        }
    }
    out.push(Item::Finished(summarize_finished(tree, &finished, depth, parent, open)));
}

#[cfg(test)]
fn emit_node<'a>(tree: &LeadTree<'a>, ctx: &TeamCtx<'_>, n: &Node, out: &mut Vec<Item<'a>>) {
    let row = &tree.rows[n.idx];
    let s = row.session;
    let slot = own_queued_slot(s, ctx.anvil);
    let status = row_status(s, slot);
    let folded = !n.kids.is_empty() && ctx.folded.contains(&s.id);
    out.push(Item::Row(RowItem {
        session: s,
        depth: row.depth,
        via: row.via,
        status,
        kids: count(n),
        folded,
        activity: activity_line(s, status, slot),
    }));
    if !folded {
        emit(tree, ctx, &n.kids, row.depth + 1, &s.id, out);
    }
}

#[cfg(test)]
fn is_finished(tree: &LeadTree<'_>, ctx: &TeamCtx<'_>, n: &Node) -> bool {
    let s = tree.rows[n.idx].session;
    let quiet = !is_running(s)
        && s.pending_questions.is_empty()
        && own_queued_slot(s, ctx.anvil).is_none()
        && s.updated_at.is_some_and(|t| ctx.now - t > Duration::minutes(FINISHED_AFTER_MINUTES));
    quiet && n.kids.iter().all(|k| is_finished(tree, ctx, k))
}

#[cfg(test)]
fn summarize_finished(tree: &LeadTree<'_>, nodes: &[&Node], depth: usize, parent: &str, open: bool) -> FinishedItem {
    fn walk<'t>(tree: &'t LeadTree<'_>, n: &Node, all: &mut Vec<&'t SessionRecord>) {
        all.push(tree.rows[n.idx].session);
        n.kids.iter().for_each(|k| walk(tree, k, all));
    }
    let mut all = Vec::new();
    nodes.iter().for_each(|n| walk(tree, n, &mut all));
    FinishedItem {
        depth,
        parent: parent.to_string(),
        count: all.len(),
        titles: nodes.iter().map(|n| truncate_clean(&tree.rows[n.idx].session.display_title(), 28)).collect(),
        tokens: all.iter().map(|s| s.tokens.total()).sum(),
        newest: all.iter().filter_map(|s| s.updated_at).max(),
        open,
    }
}

/// The Anvil slot this session itself is queued for, matched by the holder name Anvil shows.
pub(super) fn own_queued_slot<'a>(s: &SessionRecord, anvil: Option<&'a StatusView>) -> Option<&'a SlotView> {
    let title = s.display_title();
    let live_name = s.live.as_ref().and_then(|l| l.name.as_deref());
    anvil?.slots.iter().find(|v| {
        let h = v.slot.holder.as_str();
        v.slot.state == hearth_core::anvil::SlotState::Queued
            && !h.is_empty()
            && (h.eq_ignore_ascii_case(&s.id)
                || h.eq_ignore_ascii_case(&title)
                || live_name.is_some_and(|n| h.eq_ignore_ascii_case(n))
                || (h.len() >= 8 && s.id.starts_with(h)))
    })
}

pub(super) fn row_status(s: &SessionRecord, slot: Option<&SlotView>) -> RowStatus {
    if !s.pending_questions.is_empty() {
        RowStatus::Needs
    } else if slot.is_some() {
        RowStatus::Waiting
    } else if is_running(s) {
        RowStatus::Running
    } else if s.turn_count == 0 && s.tokens.total() == 0 {
        RowStatus::Queued
    } else {
        RowStatus::Done
    }
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// The muted line under a row's title.
pub(super) fn activity_line(s: &SessionRecord, status: RowStatus, slot: Option<&SlotView>) -> String {
    let preview = clean_subagent_preview(&s.last_message);
    let join = |head: String| if preview.is_empty() { head } else { format!("{head} · {preview}") };
    match status {
        RowStatus::Needs => {
            let q = s.pending_questions.first().map(|q| truncate_clean(&q.question, 70)).unwrap_or_default();
            format!("Needs you: {q}")
        }
        RowStatus::Waiting => match slot.and_then(|v| v.position) {
            Some(pos) => format!("Waiting for Anvil · {} in line", ordinal(pos + 1)),
            None => "Waiting for Anvil".to_string(),
        },
        RowStatus::Running if s.work.doing.is_some() => s.work.doing.clone().unwrap_or_default(),
        RowStatus::Running => {
            let label = s.status.human_label();
            join(if label.is_empty() { "Working".to_string() } else { label })
        }
        RowStatus::Queued => "Queued · not started".to_string(),
        RowStatus::Done => join("Done".to_string()),
    }
}

/// The tree lines each visible row draws, from the first level to its own.
pub(super) fn guides(items: &[Item<'_>]) -> Vec<Vec<Seg>> {
    (0..items.len())
        .map(|i| {
            let d = items[i].depth();
            (1..=d)
                .map(|k| {
                    let continues = items[i + 1..].iter().map(Item::depth).find(|&x| x <= k) == Some(k);
                    match (k == d, continues) {
                        (true, true) => Seg::Tee,
                        (true, false) => Seg::Corner,
                        (false, true) => Seg::Through,
                        (false, false) => Seg::Empty,
                    }
                })
                .collect()
        })
        .collect()
}

/// Agents and how many of them work, over the whole tree.
pub(super) fn team_counts(tree: &LeadTree<'_>) -> (usize, usize) {
    (tree.totals.iter().map(|t| t.agents).sum(), tree.totals.iter().map(|t| t.running).sum())
}

/// What opens the block by itself: every working agent in the tree, plus every listed row that needs the person.
pub(super) fn attention_count(tree: &LeadTree<'_>) -> usize {
    let needs = tree.rows.iter().skip(1).filter(|r| !r.session.pending_questions.is_empty()).count();
    team_counts(tree).1 + needs
}

/// The short age of a row: `now`, `45s`, `4m`, `3h`, `2d`; empty without a time.
pub(super) fn compact_ago(ts: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(t) = ts else { return String::new() };
    let secs = (now - t).num_seconds().max(0);
    match secs {
        0..=9 => "now".into(),
        10..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// Tokens of a row, or a dash when it has none.
pub(super) fn tokens_cell(tokens: u64) -> String {
    if tokens == 0 {
        "—".to_string()
    } else {
        format_tokens(tokens)
    }
}

/// "3 finished · Fable reviews, Anvil FIFO…" for the fold row.
pub(super) fn finished_label(f: &FinishedItem) -> String {
    if f.open {
        return format!("Hide {} finished", f.count);
    }
    let mut label = format!("{} finished · {}", f.count, f.titles.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    if f.titles.len() > 3 || f.count > f.titles.len() {
        label.push('…');
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests_fixtures::make_session;
    use hearth_core::delegation::{lead_tree, DEFAULT_MAX_DEPTH};
    use hearth_core::SessionStatus;
    use std::collections::HashMap;

    fn ctx<'a>(folded: &'a HashSet<String>, open: &'a HashSet<String>) -> TeamCtx<'a> {
        TeamCtx { now: Utc::now(), anvil: None, folded, finished_open: open }
    }

    fn child(id: &str, provider: Provider, parent: &str, status: SessionStatus, mins: i64) -> SessionRecord {
        let mut s = make_session(id, provider, "hearth", "model", id, "msg", status, mins * 60);
        s.parent_session_id = Some(parent.into());
        s.is_subagent = true;
        s
    }

    fn ids(items: &[Item<'_>]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::Row(r) => format!("{}@{}", r.session.id, r.depth),
                Item::Finished(f) => format!("finished{}@{}", f.count, f.depth),
                Item::Deeper(n) => format!("deeper{n}"),
            })
            .collect()
    }

    #[test]
    fn guides_stop_at_the_middle_for_a_last_child_and_run_through_for_open_ancestors() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let all = vec![
            lead,
            child("a", Provider::Anthropic, "lead", SessionStatus::Answering, 1),
            child("a1", Provider::Google, "a", SessionStatus::Answering, 1),
            child("a2", Provider::Google, "a", SessionStatus::Answering, 2),
            child("b", Provider::Anthropic, "lead", SessionStatus::Answering, 3),
        ];
        let tree = lead_tree(&all, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        let (f, o) = (HashSet::new(), HashSet::new());
        let items = team_items(&tree, &ctx(&f, &o));
        assert_eq!(ids(&items), vec!["a@1", "a1@2", "a2@2", "b@1"]);
        let g = guides(&items);
        assert_eq!(g[0], vec![Seg::Tee]);
        assert_eq!(g[1], vec![Seg::Through, Seg::Tee]);
        assert_eq!(g[2], vec![Seg::Through, Seg::Corner], "the last child of a branch with siblings after its parent");
        assert_eq!(g[3], vec![Seg::Corner]);
    }

    #[test]
    fn a_finished_branch_leaves_no_line_through_deeper_rows_of_the_last_level() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let all = vec![
            lead,
            child("a", Provider::Anthropic, "lead", SessionStatus::Answering, 1),
            child("a1", Provider::Google, "a", SessionStatus::Answering, 1),
        ];
        let tree = lead_tree(&all, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        let (f, o) = (HashSet::new(), HashSet::new());
        let g = guides(&team_items(&tree, &ctx(&f, &o)));
        assert_eq!(g[1], vec![Seg::Empty, Seg::Corner]);
    }

    #[test]
    fn old_idle_children_fold_into_one_row_that_expands_and_a_single_one_stays_a_row() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let mut all = vec![lead, child("live", Provider::Anthropic, "lead", SessionStatus::Answering, 1)];
        for i in 0..3 {
            all.push(child(&format!("old{i}"), Provider::Google, "lead", SessionStatus::Idle, 120 + i));
        }
        let tree = lead_tree(&all, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        let (folded, mut open) = (HashSet::new(), HashSet::new());
        assert_eq!(ids(&team_items(&tree, &ctx(&folded, &open))), vec!["live@1", "finished3@1"]);
        open.insert("lead".to_string());
        assert_eq!(
            ids(&team_items(&tree, &ctx(&folded, &open))),
            vec!["live@1", "old0@1", "old1@1", "old2@1", "finished3@1"]
        );
        let one = vec![all[0].clone(), all[1].clone(), all[2].clone()];
        let tree = lead_tree(&one, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        assert_eq!(ids(&team_items(&tree, &ctx(&folded, &HashSet::new()))), vec!["live@1", "old0@1"]);
    }

    #[test]
    fn a_folded_branch_hides_its_rows_and_a_question_keeps_an_old_row_out_of_the_fold() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let mut asking = child("asking", Provider::Google, "lead", SessionStatus::Idle, 300);
        asking.pending_questions = vec![hearth_core::QuestionPrompt { question: "Which model?".into(), options: vec![], is_multi_select: false }];
        let all = vec![
            lead,
            child("p", Provider::Anthropic, "lead", SessionStatus::Answering, 1),
            child("p1", Provider::Anthropic, "p", SessionStatus::Answering, 1),
            asking,
            child("old", Provider::Google, "lead", SessionStatus::Idle, 200),
            child("old2", Provider::Google, "lead", SessionStatus::Idle, 201),
        ];
        let tree = lead_tree(&all, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        let (mut folded, open) = (HashSet::new(), HashSet::new());
        folded.insert("p".to_string());
        let items = team_items(&tree, &ctx(&folded, &open));
        assert_eq!(ids(&items), vec!["p@1", "asking@1", "finished2@1"]);
        let Item::Row(p) = &items[0] else { panic!() };
        assert!(p.folded && p.kids == 1);
        let Item::Row(a) = &items[1] else { panic!() };
        assert_eq!(a.status, RowStatus::Needs);
        assert_eq!(a.activity, "Needs you: Which model?");
    }

    #[test]
    fn rows_below_the_depth_cap_become_one_deeper_row() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let all = vec![
            lead,
            child("a", Provider::Anthropic, "lead", SessionStatus::Answering, 1),
            child("b", Provider::Anthropic, "a", SessionStatus::Answering, 1),
            child("c", Provider::Anthropic, "b", SessionStatus::Answering, 1),
        ];
        let tree = lead_tree(&all, &HashMap::new(), "lead", 2);
        let (f, o) = (HashSet::new(), HashSet::new());
        assert_eq!(ids(&team_items(&tree, &ctx(&f, &o))), vec!["a@1", "b@2", "deeper1"]);
    }

    #[test]
    fn active_team_items_omit_done_leaves_keep_live_ancestors_and_skip_finished_rows() {
        let lead = make_session("lead", Provider::Anthropic, "hearth", "m", "lead", "x", SessionStatus::Answering, 1);
        let all = vec![
            lead,
            child("done_parent", Provider::Anthropic, "lead", SessionStatus::Idle, 10),
            child("live_kid", Provider::Google, "done_parent", SessionStatus::Answering, 1),
            child("done_kid", Provider::Google, "done_parent", SessionStatus::Idle, 120),
            child("done_branch", Provider::Anthropic, "lead", SessionStatus::Idle, 120),
            child("done_grandkid", Provider::Anthropic, "done_branch", SessionStatus::Idle, 130),
            child("old0", Provider::Google, "lead", SessionStatus::Idle, 140),
            child("old1", Provider::Google, "lead", SessionStatus::Idle, 150),
        ];
        let tree = lead_tree(&all, &HashMap::new(), "lead", DEFAULT_MAX_DEPTH);
        let (mut folded, open) = (HashSet::new(), HashSet::new());
        assert_eq!(active_descendant_count(&tree, None), 1);
        let items = active_team_items(&tree, &ctx(&folded, &open));
        assert_eq!(ids(&items), vec!["done_parent@1", "live_kid@2"]);
        let Item::Row(parent) = &items[0] else { panic!() };
        assert_eq!(parent.status, RowStatus::Done);
        assert_eq!(parent.kids, 1);

        folded.insert("done_parent".to_string());
        let items = active_team_items(&tree, &ctx(&folded, &open));
        assert_eq!(ids(&items), vec!["done_parent@1"]);
        let Item::Row(parent) = &items[0] else { panic!() };
        assert!(parent.folded && parent.kids == 1);
    }

    #[test]
    fn short_times_and_ordinals() {
        let now = Utc::now();
        assert_eq!(compact_ago(Some(now), now), "now");
        assert_eq!(compact_ago(Some(now - Duration::minutes(4)), now), "4m");
        assert_eq!(compact_ago(Some(now - Duration::hours(5)), now), "5h");
        assert_eq!(compact_ago(None, now), "");
        assert_eq!([ordinal(1), ordinal(2), ordinal(3), ordinal(4), ordinal(11), ordinal(22)], ["1st", "2nd", "3rd", "4th", "11th", "22nd"]);
    }

    #[test]
    fn idle_subagent_with_zero_turns_and_tokens_is_done_not_queued() {
        let mut completed_agy = child("agy-sub", Provider::Google, "lead", SessionStatus::Idle, 30);
        completed_agy.turn_count = 0;
        completed_agy.tokens = hearth_core::TokenUsage { input: 120_000, output: 4_000, ..Default::default() };
        assert_eq!(row_status(&completed_agy, None), RowStatus::Done);

        let mut unstarted = child("fresh", Provider::Google, "lead", SessionStatus::Idle, 1);
        unstarted.turn_count = 0;
        unstarted.tokens = hearth_core::TokenUsage::default();
        assert_eq!(row_status(&unstarted, None), RowStatus::Queued);
    }
}
