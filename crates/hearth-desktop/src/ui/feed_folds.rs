//! What is open and what is folded in the conversation: the agent's thoughts and its runs of tool calls, one quiet line
//! each until someone opens it. What was opened is known by what the message says, not by its node or its place, so it
//! stays open while new messages come, older ones are loaded, or the feed is built again.

use super::message_render::FeedItem;
use super::*;

/// The line that opens and folds a block.
pub(super) const FOLD_H: f32 = 26.0;

/// How much of a text tells it from the others: a longer one may still grow.
const KEY_CHARS: usize = 160;

/// Such a line on screen, the messages under it, and whether a click opens it.
struct FoldLine {
    id: Id,
    keys: Vec<u64>,
    opens: bool,
}

/// The thought that is being thought: its last lines show until the answer begins.
struct LiveThought {
    card: Id,
    line: Id,
    body: Option<Id>,
    key: u64,
    hint: String,
}

#[derive(Default)]
pub struct FeedFolds {
    /// Whose conversation this is about.
    of: Option<String>,
    /// What the person opened (true) or folded. What is not here stands as it comes.
    chosen: HashMap<u64, bool>,
    lines: Vec<FoldLine>,
    /// Counts identical messages in this build so look-alikes without timestamps get distinct keys.
    seen: HashMap<u64, u32>,
    live: Option<LiveThought>,
    /// The agent works and has not begun its answer: a thought at the end is the one it has now.
    pub(super) thinks: bool,
}

/// What a message is known by.
pub(super) fn key_of(item: &FeedItem<'_>) -> u64 {
    let mut h = DefaultHasher::new();
    (item.role, item.timestamp, item.tool_name).hash(&mut h);
    item.text.trim().chars().take(KEY_CHARS).for_each(|c| c.hash(&mut h));
    h.finish()
}

/// "▸ Thought · Look at the borders first": the words of a fold's line.
pub(super) fn line_text(open: bool, what: &str, hint: &str) -> String {
    let mark = if open { "\u{25be}" } else { "\u{25b8}" };
    if open || hint.is_empty() { format!("{mark} {what}") } else { format!("{mark} {what} \u{b7} {hint}") }
}

/// What a screen reader says of a thought's line.
pub(super) fn thought_name(opens: bool, hint: &str) -> String {
    if opens { format!("Show the thought: {hint}") } else { "Fold the thought".to_string() }
}

impl FeedFolds {
    /// The conversation of `of` is about to be built: its lines are new, and another one's choices go.
    pub(super) fn begin(&mut self, of: Option<String>) {
        self.lines.clear();
        self.seen.clear();
        self.live = None;
        self.thinks = false;
        if self.of != of {
            self.of = of;
            self.chosen.clear();
        }
    }

    /// Key for `item` within the current feed build; salts repeats so identical calls without timestamps do not collide.
    pub(super) fn next_key(&mut self, item: &FeedItem<'_>) -> u64 {
        let base = key_of(item);
        let count = self.seen.entry(base).or_insert(0);
        let n = *count;
        *count += 1;
        if n == 0 {
            return base;
        }
        let mut h = DefaultHasher::new();
        (base, n).hash(&mut h);
        h.finish()
    }

    /// What the person chose for these messages, if anything. One opened message opens its whole run of tools, so the run
    /// stays open when it grows, or when its first ones are on another page.
    pub(super) fn chosen(&self, keys: &[u64]) -> Option<bool> {
        let mut said = keys.iter().filter_map(|k| self.chosen.get(k).copied());
        let first = said.next()?;
        Some(first || said.any(|open| open))
    }

    pub(super) fn add(&mut self, id: Id, keys: Vec<u64>, opens: bool) {
        self.lines.push(FoldLine { id, keys, opens });
    }

    /// The thought at the end of a session at work, so that [`Self::settle`] can fold it.
    pub(super) fn add_live(&mut self, card: Id, line: Id, body: Option<Id>, key: u64, hint: String) {
        self.live = Some(LiveThought { card, line, body, key, hint });
    }

    /// Takes a click on a fold's line. Returns what it stands for, `None` when `id` is no such line.
    fn press(&mut self, id: Id) -> Option<u64> {
        let line = self.lines.iter().find(|l| l.id == id)?;
        self.chosen.extend(line.keys.iter().map(|&k| (k, line.opens)));
        line.keys.first().copied()
    }

    fn line_of(&self, key: u64) -> Option<Id> {
        self.lines.iter().find(|l| l.keys.contains(&key)).map(|l| l.id)
    }

    /// The answer begins: the thought before it folds in its place, unless the person opened it. The messages above are
    /// not built again for that.
    pub(super) fn settle(&mut self, ui: &mut Ui) {
        self.thinks = false;
        let Some(t) = self.live.take() else { return };
        let open = self.chosen(&[t.key]) == Some(true);
        ui.set_text(t.line, &line_text(open, "Thought", &t.hint));
        if open {
            return;
        }
        ui.set_name(t.line, &thought_name(true, &t.hint));
        if let Some(body) = t.body {
            ui.remove(body);
        }
        ui.nodes[t.card].style.h = Len::Px(FOLD_H);
        ui.mark_dirty(t.card);
        if let Some(line) = self.lines.iter_mut().find(|l| l.id == t.line) {
            line.opens = true;
        }
    }
}

impl RelayUiState {
    /// Opens or folds the thought or the tool calls whose line was clicked, or pressed with the keyboard. The line stays
    /// where it is on screen and keeps the keyboard. False when `id` is no such line.
    pub fn handle_feed_fold_click(&mut self, ui: &mut Ui, ids: &mut Ids, id: Id) -> bool {
        let Some(key) = self.feed_folds.press(id) else { return false };
        let list = ids.insp_messages_list;
        let (scroll, focused, by_key) = (get_list_scroll(ui, list), ui.focused == Some(id), ui.focus_visible);
        self.refresh_inspector(ui, ids);
        if let Some(line) = self.feed_folds.line_of(key).filter(|_| focused) {
            ui.focus(Some(line), by_key);
        }
        // Last: a focus scrolls to its node, and this one has no place yet.
        set_list_scroll(ui, list, scroll);
        ui.damage_all();
        true
    }

    /// The lines that open and fold something in the conversation, from top to bottom.
    #[cfg(test)]
    pub(super) fn fold_lines(&self) -> Vec<Id> {
        self.feed_folds.lines.iter().map(|l| l.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item<'a>(role: &'a str, text: &'a str, at: i64) -> FeedItem<'a> {
        FeedItem { role, text, timestamp: DateTime::from_timestamp(1_800_000_000 + at, 0), tool_name: None, model: None, provider: None, note: None, mail_peer: None }
    }

    #[test]
    fn a_message_is_known_by_what_it_says_and_when() {
        let thought = key_of(&item("thinking", "Look at the borders", 1));
        assert_eq!(thought, key_of(&item("thinking", "  Look at the borders\n", 1)));
        assert_ne!(thought, key_of(&item("thinking", "Look at the borders", 2)));
        assert_ne!(thought, key_of(&item("thinking", "Look at the colours", 1)));
        assert_ne!(thought, key_of(&item("tool", "Look at the borders", 1)));
        let long = "a word ".repeat(60);
        assert_eq!(key_of(&item("thinking", &long, 1)), key_of(&item("thinking", &format!("{long}and more"), 1)), "it may grow");
    }

    #[test]
    fn an_opened_run_of_tools_stays_open_when_it_grows_or_loses_its_first_ones() {
        let mut folds = FeedFolds::default();
        folds.begin(Some("s1".into()));
        folds.add(7, vec![1, 2], true);
        assert_eq!((folds.chosen(&[1, 2]), folds.press(8)), (None, None));
        assert_eq!(folds.press(7), Some(1));
        folds.begin(Some("s1".into()));
        assert_eq!(folds.press(7), None, "its lines are built again");
        assert_eq!((folds.chosen(&[1, 2, 3]), folds.chosen(&[2, 3]), folds.chosen(&[3])), (Some(true), Some(true), None));
        // Folded again, with all that it holds by now.
        folds.add(9, vec![2, 3], false);
        folds.press(9);
        assert_eq!(folds.chosen(&[2, 3]), Some(false));
        folds.begin(Some("s2".into()));
        assert_eq!(folds.chosen(&[1]), None, "another session starts folded");
    }

    #[test]
    fn an_open_line_says_no_hint_and_a_folded_one_does() {
        assert_eq!(line_text(false, "Thought", "3 lines"), "\u{25b8} Thought \u{b7} 3 lines");
        assert_eq!(line_text(true, "Thought", "3 lines"), "\u{25be} Thought");
        assert_eq!(line_text(false, "1 tool", ""), "\u{25b8} 1 tool");
    }

    #[test]
    fn an_opened_run_of_very_many_calls_lists_the_last_forty_and_says_how_many_came_before() {
        let texts: Vec<String> = (0..60).map(|i| format!("ran number {i}")).collect();
        let calls: Vec<FeedItem> = texts.iter().map(|t| item("tool", t, 1)).collect();
        let (p, f) = (DARK, fonts());
        let mut ui = Ui::new(theme_for(&p));
        let root = ui.root;
        let mut folds = FeedFolds::default();
        let mut draw = |folds: &mut FeedFolds| {
            folds.begin(Some("s1".into()));
            let card = super::super::message_render::render_tool_group_pill(&mut ui, root, &p, &f, &calls, folds);
            let calls = ui.nodes[card].children.get(1).map_or(Vec::new(), |&list| ui.nodes[list].children.clone());
            calls.iter().map(|&line| ui.nodes[line].text().to_string()).collect::<Vec<_>>()
        };
        assert!(draw(&mut folds).is_empty());
        let line = folds.lines[0].id;
        folds.press(line);
        let shown = draw(&mut folds);
        assert_eq!((shown.len(), shown[0].as_str(), shown[40].as_str()), (41, "+20 more before these", "tool \u{b7} ran number 59"));
    }

    #[test]
    fn identical_calls_without_timestamps_get_distinct_keys() {
        let a = FeedItem { role: "tool", text: "cargo test", timestamp: None, tool_name: Some("Bash"), model: None, provider: None, note: None, mail_peer: None };
        let b = FeedItem { role: "tool", text: "cargo test", timestamp: None, tool_name: Some("Bash"), model: None, provider: None, note: None, mail_peer: None };
        let mut folds = FeedFolds::default();
        folds.begin(Some("other-pc".into()));
        let k1 = folds.next_key(&a);
        let k2 = folds.next_key(&b);
        assert_ne!(k1, k2);
        folds.begin(Some("other-pc".into()));
        assert_eq!((folds.next_key(&a), folds.next_key(&b)), (k1, k2));
    }
}
