//! Another PC in this window: its sessions in the list, and one of its conversations in the middle. Both only show what
//! `hearth_core::gateway::Link` read there. What its agents wrote is drawn as text: no link, no picture and no menu
//! comes from it, and nothing here can send anything to that PC.

use super::message_render::{render_rich_blocks, render_tool_group_pill, FeedItem};
use super::row_state::{is_within, RowState};
use super::sidebar::{compact_ago, fold_row, MORE_KEY};
#[allow(unused_imports)]
use super::*;
use hearth_core::gateway::{OtherItem, OtherPage, OtherSession, Who};

/// What a conversation keeps on screen. What came before is on that PC.
const MAX_ITEMS: usize = 400;
/// A resting session goes under "Earlier" after this.
const RECENT: chrono::Duration = chrono::Duration::hours(48);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PcState {
    Connecting,
    Reached,
    Lost,
    /// It no longer knows this PC, or is kept from before the connection was encrypted.
    Again,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OtherPc {
    /// The start of its certificate's fingerprint; for one without, of its name.
    pub key: u64,
    pub name: String,
    pub state: PcState,
    pub sessions: Vec<OtherSession>,
}

struct Talk {
    pc: u64,
    id: String,
    title: String,
    project: String,
    provider: Provider,
    items: Vec<OtherItem>,
    questions: Vec<(String, Vec<String>)>,
    note: Option<String>,
    older: bool,
    /// Something came of it.
    came: bool,
    gone: bool,
}

#[derive(Default)]
pub struct OtherPcs {
    pub pcs: Vec<OtherPc>,
    /// Whose sessions the list shows; `None`: this PC's.
    pub shown: Option<u64>,
    talk: Option<Talk>,
}

/// Takes the message box's place while a conversation of another PC is open.
#[derive(Debug, Clone, Copy)]
pub struct OtherNote {
    composer_card: Id,
    line: Id,
    text: Id,
}

pub(super) fn build_note(ui: &mut Ui, wrap: Id, composer_card: Id, p: &Palette) -> OtherNote {
    let f = fonts();
    let line = ui.row(wrap, Style::new().w(Len::Fill(1.0)).pad(14.0, 10.0, 14.0, 10.0).radius(RADII.card).fill(p.surface).border(1.0, p.line));
    let text = ui.text(line, Label::new("", f.sans, TEXT_UI, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    ui.set_visible(line, false);
    OtherNote { composer_card, line, text }
}

fn works(s: &OtherSession) -> bool {
    s.doing.is_some() && !s.needs_you
}

impl RelayUiState {
    /// The PC whose sessions the list shows, when it is not this one.
    pub fn other_pc(&self) -> Option<&OtherPc> {
        self.other.pcs.iter().find(|pc| Some(pc.key) == self.other.shown)
    }

    /// Those that can be chosen.
    pub(super) fn connected_pcs(&self) -> impl Iterator<Item = &OtherPc> {
        self.other.pcs.iter().filter(|pc| pc.state != PcState::Again)
    }

    pub(super) fn other_fits(&self, s: &OtherSession, show: SessionShow) -> bool {
        match show {
            SessionShow::Recent => true,
            SessionShow::Working => works(s),
            SessionShow::Waiting => s.needs_you,
            // That PC does not tell what is archived there.
            SessionShow::Archived => false,
        }
    }

    /// Any session or page of this PC's that is opened takes the place of the other PC's conversation.
    fn talk(&self) -> Option<&Talk> {
        self.other.talk.as_ref().filter(|_| self.composing_new_session && self.selected_session_id.is_none() && self.runs.page.is_none())
    }

    /// The PC and the session whose conversation is open.
    pub fn other_talk(&self) -> Option<(u64, &str)> {
        self.talk().map(|t| (t.pc, t.id.as_str()))
    }

    /// What stands for the open conversation where a session of this PC has its project and title.
    pub(super) fn other_title(&self) -> Option<String> {
        self.talk().map(|t| format!("{} / {}", self.pc_name(t.pc), t.title))
    }

    fn pc_name(&self, key: u64) -> &str {
        self.other.pcs.iter().find(|pc| pc.key == key).map_or("the other PC", |pc| &pc.name)
    }

    pub fn close_other_talk(&mut self) {
        self.other.talk = None;
    }

    pub fn open_other_talk(&mut self, ui: &mut Ui, ids: &mut Ids, id: &str) {
        let Some(pc) = self.other_pc() else { return };
        let Some(s) = pc.sessions.iter().find(|s| s.id == id) else { return };
        let talk = Talk {
            pc: pc.key,
            id: s.id.clone(),
            title: s.title.clone(),
            project: s.project.clone(),
            provider: s.provider,
            items: Vec::new(),
            questions: Vec::new(),
            note: None,
            older: false,
            came: false,
            gone: false,
        };
        self.open_new_page();
        self.other.talk = Some(talk);
        self.threads_sig = 0;
        // What is typed next is not for a message box that no longer shows.
        if ui.focused == Some(ids.composer) {
            ui.focus(None, false);
        }
        self.switch_view(ui, ids, ViewMode::Focus);
        self.refresh_topbar_breadcrumb(ui, ids);
        set_list_scroll(ui, ids.insp_messages_list, 1e9_f32);
    }

    /// Takes the other PCs as they are now, and shows what changed.
    pub fn set_other_pcs(&mut self, ui: &mut Ui, ids: &mut Ids, pcs: Vec<OtherPc>) {
        if pcs == self.other.pcs {
            return;
        }
        self.other.pcs = pcs;
        let there = |key: u64| self.other.pcs.iter().any(|pc| pc.key == key && pc.state != PcState::Again);
        let (shown, talk) = (self.other.shown.is_some_and(there), self.other.talk.as_ref().is_some_and(|t| there(t.pc)));
        if !shown && self.other.shown.take().is_some() {
            self.filters_changed(ui, ids);
        }
        let was_open = self.other_talk().is_some();
        if !talk {
            self.other.talk = None;
        }
        self.sync_filters(ui, ids);
        if self.other.shown.is_some() {
            self.refresh_sidebar_threads(ui, ids);
        }
        if was_open && self.view == ViewMode::Focus {
            self.refresh_inspector(ui, ids);
            self.refresh_topbar_breadcrumb(ui, ids);
        }
    }

    /// `None`: that PC does not show the open conversation.
    pub fn add_other_page(&mut self, ui: &mut Ui, ids: &mut Ids, page: Option<OtherPage>) {
        let Some(t) = self.other.talk.as_mut() else { return };
        let before = (t.came, t.gone, t.items.len(), t.questions.clone(), t.note.clone());
        let mut fresh = false;
        t.came = true;
        t.gone = page.is_none();
        if let Some(mut page) = page {
            fresh = page.fresh;
            if page.fresh {
                (t.items, t.older) = (Vec::new(), page.older);
            }
            t.items.append(&mut page.items);
            if t.items.len() > MAX_ITEMS {
                t.items.drain(..t.items.len() - MAX_ITEMS);
                t.older = true;
                fresh = true;
            }
            (t.questions, t.note) = (page.questions, page.note);
        }
        let changed = fresh || before != (t.came, t.gone, t.items.len(), t.questions.clone(), t.note.clone());
        if changed && self.other_talk().is_some() && self.view == ViewMode::Focus {
            self.refresh_inspector(ui, ids);
        }
    }

    /// The message box, or the line in its place.
    pub(super) fn sync_other_note(&self, ui: &mut Ui, ids: &Ids) {
        let note = ids.other_note;
        let talk = self.talk();
        ui.set_visible(note.composer_card, talk.is_none());
        ui.set_visible(note.line, talk.is_some());
        ui.set_visible(ids.btn_open_terminal, talk.is_none());
        self.sync_aux_pane_visibility(ui, ids);
        let Some(t) = talk else { return };
        let name = self.pc_name(t.pc);
        let lost = self.other.pcs.iter().any(|pc| pc.key == t.pc && pc.state == PcState::Lost);
        let (text, ink) = if lost {
            (format!("{name} does not answer. This is what it said last."), self.palette.amber)
        } else if t.gone {
            (format!("{name} no longer shows this conversation."), self.palette.amber)
        } else {
            (format!("This conversation is on {name}. Here you can only read it."), self.palette.muted)
        };
        ui.set_text(note.text, &text);
        ui.set_color(note.text, ink);
    }

    /// Draws the open conversation of another PC. Returns its messages' nodes.
    pub(super) fn render_other_talk(&self, ui: &mut Ui, ids: &mut Ids, width: f32, folds: &mut super::feed_folds::FeedFolds) -> Vec<Id> {
        let (p, f) = (self.palette, fonts());
        let Some(t) = self.talk() else { return Vec::new() };
        let list = ids.insp_messages_list;
        let now = Utc::now();
        self.insp_provider_state.set(Some(t.provider));
        ui.mark_dirty(ids.insp_brand_icon);
        ui.set_visible(ids.btn_back_to_parent, false);
        ui.set_visible(ids.insp_status_badge, false);
        crate::pr_badge::show_header(ui, &ids.pr_header, None, &p);
        ui.set_text(ids.insp_model, &t.title);
        ui.set_text(ids.insp_repo_badge, &truncate_clean(&format!("{} · {}", self.pc_name(t.pc), t.project), (width / 14.0) as usize));
        ui.set_color(ids.insp_repo_badge, p.body);
        ui.set_fill(ids.insp_repo_badge, Some(p.surface));
        let session = self.other.pcs.iter().find(|pc| pc.key == t.pc).and_then(|pc| pc.sessions.iter().find(|s| s.id == t.id));
        let doing = session.and_then(|s| s.doing.clone().or_else(|| s.last.map(|at| format!("Last active {}", hearth_core::model::format_ago(Some(at), now)))));
        ui.set_text(ids.insp_meta, &doing.unwrap_or_default());

        let quiet = |ui: &mut Ui, text: &str| ui.text(list, Label::new(text, f.sans, TEXT_UI, p.muted), Style::new().pad(4.0, 8.0, 4.0, 8.0));
        if !t.came {
            quiet(ui, "Reading the conversation\u{2026}");
        } else if t.items.is_empty() && t.note.is_none() {
            quiet(ui, "Nothing was said here yet.");
        } else if t.older {
            quiet(ui, &format!("What came before is on {}.", self.pc_name(t.pc)));
        }
        if let Some(note) = &t.note {
            quiet(ui, note);
        }
        let mut nodes = Vec::new();
        for group in t.items.chunk_by(|a, b| a.who == Who::Tool && b.who == Who::Tool) {
            let first = &group[0];
            if first.who == Who::Tool {
                let steps: Vec<FeedItem> = group.iter().map(|i| FeedItem { role: "tool", text: &i.text, timestamp: None, tool_name: i.text.split_once(" · ").map(|(tool, _)| tool), model: None, provider: None, note: None, mail_peer: None }).collect();
                nodes.push(render_tool_group_pill(ui, list, &p, &f, &steps, folds));
                continue;
            }
            let own = first.who == Who::Person;
            // As this PC's own messages stand (`message_render`): a bubble for the person, the bare page for the agent.
            let (style, para_w, pads) = if own {
                (Style::new().pad(16.0, 12.0, 16.0, 12.0).gap(8.0).radius(12.0).fill(p.bubble_user).border(1.0, p.line), width - 46.0, 24.0)
            } else {
                (Style::new().pad(4.0, 6.0, 4.0, 10.0).gap(8.0), width - 8.0, 16.0)
            };
            let block = ui.column(list, style.w(Len::Fill(1.0)));
            let head = ui.row(block, Style::new().w(Len::Fill(1.0)).h(Len::Px(22.0)).cross(Align::Center).gap(8.0));
            if !own {
                let provider = t.provider;
                ui.custom(head, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, provider)), Style::new().size(16.0, 16.0));
            }
            ui.text(head, Label::new(if own { "You" } else { provider_display_short(t.provider) }, f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
            let blocks = parse_rich_message(&first.text).blocks;
            let (h, n) = rich_text::without_links(|| render_rich_blocks(ui, block, &p, &f, &blocks, p.body, para_w.max(160.0)));
            ui.nodes[block].style.h = Len::Px(pads + 22.0 + h + 8.0 * n as f32);
            nodes.push(block);
        }
        for (question, options) in &t.questions {
            let card = ui.column(list, Style::new().w(Len::Fill(1.0)).pad(14.0, 11.0, 14.0, 11.0).gap(6.0).radius(RADII.card).fill(p.amber_bg));
            ui.set_name(card, &format!("Asks you: {question}"));
            ui.text(card, Label::new(&format!("Asks you. Answer it on {}.", self.pc_name(t.pc)), f.sans_semi, TEXT_UI, p.amber).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(20.0)));
            let w = (width - 34.0).max(160.0);
            rich_text::without_links(|| {
                rich_text::paragraph(ui, card, question, &p, &f, p.body, w);
                for option in options {
                    rich_text::paragraph(ui, card, &format!("\u{2022} {option}"), &p, &f, p.body, w);
                }
            });
        }
        nodes
    }

    /// The list of sessions while another PC is chosen.
    pub(super) fn refresh_other_list(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let Some(pc) = self.other_pc() else { return };
        let (p, f, now) = (self.palette, fonts(), Utc::now());
        let query = self.search_query.trim().to_lowercase();
        let found = |s: &OtherSession| query.is_empty() || s.title.to_lowercase().contains(&query) || s.project.to_lowercase().contains(&query);
        let mut all: Vec<&OtherSession> = pc.sessions.iter().filter(|s| self.shows_provider(s.provider) && self.other_fits(s, self.show) && found(s)).collect();
        all.sort_by_key(|s| (!s.needs_you, !works(s), std::cmp::Reverse(s.last)));
        let open = self.talk().filter(|t| t.pc == pc.key).map(|t| t.id.as_str());
        let by_time = self.sidebar_grouping == SidebarGrouping::Inbox;
        let more_open = self.expanded_repos.contains(MORE_KEY);

        let mut h = DefaultHasher::new();
        ("another PC", pc.key, &pc.name, pc.state, by_time, more_open, open, self.show, &query).hash(&mut h);
        for s in &all {
            (&s.id, &s.title, &s.project, s.provider, s.needs_you, works(s), s.last).hash(&mut h);
        }
        let sig = h.finish().max(1);
        if sig == self.threads_sig {
            return;
        }
        // A line pressed now must still be there when it is let go.
        if is_within(ui, ui.pressed, ids.sidebar_threads_list) {
            self.list_waits = true;
            return;
        }
        let list = ids.sidebar_threads_list;
        let scroll = get_list_scroll(ui, list);
        ui.clear(list);
        ids.prune_context_targets(ui);
        ids.thread_rows.clear();
        ids.repo_chevron_buttons.clear();
        ids.repo_buttons.clear();
        ids.repo_new_buttons.clear();
        ids.repo_worktrees_buttons.clear();
        ids.other_rows.clear();

        let say = |ui: &mut Ui, text: &str, ink: Color| {
            let text = Paragraph::new(text, f.sans, TEXT_SECONDARY, ink).leading(leading(f.sans, LINE_UI));
            ui.paragraph(list, text, Style::new().w(Len::Fill(1.0)).pad(10.0, 8.0, 10.0, 8.0));
        };
        match pc.state {
            PcState::Connecting => say(ui, &format!("Connecting to {}\u{2026}", pc.name), p.muted),
            PcState::Lost if pc.sessions.is_empty() => say(ui, &format!("{} does not answer. It must be on, and on the same network.", pc.name), p.amber),
            PcState::Lost => say(ui, &format!("{} does not answer. This is what it said last.", pc.name), p.amber),
            _ if all.is_empty() => say(ui, if query.is_empty() { self.show.nothing() } else { SessionShow::Recent.nothing() }, p.muted),
            _ => {}
        }

        let mut groups: Vec<(&str, Vec<&OtherSession>)> = Vec::new();
        for s in &all {
            let name = match s {
                _ if !by_time && s.project.is_empty() => "No project",
                _ if !by_time => s.project.as_str(),
                s if s.doing.is_some() || s.needs_you => "ACTIVE",
                s if s.last.is_some_and(|t| now - t < RECENT) => "RECENT",
                _ => "EARLIER",
            };
            match groups.iter_mut().find(|(g, _)| *g == name) {
                Some((_, sessions)) => sessions.push(s),
                None => groups.push((name, vec![s])),
            }
        }
        let limit = if more_open { usize::MAX } else { MAX_SIDEBAR_THREADS };
        let mut drawn = 0;
        for (name, sessions) in groups {
            if drawn >= limit {
                break;
            }
            let head = if by_time {
                Label::new(name, f.sans_semi, TEXT_HEADER, if name == "ACTIVE" { p.green } else { p.muted })
            } else {
                Label::new(name, f.sans_med, TEXT_UI, p.body)
            };
            ui.text(list, head.ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).pad(8.0, 6.0, 8.0, 2.0));
            for s in sessions.into_iter().take(limit - drawn) {
                drawn += 1;
                let selected = open == Some(s.id.as_str());
                let row = ui.row(
                    list,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(46.0)).pad(if by_time { 5.0 } else { 17.0 }, 0.0, 0.0, 0.0).cross(Align::Center).radius(RADII.control).fill(if selected { p.selection } else { Color::TRANSPARENT }).clickable(),
                );
                let state = if s.needs_you { Some(RowState::Asks) } else { works(s).then_some(RowState::Works(None)) };
                let what = match state {
                    Some(RowState::Asks) => ", asks you",
                    Some(_) => ", working",
                    None => "",
                };
                ui.set_name(row, &format!("{}{what}", s.title));
                let words = ui.column(row, Style::new().w(Len::Fill(1.0)).h(Len::Px(46.0)).pad(7.0, 4.0, 5.0, 4.0).gap(2.0));
                let top = ui.row(words, Style::new().w(Len::Fill(1.0)).h(Len::Px(crate::theme::PILL_H)).cross(Align::Center).gap(6.0));
                let provider = s.provider;
                ui.custom(top, Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_provider_logo(c, r, provider)), Style::new().size(13.0, 13.0));
                let ink = if selected || state.is_some() { p.ink } else { p.body };
                ui.text(top, Label::new(&s.title, if selected { f.sans_semi } else { f.sans_med }, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
                let (project, last) = (by_time.then(|| s.project.clone()).filter(|p| !p.is_empty()), s.last);
                let meta = move |now: DateTime<Utc>| project.iter().cloned().chain([compact_ago(last, now)]).collect::<Vec<_>>().join(" · ");
                let under = ui.text(words, Label::new(&meta(now), f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)).pad(19.0, 0.0, 0.0, 0.0));
                clocks::keep(under, now, meta);
                if let Some(state) = state {
                    self.add_row_state(ui, row, state, now);
                }
                ids.other_rows.push((row, s.id.clone()));
            }
        }
        if drawn < all.len() || (more_open && drawn > MAX_SIDEBAR_THREADS) {
            let label = if more_open { format!("all {drawn} sessions") } else { format!("{} more", all.len() - drawn) };
            let row = fold_row(ui, list, &label, more_open, &p);
            ids.repo_chevron_buttons.push((row, MORE_KEY.to_string()));
        }
        set_list_scroll(ui, list, scroll);
        self.threads_sig = sig;
    }

    /// The next conversation in the other PC's list, or the one before. False when the list is this PC's.
    pub(super) fn step_other(&mut self, ui: &mut Ui, ids: &mut Ids, back: bool) -> bool {
        if self.other_pc().is_none() {
            return false;
        }
        let n = ids.other_rows.len();
        let at = self.talk().and_then(|t| ids.other_rows.iter().position(|(_, id)| *id == t.id));
        let next = match at {
            Some(i) => (i + if back { n - 1 } else { 1 }) % n,
            None if back => n.saturating_sub(1),
            None => 0,
        };
        if let Some((_, id)) = ids.other_rows.get(next).cloned() {
            self.open_other_talk(ui, ids, &id);
        }
        true
    }
}
