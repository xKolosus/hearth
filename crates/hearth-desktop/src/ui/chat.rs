//! Agent chat: what the sessions write each other, one conversation for every two of them, and a box to write one of
//! them yourself. Reading here marks only what is for the person as read: the rest is for the session it is for.

use super::nav_icons::{draw_nav_icon, NavIcon};
use super::*;
use hearth_core::mailbox::{
    is_session_id, receiver_line, shell_sender, AgentMessage, ChatKey, ChatMark, ChatThread, NewMessage, RECEIVER_CLOSED,
};
use hearth_core::HearthDb;
use std::time::Instant;

/// Conversations listed; older ones are a line.
const MAX_THREADS: usize = 200;
/// Messages a conversation opens with, and how many each "Show earlier" adds.
const PAGE: usize = 40;
/// Letters of a long message shown before "Show the whole message".
const LONG_MESSAGE: usize = 900;
const LIST_W: f32 = 280.0;
const THREAD_H: f32 = 68.0;
const MARK: f32 = 14.0;
/// How long what a receiver is doing is believed before it is asked again.
const RECEIVER_KEPT: std::time::Duration = std::time::Duration::from_secs(5);
/// What a session without a name is called.
const UNTITLED: &str = "Untitled session";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChatClick {
    Thread(ChatKey),
    Session(String),
    WriteTo(String),
    Whole(i64),
    Earlier,
    /// Only the conversations with something unread, or all again.
    Unread,
    Send,
}

pub struct ChatIds {
    pub view: Id,
    count: Id,
    unread: Id,
    pub(crate) threads: Id,
    head: Id,
    pub(crate) log: Id,
    pub(crate) dock: Id,
    pub field: Id,
    to: Id,
    pub(crate) hint: Id,
    send: Id,
    /// What each row and button drawn now does.
    pub(crate) clicks: Vec<(Id, ChatClick)>,
}

#[derive(Default)]
pub struct ChatState {
    /// Hearth's message store; `None` (most tests) shows no messages.
    pub db: Option<HearthDb>,
    pub(crate) threads: Vec<ChatThread>,
    pub(crate) open: Option<ChatKey>,
    pub(crate) messages: Vec<AgentMessage>,
    shown: usize,
    pub(crate) only_unread: bool,
    whole: HashSet<i64>,
    /// Which of the two parties the box writes to.
    pub(crate) to: Option<String>,
    /// The window is not the one in front: what is shown then has not been seen.
    pub behind: bool,
    /// Of each session in the open conversation: when it was last asked about, and whether it is closed.
    closed: HashMap<String, (Instant, bool)>,
    sig: u64,
    width: f32,
    #[cfg(test)]
    pub(crate) builds: usize,
}

/// One side of a conversation, as the view names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Party {
    id: String,
    name: String,
    provider: Option<Provider>,
    /// In Hearth's list, so it can be opened.
    listed: bool,
}

impl Party {
    fn is_person(&self) -> bool {
        self.id.is_empty()
    }

    /// A terminal that did not say for whom it writes: its messages carry the account's name, whoever typed them.
    fn is_terminal(&self) -> bool {
        !self.listed && self.id == shell_sender()
    }

    /// Every session gets its messages: Claude and Antigravity by a hook, OpenCode by its plugin, an API session with
    /// the next prompt it is sent.
    fn reads_messages(&self) -> bool {
        self.listed
    }
}

/// Builds the view: the conversations on the left, the open one and its message box on the right.
pub(super) fn build_chat(ui: &mut Ui, stage: Id, p: Palette, f: crate::theme::Fonts) -> ChatIds {
    let view = ui.row(stage, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(view, "Agent chat");
    ui.set_visible(view, false);

    let left = ui.column(view, Style::new().w(Len::Px(LIST_W)).h(Len::Fill(1.0)));
    let title = ui.row(
        left,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(40.0)).pad(18.0, 0.0, 14.0, 0.0).gap(8.0).cross(Align::Center),
    );
    ui.text(title, Label::new("Agent chat", f.sans_semi, TEXT_TITLE, p.ink), Style::new().w(Len::Fill(1.0)));
    let count = ui.text(title, Label::new("", f.tab, TEXT_SECONDARY, p.muted), Style::new());
    let unread = ui.button(
        title,
        ghost_btn("", f.sans_med, TEXT_SECONDARY, p.ember_bright, &p),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(8.0, 0.0, 8.0, 0.0).radius(RADII.control),
    );
    let what = Label::new("Messages sent through Hearth", f.sans, TEXT_SECONDARY, p.muted);
    ui.text(left, what, Style::new().w(Len::Fill(1.0)).h(Len::Px(24.0)).pad(18.0, 0.0, 18.0, 0.0));
    let threads = ui.list(
        left,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(8.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0).gap(2.0),
    );
    ui.set_name(threads, "Conversations between agents");

    ui.column(view, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));

    let right = ui.column(view, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let head = ui.row(
        right,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(44.0)).pad(14.0, 0.0, 18.0, 0.0).gap(4.0).cross(Align::Center),
    );
    ui.column(right, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let log = ui.list(right, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(24.0, 14.0, 24.0, 14.0).gap(10.0));
    ui.set_name(log, "Messages");
    ui.select_area(log);

    let dock = ui.column(right, Style::new().w(Len::Fill(1.0)).pad(24.0, 4.0, 24.0, 16.0));
    let card = ui.column(
        dock,
        Style::new().w(Len::Fill(1.0)).pad(10.0, 8.0, 8.0, 8.0).gap(6.0).radius(RADII.card).fill(p.surface).border(1.0, p.line),
    );
    let mut words =
        Field::new("", f.sans, TEXT_PROSE, p.ink).multiline().placeholder("Write a message… (Enter to send)", p.muted);
    words.focus_ring = false;
    let field = ui.field(card, words, Style::new().w(Len::Fill(1.0)).h(Len::Px(42.0)).pad(2.0, 2.0, 2.0, 2.0));
    ui.set_name(field, "Message to an agent");
    let foot = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H)).gap(6.0).cross(Align::Center));
    let to = ui.row(foot, Style::new().w(Len::Fill(1.0)).gap(4.0).cross(Align::Center));
    let send = ui.button(
        foot,
        btn("Send ↵", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new().h(Len::Px(CONTROL_H)).pad(13.0, 0.0, 13.0, 0.0).radius(RADII.control).fill(p.accent),
    );
    let hint = ui.text(
        dock,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(24.0)).pad(4.0, 6.0, 4.0, 0.0),
    );
    ChatIds { view, count, unread, threads, head, log, dock, field, to, hint, send, clicks: Vec::new() }
}

/// The start of a long message, cut at a line or a word; `None` when it is short enough to show whole.
fn shortened(text: &str) -> Option<String> {
    let (at, _) = text.char_indices().nth(LONG_MESSAGE)?;
    // A few letters more would cost more than they save.
    text.char_indices().nth(LONG_MESSAGE + LONG_MESSAGE / 4)?;
    let head = &text[..at];
    let cut = head.rfind('\n').filter(|n| *n > at / 2).or_else(|| head.rfind(' ')).unwrap_or(at);
    Some(format!("{}…", head[..cut].trim_end()))
}

/// When a message was read, or that it was not and what it waits for. Nothing for what the person got: they see it.
fn read_note(m: &AgentMessage, closed: bool) -> String {
    if m.is_for_person() {
        return String::new();
    }
    let Some(at) = m.read_at.map(|t| t.with_timezone(&chrono::Local)) else {
        return if closed { "Closed, reads it when opened again" } else { "Not read yet" }.to_string();
    };
    let today = at.date_naive() == chrono::Local::now().date_naive();
    format!("Read {}", at.format(if today { "%H:%M" } else { "%-d %b" }))
}

/// A party's logo; a ring for the person and for names Hearth has no provider for.
fn mark(ui: &mut Ui, row: Id, party: &Party, p: &Palette) {
    let (prov, ring) = (party.provider, p.muted);
    let draw = move |c: &mut dyn Canvas, r: Rect| match prov {
        Some(prov) => draw_provider_logo(c, r, prov),
        None => {
            let circle = Rect::new(r.x + r.w * 0.2, r.y + r.h * 0.2, r.w * 0.6, r.h * 0.6);
            c.stroke_round_rect(circle, r.w * 0.3, ring, 1.5);
        }
    };
    ui.custom(row, Rc::new(draw), Style::new().size(MARK, MARK));
}

/// A button laid out as a row of its own parts.
fn row_button(ui: &mut Ui, parent: Id, name: &str, style: Style, p: &Palette, f: &crate::theme::Fonts) -> Id {
    let b = ui.button(
        parent,
        Button {
            label: Label::new("", f.sans, TEXT_UI, p.ink),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: None,
            focusable: true,
        },
        style.main(Align::Center),
    );
    ui.set_name(b, name);
    b
}

fn list_height(ui: &Ui, list: Id) -> f32 {
    match ui.nodes[list].kind {
        Kind::List { content, .. } => content,
        _ => 0.0,
    }
}

impl RelayUiState {
    fn chat_party(&self, id: &str, said: Option<Provider>) -> Party {
        if id.is_empty() {
            return Party { id: String::new(), name: "You".into(), provider: None, listed: false };
        }
        match self.snapshot.find_session(id) {
            Some(s) => {
                let name = Some(s.display_title()).filter(|t| t != UNTITLED || s.repo.is_empty());
                let name = name.unwrap_or_else(|| format!("{UNTITLED} in {}", s.repo));
                Party { id: id.into(), name, provider: Some(s.provider), listed: true }
            }
            None => {
                let name = match id {
                    _ if is_session_id(id) => format!("Session {}", &id[..8]),
                    _ if id == shell_sender() => format!("Terminal ({id})"),
                    _ => id.to_string(),
                };
                Party { id: id.into(), name, provider: said, listed: false }
            }
        }
    }

    fn chat_parties(&self, t: &ChatThread) -> (Party, Party) {
        (self.chat_party(&t.key.a, t.a_provider), self.chat_party(&t.key.b, t.b_provider))
    }

    /// What the view shows, in one number: the messages and what the sessions in it are called.
    fn chat_sig(&self, mark: ChatMark) -> u64 {
        let mut h = DefaultHasher::new();
        mark.hash(&mut h);
        for t in &self.chat.threads {
            self.chat_parties(t).hash(&mut h);
        }
        if let Some(key) = &self.chat.open {
            (self.is_closed(&key.a), self.is_closed(&key.b)).hash(&mut h);
        }
        h.finish()
    }

    /// Whether the session was closed when last asked about.
    fn is_closed(&self, id: &str) -> bool {
        self.chat.closed.get(id).is_some_and(|(_, closed)| *closed)
    }

    /// Asks again what the sessions of the open conversation are doing, those not asked about lately.
    fn ask_receivers(&mut self) {
        let (Some(key), Some(paths)) = (&self.chat.open, &self.tasks_paths) else { return };
        for id in [&key.a, &key.b] {
            let kept = self.chat.closed.get(id).is_some_and(|(at, _)| at.elapsed() < RECEIVER_KEPT);
            if kept || self.snapshot.find_session(id).is_none() {
                continue;
            }
            let closed = receiver_line(paths, &self.snapshot.all_sessions, id, None) == RECEIVER_CLOSED;
            self.chat.closed.insert(id.clone(), (Instant::now(), closed));
        }
    }

    /// Marks what is for the person in the messages shown as read, when they can see it. True when there was any.
    fn see_own_messages(&mut self) -> bool {
        if self.view != ViewMode::Chat || self.chat.behind {
            return false;
        }
        let now = Utc::now();
        let mut seen = Vec::new();
        for m in self.chat.messages.iter_mut().filter(|m| m.is_for_person() && m.read_at.is_none()) {
            m.read_at = Some(now);
            seen.push(m.id);
        }
        let (Some(db), false) = (&self.chat.db, seen.is_empty()) else { return false };
        let _ = db.mark_messages_read("", &seen, now);
        self.chat.threads = db.chat_threads(MAX_THREADS + 1).unwrap_or_default();
        true
    }

    /// Reads the messages again and draws them when something changed: one came or was read, or a session got
    /// another name.
    pub fn refresh_chat(&mut self, ui: &mut Ui, ids: &mut Ids) {
        if self.view == ViewMode::Chat {
            self.ask_receivers();
        }
        let mark = self.chat_mark();
        let unseen = !self.chat.behind && self.chat.messages.iter().any(|m| m.is_for_person() && m.read_at.is_none());
        if self.chat.sig == self.chat_sig(mark) && !unseen {
            self.sync_chat_hint(ui, ids);
            return;
        }
        let threads = self.chat.db.as_ref().and_then(|d| d.chat_threads(MAX_THREADS + 1).ok()).unwrap_or_default();
        self.chat.threads = threads;
        let open = self.chat.open.take().filter(|k| self.chat.threads.iter().any(|t| t.key == *k));
        let kept = open.is_some();
        self.chat.open = open.or_else(|| self.chat.threads.first().map(|t| t.key.clone()));
        if !kept {
            self.chat.shown = PAGE;
        }
        self.read_chat_messages();
        self.ask_receivers();
        let mark = if self.see_own_messages() { self.chat_mark() } else { mark };
        self.chat.sig = self.chat_sig(mark);
        let scroll = get_list_scroll(ui, ids.chat.log);
        let at_end = !kept || is_list_near_bottom(ui, ids.chat.log);
        if ui.nodes[ids.chat.log].rect.w <= 0.0 {
            // Never shown yet: its width first, or every message is wrapped at a guess and then again.
            ui.layout();
        }
        self.draw_chat(ui, ids);
        set_list_scroll(ui, ids.chat.log, if at_end { 1e9 } else { scroll });
    }

    fn chat_mark(&self) -> ChatMark {
        self.chat.db.as_ref().and_then(|d| d.chat_mark().ok()).unwrap_or_default()
    }

    fn read_chat_messages(&mut self) {
        let (Some(db), Some(key)) = (&self.chat.db, &self.chat.open) else {
            self.chat.messages.clear();
            return;
        };
        self.chat.messages = db.chat_messages(key, self.chat.shown.max(PAGE)).unwrap_or_default();
    }

    fn open_chat_thread(&mut self, ui: &mut Ui, ids: &mut Ids, key: ChatKey) {
        if self.chat.open.as_ref() != Some(&key) {
            self.chat.to = None;
            self.chat.whole.clear();
            self.chat.shown = PAGE;
        }
        self.chat.open = Some(key);
        self.read_chat_messages();
        self.ask_receivers();
        self.see_own_messages();
        self.chat.sig = self.chat_sig(self.chat_mark());
        self.draw_chat(ui, ids);
        set_list_scroll(ui, ids.chat.log, 1e9);
        ui.damage_all();
    }

    /// Shows the agent chat; with a session, the newest conversation that holds something not read yet.
    pub fn show_chat(&mut self, ui: &mut Ui, ids: &mut Ids, about: Option<&str>) {
        self.switch_view(ui, ids, ViewMode::Chat);
        let Some(id) = about else { return };
        let of = |unread: bool| {
            self.chat.threads.iter().find(|t| t.key.has(id) && (!unread || t.unread > 0)).map(|t| t.key.clone())
        };
        if let Some(key) = of(true).or_else(|| of(false)) {
            self.open_chat_thread(ui, ids, key);
        }
    }

    fn draw_chat(&mut self, ui: &mut Ui, ids: &mut Ids) {
        #[cfg(test)]
        {
            self.chat.builds += 1;
        }
        ids.chat.clicks.clear();
        ids.chat.clicks.push((ids.chat.send, ChatClick::Send));
        self.draw_chat_threads(ui, ids);
        let open = self.chat.open.as_ref().and_then(|k| self.chat.threads.iter().find(|t| t.key == *k)).cloned();
        let parties = open.as_ref().map(|t| self.chat_parties(t));
        self.draw_chat_head(ui, ids, open.as_ref(), parties.as_ref());
        self.draw_chat_dock(ui, ids, parties.as_ref());
        self.draw_chat_log(ui, ids, open.as_ref(), parties.as_ref());
    }

    fn draw_chat_threads(&self, ui: &mut Ui, ids: &mut Ids) {
        let (p, f, now) = (&self.palette, fonts(), Utc::now());
        let list = ids.chat.threads;
        let scroll = get_list_scroll(ui, list);
        ui.clear(list);
        let threads = &self.chat.threads;
        let count = match threads.len() {
            0 => String::new(),
            n if n > MAX_THREADS => format!("{MAX_THREADS}+"),
            n => n.to_string(),
        };
        ui.set_text(ids.chat.count, &count);
        let waiting: u32 = threads.iter().take(MAX_THREADS).map(|t| t.unread).sum();
        let only_unread = self.chat.only_unread && waiting > 0;
        ui.set_text(ids.chat.unread, &if only_unread { "Show all".to_string() } else { format!("{waiting} unread") });
        ui.set_visible(ids.chat.unread, waiting > 0);
        ids.chat.clicks.push((ids.chat.unread, ChatClick::Unread));
        for t in threads.iter().take(MAX_THREADS).filter(|t| !only_unread || t.unread > 0) {
            let (a, b) = self.chat_parties(t);
            // As a letter: who wrote last, and to whom.
            let sides = if t.last_from == a.id { [&a, &b] } else { [&b, &a] };
            let name = format!("{} to {}, {} unread", sides[0].name, sides[1].name, t.unread);
            let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(THREAD_H)).radius(RADII.control);
            let row = row_button(ui, list, &name, style, p, &f);
            if self.chat.open.as_ref() == Some(&t.key) {
                ui.set_fill(row, Some(p.selection));
            }
            let body = ui.column(row, Style::new().w(Len::Fill(1.0)).pad(10.0, 0.0, 10.0, 0.0).gap(3.0));
            for (i, side) in sides.into_iter().enumerate() {
                let line = ui.row(body, Style::new().w(Len::Fill(1.0)).h(Len::Px(18.0)).gap(7.0).cross(Align::Center));
                if i == 1 {
                    ui.text(line, Label::new("to", f.sans, TEXT_SECONDARY, p.muted), Style::new());
                }
                mark(ui, line, side, p);
                let ink = if i == 0 { p.ink } else { p.body };
                ui.text(line, Label::new(&side.name, f.sans, TEXT_UI, ink).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
                if i == 0 {
                    let age = ui.text(line, Label::new(&format_ago(t.last_at, now), f.tab, TEXT_SECONDARY, p.muted), Style::new());
                    clocks::keep_ago(age, t.last_at, now);
                } else if t.unread > 0 {
                    let label = Label::new(&t.unread.to_string(), f.tab_med, TEXT_HEADER, p.ember_bright).align(Align::Center);
                    let badge = Style::new().h(Len::Px(16.0)).pad(6.0, 0.0, 6.0, 0.0).radius(8.0).fill(p.ember_soft);
                    ui.text(line, label, badge);
                }
            }
            let last = t.last.split_whitespace().collect::<Vec<_>>().join(" ");
            let label = Label::new(&last, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End);
            ui.text(body, label, Style::new().w(Len::Fill(1.0)));
            ids.chat.clicks.push((row, ChatClick::Thread(t.key.clone())));
        }
        if threads.len() > MAX_THREADS {
            let label = Label::new("Older conversations are not listed.", f.sans, TEXT_SECONDARY, p.muted);
            ui.text(list, label, Style::new().pad(10.0, 8.0, 10.0, 8.0));
        }
        set_list_scroll(ui, list, scroll);
    }

    fn draw_chat_head(&self, ui: &mut Ui, ids: &mut Ids, open: Option<&ChatThread>, parties: Option<&(Party, Party)>) {
        let (p, f) = (&self.palette, fonts());
        let head = ids.chat.head;
        ui.clear(head);
        let (Some(open), Some((a, b))) = (open, parties) else { return };
        let sides = if a.is_person() { [b, a] } else { [a, b] };
        for (i, side) in sides.into_iter().enumerate() {
            if i == 1 {
                ui.column(head, Style::new().w(Len::Px(1.0)).h(Len::Px(16.0)).fill(p.hairline_strong));
            }
            // "You" needs no half of the header; two sessions share it.
            let w = if side.is_person() { Len::Px(64.0) } else { Len::Fill(1.0) };
            let style = Style::new().w(w).h(Len::Px(CONTROL_H)).radius(RADII.control);
            let holder = if side.listed {
                let b = row_button(ui, head, &format!("Open {}", side.name), style, p, &f);
                ids.chat.clicks.push((b, ChatClick::Session(side.id.clone())));
                b
            } else {
                ui.column(head, style.main(Align::Center))
            };
            let row = ui.row(holder, Style::new().w(Len::Fill(1.0)).pad(8.0, 0.0, 8.0, 0.0).gap(7.0).cross(Align::Center));
            mark(ui, row, side, p);
            let label = Label::new(&side.name, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End);
            ui.text(row, label, Style::new().w(Len::Fill(1.0)));
        }
        let n = if open.count == 1 { "1 message".to_string() } else { format!("{} messages", open.count) };
        ui.text(head, Label::new(&n, f.tab, TEXT_SECONDARY, p.muted), Style::new());
    }

    /// The message box: who it writes to, or nothing when neither side can get a message from here.
    fn draw_chat_dock(&mut self, ui: &mut Ui, ids: &mut Ids, parties: Option<&(Party, Party)>) {
        let (p, f) = (self.palette, fonts());
        ui.clear(ids.chat.to);
        let can: Vec<&Party> = parties.iter().flat_map(|(a, b)| [a, b]).filter(|s| s.reads_messages()).collect();
        ui.set_visible(ids.chat.dock, !can.is_empty());
        let chosen = can.iter().find(|s| self.chat.to.as_ref() == Some(&s.id)).or(can.first()).map(|s| s.id.clone());
        self.chat.to = chosen;
        ui.text(ids.chat.to, Label::new("To", f.sans, TEXT_SECONDARY, p.muted), Style::new().pad(2.0, 0.0, 2.0, 0.0));
        for side in &can {
            let on = self.chat.to.as_ref() == Some(&side.id);
            let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H_SM)).radius(RADII.control);
            let b = row_button(ui, ids.chat.to, &format!("Write to {}", side.name), style, &p, &f);
            if on {
                ui.set_fill(b, Some(p.surface_alt));
                ui.set_border(b, Some((1.0, p.line)));
            }
            let row = ui.row(b, Style::new().w(Len::Fill(1.0)).pad(8.0, 0.0, 8.0, 0.0).gap(6.0).cross(Align::Center));
            mark(ui, row, side, &p);
            let label = Label::new(&side.name, f.sans, TEXT_SECONDARY, if on { p.ink } else { p.muted });
            ui.text(row, label.ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
            ids.chat.clicks.push((b, ChatClick::WriteTo(side.id.clone())));
        }
        self.sync_chat_hint(ui, ids);
    }

    /// When the chosen session gets what is written here, as it starts and stops working.
    fn sync_chat_hint(&self, ui: &mut Ui, ids: &Ids) {
        let Some(s) = self.chat.to.as_deref().and_then(|id| self.snapshot.find_session(id)) else { return };
        let when = if self.is_working(s) {
            "It is working and gets your message at its next step."
        } else if self.is_closed(&s.id) {
            "It is closed and gets your message when it is opened again."
        } else {
            "It is not working now and gets your message when it next runs."
        };
        let yours = self.chat.open.as_ref().is_some_and(|k| k.a.is_empty());
        let hint = if yours { when.to_string() } else { format!("{when} It opens a conversation of your own.") };
        if ui.nodes[ids.chat.hint].text() != hint {
            ui.set_text(ids.chat.hint, &hint);
            ui.damage_all();
        }
    }

    fn draw_chat_log(&mut self, ui: &mut Ui, ids: &mut Ids, open: Option<&ChatThread>, parties: Option<&(Party, Party)>) {
        let (p, f, now) = (self.palette, fonts(), Utc::now());
        let log = ids.chat.log;
        ui.clear(log);
        let room = unzoom(ui.nodes[log].rect.w);
        let w = if room > 60.0 { room } else { 760.0 };
        self.chat.width = room;
        let margin = ((w - 760.0) * 0.5).clamp(20.0, 220.0);
        ui.nodes[log].style.pad = [margin, 14.0, margin, 14.0];
        ui.nodes[ids.chat.dock].style.pad = [margin, 4.0, margin, 16.0];
        ui.mark_dirty(ids.chat.dock);
        let inner = w - margin * 2.0;

        let (Some(open), Some((a, b))) = (open, parties) else {
            let empty = ui.column(log, Style::new().w(Len::Fill(1.0)).pad(0.0, 80.0, 0.0, 0.0).gap(8.0).cross(Align::Center));
            let ink = p.muted;
            let icon = move |c: &mut dyn Canvas, r: Rect| draw_nav_icon(c, r, NavIcon::Chat, ink);
            ui.custom(empty, Rc::new(icon), Style::new().size(28.0, 28.0));
            ui.text(empty, Label::new("No messages yet", f.sans_semi, TEXT_UI, p.ink), Style::new());
            let what = "What your agents write each other shows here.";
            ui.text(empty, Label::new(what, f.sans, TEXT_UI, p.muted), Style::new());
            return;
        };
        if a.is_terminal() || b.is_terminal() {
            let what = "A terminal signs with your account's name: an agent may have typed these.";
            ui.text(log, Label::new(what, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Px(inner)));
        }
        let earlier = (open.count as usize).saturating_sub(self.chat.messages.len());
        if earlier > 0 {
            let row = ui.row(log, Style::new().w(Len::Fill(1.0)).main(Align::Center));
            let b = ui.button(
                row,
                ghost_btn(&format!("Show earlier messages ({earlier})"), f.sans_med, TEXT_SECONDARY, p.body, &p),
                Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface),
            );
            ids.chat.clicks.push((b, ChatClick::Earlier));
        }
        // Each side keeps to its edge; yours is the right one, as in any chat.
        let right = if a.is_person() { &a.id } else { &b.id };
        let bubble_w = (inner * 0.86).max(inner.min(300.0));
        for m in &self.chat.messages {
            let from = m.from_session_id.as_deref().unwrap_or_default();
            let side = if from == a.id { a } else { b };
            let on_right = a.id != b.id && from == right.as_str();
            let row = ui.row(log, Style::new().w(Len::Fill(1.0)).main(if on_right { Align::End } else { Align::Start }));
            let fill = if on_right { p.bubble_user } else { p.surface };
            let bubble = ui.column(
                row,
                Style::new().w(Len::Px(bubble_w)).pad(14.0, 9.0, 14.0, 11.0).gap(6.0).radius(12.0).fill(fill).border(1.0, p.line),
            );
            let top = ui.row(bubble, Style::new().w(Len::Fill(1.0)).h(Len::Px(18.0)).gap(7.0).cross(Align::Center));
            mark(ui, top, side, &p);
            let label = Label::new(&side.name, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End);
            ui.text(top, label, Style::new().w(Len::Fill(1.0)));
            let read_ink = if m.read_at.is_some() { p.muted } else { p.ember_bright };
            ui.text(top, Label::new(&read_note(m, self.is_closed(&m.to_session_id)), f.sans, TEXT_SECONDARY, read_ink), Style::new());
            let at = Some(m.created_at);
            let age = ui.text(top, Label::new(&format_ago(at, now), f.tab, TEXT_SECONDARY, p.muted), Style::new());
            clocks::keep_ago(age, at, now);

            let short = if self.chat.whole.contains(&m.id) { None } else { shortened(&m.body) };
            let parsed = parse_rich_message(short.as_deref().unwrap_or(&m.body));
            let text_w = (bubble_w - 28.0).max(120.0);
            message_render::render_rich_blocks(ui, bubble, &p, &f, &parsed.blocks, p.body, text_w);
            if short.is_some() {
                let more = ui.button(
                    bubble,
                    ghost_btn("Show the whole message", f.sans_med, TEXT_SECONDARY, p.accent, &p),
                    Style::new().h(Len::Px(CONTROL_H_SM)).radius(RADII.control),
                );
                ids.chat.clicks.push((more, ChatClick::Whole(m.id)));
            }
        }
    }

    /// Wraps the messages again when the view got wider or narrower. True when they were drawn again.
    pub(super) fn sync_chat_width(&mut self, ui: &mut Ui, ids: &mut Ids) -> bool {
        let w = unzoom(ui.nodes[ids.chat.log].rect.w);
        if self.view != ViewMode::Chat || w <= 60.0 || (w - self.chat.width).abs() <= 0.5 {
            return false;
        }
        let (scroll, at_end) = (get_list_scroll(ui, ids.chat.log), is_list_near_bottom(ui, ids.chat.log));
        self.draw_chat(ui, ids);
        set_list_scroll(ui, ids.chat.log, if at_end { 1e9 } else { scroll });
        ui.damage_all();
        true
    }

    /// Takes the view's clicks. True when it was one.
    pub fn handle_chat_click(&mut self, ui: &mut Ui, ids: &mut Ids, clicked: Id) -> bool {
        if self.view != ViewMode::Chat {
            return false;
        }
        let Some(click) = ids.chat.clicks.iter().find(|(id, _)| *id == clicked).map(|(_, c)| c.clone()) else {
            return false;
        };
        match click {
            ChatClick::Thread(key) => self.open_chat_thread(ui, ids, key),
            ChatClick::Session(sid) => self.open_session_in_focus(ui, ids, sid),
            ChatClick::WriteTo(sid) => {
                self.chat.to = Some(sid);
                self.redraw_chat_in_place(ui, ids);
                ui.focus(Some(ids.chat.field), false);
            }
            ChatClick::Whole(id) => {
                self.chat.whole.insert(id);
                self.redraw_chat_in_place(ui, ids);
            }
            ChatClick::Earlier => {
                // The messages on screen stay where they are; the earlier ones come above them.
                let from_end = list_height(ui, ids.chat.log) - get_list_scroll(ui, ids.chat.log);
                self.chat.shown = self.chat.shown.max(PAGE) + PAGE;
                self.read_chat_messages();
                self.draw_chat(ui, ids);
                ui.layout();
                let to = list_height(ui, ids.chat.log) - from_end;
                set_list_scroll(ui, ids.chat.log, to);
                ui.damage_all();
            }
            ChatClick::Unread => {
                self.chat.only_unread = !self.chat.only_unread;
                self.redraw_chat_in_place(ui, ids);
                set_list_scroll(ui, ids.chat.threads, 0.0);
            }
            ChatClick::Send => self.send_chat(ui, ids),
        }
        true
    }

    fn redraw_chat_in_place(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let scroll = get_list_scroll(ui, ids.chat.log);
        self.draw_chat(ui, ids);
        set_list_scroll(ui, ids.chat.log, scroll);
        ui.damage_all();
    }

    /// Leaves what the box holds for the chosen session, and shows it in your conversation with it.
    pub fn send_chat(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let body = ui.field_text(ids.chat.field).trim().to_string();
        let Some(to) = self.chat.to.clone().filter(|_| !body.is_empty()) else { return };
        let session = self.snapshot.find_session(&to);
        let msg = NewMessage {
            from_provider: None,
            from_session_id: None,
            to_provider: session.map(|s| s.provider),
            repo: session.map(|s| s.repo.clone()).filter(|r| !r.is_empty()),
            to_session_id: to.clone(),
            body,
            needs_action: Default::default(),
        };
        let sent = match &self.chat.db {
            Some(db) => db.send_person_message(msg, Utc::now()).map_err(|e| e.to_string()),
            None => Err("Hearth's message store is not open".to_string()),
        };
        match sent {
            Ok(_) => {
                ui.set_field_text(ids.chat.field, "");
                self.refresh_chat(ui, ids);
                self.open_chat_thread(ui, ids, ChatKey::with_person(&to));
            }
            // The words stay in the box.
            Err(e) => {
                self.toast = Some(format!("Not sent: {e}"));
                self.refresh_banner(ui, ids);
            }
        }
    }
}
