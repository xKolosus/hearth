//! The three parts of the sessions list: what needs the person, what works, and the rest in its projects. A session is
//! only ever in one of them, with the agents that work for it. Finished runs that nobody comes back to fold behind one
//! line of their project.

use super::row_state::RowState;
use super::sidebar::{agents_by_session, FOLD_NEEDS, FOLD_WORKING};
use super::*;
use std::io::{BufRead, Read};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Section {
    NeedsYou,
    Working,
}

impl Section {
    pub(super) const ALL: [Section; 2] = [Section::NeedsYou, Section::Working];

    pub(super) fn title(self) -> &'static str {
        match self {
            Section::NeedsYou => "Needs you",
            Section::Working => "Working",
        }
    }

    /// How many sessions it shows before a line that opens the rest, and that line's key.
    pub(super) fn fold(self) -> (usize, &'static str) {
        match self {
            Section::NeedsYou => (10, FOLD_NEEDS),
            Section::Working => (5, FOLD_WORKING),
        }
    }
}

/// After this long an answer nobody opened, or a question in a closed session, goes back to its project. It keeps its
/// mark there.
const WAITS_AT_MOST: chrono::Duration = chrono::Duration::days(2);

/// The sessions that stand above the projects, each with its agents behind it.
#[derive(Default)]
pub(super) struct Lifted<'a> {
    needs: Vec<Vec<&'a SessionRecord>>,
    works: Vec<Vec<&'a SessionRecord>>,
    /// Every one of them, agents too.
    pub(super) at: HashMap<&'a str, Section>,
    /// What waits for the person, in order, also while the list is held.
    pub(super) asking: Vec<String>,
}

impl<'a> Lifted<'a> {
    pub(super) fn of(&self, section: Section) -> &[Vec<&'a SessionRecord>] {
        match section {
            Section::NeedsYou => &self.needs,
            Section::Working => &self.works,
        }
    }
}

/// How T3 Code begins a message that an agent sent and not the person.
const FROM_AN_AGENT: &str = "[T3 Code: the agent in ";

/// A run an agent ordered folds this long after it ended.
const ORDERED_RESTS: chrono::Duration = chrono::Duration::minutes(10);

/// Which conversations began with an agent's message, told once from the first lines of each. A session's record keeps
/// only its last messages. The files are read on another thread.
#[derive(Default)]
pub(crate) struct Openings {
    known: RefCell<HashMap<PathBuf, bool>>,
    asked: RefCell<Vec<PathBuf>>,
    reading: RefCell<Option<Receiver<Vec<(PathBuf, bool)>>>>,
}

impl Openings {
    /// `false` until it is read. `at_once`: read here, for tests.
    fn by_an_agent(&self, transcript: &Path, at_once: bool) -> bool {
        if let Some(known) = self.known.borrow().get(transcript) {
            return *known;
        }
        let found = at_once && begins_by_an_agent(transcript);
        self.known.borrow_mut().insert(transcript.to_path_buf(), found);
        if !at_once {
            self.asked.borrow_mut().push(transcript.to_path_buf());
        }
        found
    }

    fn is_waiting(&self) -> bool {
        !self.asked.borrow().is_empty() || self.reading.borrow().is_some()
    }

    /// Takes in what was read and has the rest read. True when a conversation turned out to be an agent's.
    fn drain(&self) -> bool {
        let mut reading = self.reading.borrow_mut();
        let mut news = false;
        match reading.as_ref().map(|r| r.try_recv()) {
            Some(Err(mpsc::TryRecvError::Empty)) => return false,
            Some(Ok(found)) => {
                news = found.iter().any(|(_, by_agent)| *by_agent);
                self.known.borrow_mut().extend(found);
            }
            _ => {}
        }
        let asked = std::mem::take(&mut *self.asked.borrow_mut());
        *reading = (!asked.is_empty()).then(|| {
            let (tell, told) = mpsc::channel();
            let read = move || tell.send(asked.into_iter().map(|path| (path.clone(), begins_by_an_agent(&path))).collect());
            let _ = thread::Builder::new().name("openings".into()).spawn(read);
            told
        });
        news
    }
}

/// Whether the first message in this transcript is one an agent sent through T3 Code.
fn begins_by_an_agent(transcript: &Path) -> bool {
    if transcript.extension().is_none_or(|e| e != "jsonl") {
        return false;
    }
    // Antigravity cuts long messages in one file and keeps them whole in the other.
    let whole = transcript.with_file_name("transcript_full.jsonl");
    let path = if transcript.ends_with("transcript.jsonl") && whole.is_file() { whole } else { transcript.to_path_buf() };
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut lines = std::io::BufReader::new(file.take(256 * 1024)).split(b'\n').map_while(Result::ok);
    let first = lines.find_map(|line| first_words(&serde_json::from_slice(&line).ok()?));
    first.is_some_and(|text| is_from_an_agent(&text))
}

/// What the person's side says in this line of a transcript, if it is one of theirs.
fn first_words(line: &serde_json::Value) -> Option<String> {
    let content = match line["type"].as_str()? {
        "user" if line["isMeta"] != true => &line["message"]["content"],
        "USER_INPUT" => &line["content"],
        _ => return None,
    };
    let text = match content.as_array() {
        Some(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n"),
        None => content.as_str()?.to_string(),
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Antigravity's messages come wrapped, with T3 Code's own instructions before them.
fn is_from_an_agent(text: &str) -> bool {
    let text = text.split_once("</t3_code_instructions>").map_or(text, |(_, rest)| rest).trim_start();
    text.strip_prefix("<USER_REQUEST>").unwrap_or(text).trim_start().starts_with(FROM_AN_AGENT)
}

/// The finished runs of a project that stand behind one line, each with the agents that worked for it.
#[derive(Default)]
pub(super) struct FoldedRuns<'a> {
    pub(super) sessions: Vec<&'a SessionRecord>,
    runs: usize,
    ordered: usize,
}

impl FoldedRuns<'_> {
    /// How many there are, and what they are. Their agents do not count.
    pub(super) fn label(&self) -> String {
        let what = match self.ordered {
            0 => "one-off",
            n if n == self.runs => "delegated",
            _ => "one-off & delegated",
        };
        format!("{} {what} {}", self.runs, if self.runs == 1 { "run" } else { "runs" })
    }
}

/// `root` and every agent under it.
fn tree_of<'a>(root: &'a SessionRecord, agents: &HashMap<&'a str, Vec<&'a SessionRecord>>) -> Vec<&'a SessionRecord> {
    let mut tree = vec![root];
    let mut seen: HashSet<&str> = HashSet::from([root.id.as_str()]);
    let mut i = 0;
    while i < tree.len() {
        let of = agents.get(tree[i].id.as_str()).map_or(&[][..], Vec::as_slice);
        tree.extend(of.iter().copied().filter(|a| seen.insert(a.id.as_str())));
        i += 1;
    }
    tree
}

impl RelayUiState {
    /// Whether an agent ordered this short run through T3 Code, and the person wrote nothing in it. The agent that
    /// ordered it reads its answer.
    pub(super) fn is_ordered(&self, s: &SessionRecord) -> bool {
        if s.is_subagent || s.turn_count > 2 {
            return false;
        }
        // Skip only known harness/assistant XML wrapper notes, not pasted HTML from the user.
        let is_harness_xml = |t: &str| {
            let s = t.trim_start();
            ["<system-reminder>", "<command-", "<local-command-", "<task-notification>"].iter().any(|p| s.starts_with(p))
        };
        let mut said = s.recent_messages.iter().filter(|m| m.role == "user" && (is_from_an_agent(&m.text) || !is_harness_xml(&m.text))).peekable();
        if said.peek().is_some() {
            return said.all(|m| is_from_an_agent(&m.text));
        }
        !s.status.is_active() && s.source_path.as_deref().is_some_and(|path| self.openings.by_an_agent(path, self.thumb_sync_mode))
    }

    /// Whether this session by itself is a finished run nobody comes back to.
    pub(super) fn is_done_with(&self, s: &SessionRecord, now: DateTime<Utc>) -> bool {
        let kept = s.pinned || s.custom_title.is_some() || !s.notes.is_empty() || s.live.is_some() || s.status.is_active() || !s.pending_questions.is_empty();
        let rests = || s.updated_at.is_none_or(|t| now - t >= ORDERED_RESTS);
        self.runs.for_session(&s.id).is_none() && (s.is_one_off(now) || (!kept && rests() && self.is_ordered(s)))
    }

    /// Parts the finished runs of a project from its conversations. A run's agents go with it: left behind, each would
    /// stand in the list as a session of its own.
    pub(super) fn fold_runs<'a>(&'a self, sessions: Vec<&'a SessionRecord>, now: DateTime<Utc>) -> (FoldedRuns<'a>, Vec<&'a SessionRecord>) {
        let agents = agents_by_session(&sessions, &self.team.started);
        let under: HashSet<&str> = agents.values().flatten().map(|s| s.id.as_str()).collect();
        let stays = |s: &SessionRecord| {
            let seen = self.selected_session_id.as_deref() == Some(s.id.as_str()) || s.pinned || self.waits_for_person(s);
            seen || s.status.is_active() || self.runs.for_session(&s.id).is_some() || !(s.is_subagent || self.is_done_with(s, now))
        };
        let mut folded = FoldedRuns::default();
        let mut inside: HashSet<&str> = HashSet::new();
        for root in sessions.iter().copied().filter(|s| !under.contains(s.id.as_str()) && self.is_done_with(s, now)) {
            let tree = tree_of(root, &agents);
            if tree.iter().any(|s| stays(s)) {
                continue;
            }
            folded.runs += 1;
            folded.ordered += usize::from(self.is_ordered(root));
            inside.extend(tree.iter().map(|s| s.id.as_str()));
        }
        let (runs, rest) = sessions.into_iter().partition(|s| inside.contains(s.id.as_str()));
        folded.sessions = runs;
        (folded, rest)
    }

    /// Something the list needs is still being read: a project's picture, or how a conversation began.
    pub(crate) fn sidebar_waits(&self) -> bool {
        self.project_icons.is_waiting() || self.openings.is_waiting()
    }

    /// Takes in what was read for the list since.
    pub(crate) fn drain_sidebar(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.project_icons.drain(ui);
        if self.openings.drain() {
            self.refresh_sidebar_threads(ui, ids);
        }
    }

    /// The sessions with a job in the build queue, and whether it runs already.
    pub(super) fn jobs_by_session(&self) -> HashMap<String, bool> {
        let mut found = HashMap::new();
        for view in self.anvil_status.iter().flat_map(|st| &st.slots).filter(|v| super::jobs::is_live_job(&v.slot)) {
            if let Some(s) = self.job_session(&view.slot) {
                *found.entry(s.id.clone()).or_insert(false) |= view.slot.state == hearth_core::anvil::SlotState::Running;
            }
        }
        found
    }

    fn section_now(&self, tree: &[&SessionRecord], now: DateTime<Utc>) -> Option<Section> {
        let root = tree[0];
        let recent = |s: &SessionRecord| s.live.is_some() || self.runs.for_session(&s.id).is_some() || s.updated_at.is_some_and(|t| now - t < WAITS_AT_MOST);
        let asks = |s: &&SessionRecord| !s.is_subagent && self.row_state(s) == Some(RowState::Asks) && recent(s);
        let state = self.row_state(root);
        // How it went is for the agent that ordered it. Only a question comes to the person.
        let ordered = self.is_ordered(root);
        if tree.iter().any(|s| asks(s)) || (state == Some(RowState::Failed) && self.failed_unseen.contains(&root.id) && !ordered) {
            return Some(Section::NeedsYou);
        }
        let agent_works = tree[1..].iter().any(|s| s.status.is_active() || self.runs.for_session(&s.id).is_some());
        match state {
            Some(RowState::Works(_) | RowState::Stopping | RowState::Job { .. }) => Some(Section::Working),
            _ if agent_works => Some(Section::Working),
            Some(RowState::New | RowState::Asked) if recent(root) && !ordered => Some(Section::NeedsYou),
            _ => None,
        }
    }

    /// Takes what needs the person and what works out of `sessions`. While the pointer is on the list each stays where
    /// it was. `before`: the lines as they stand now.
    pub(super) fn lift<'a>(&'a self, sessions: &[&'a SessionRecord], before: &[(Id, Id, String)], now: DateTime<Utc>) -> Lifted<'a> {
        let agents = agents_by_session(sessions, &self.team.started);
        let under: HashSet<&str> = agents.values().flatten().map(|s| s.id.as_str()).collect();
        let mut found = Lifted::default();
        let mut waits: Vec<(u8, Option<DateTime<Utc>>, String)> = Vec::new();
        for root in sessions.iter().filter(|s| !under.contains(s.id.as_str())) {
            let tree = tree_of(root, &agents);
            let section = self.section_now(&tree, now);
            if section == Some(Section::NeedsYou) {
                let who = tree.iter().find(|s| !s.is_subagent && self.row_state(s) == Some(RowState::Asks)).unwrap_or(root);
                waits.push((self.urgency(who), who.updated_at, who.id.clone()));
            }
            let held = self.list_held.as_ref().is_some_and(|ranks| ranks.contains_key(&root.id));
            let section = if held { self.sections.get(&root.id).copied() } else { section };
            let Some(section) = section else { continue };
            found.at.extend(tree.iter().map(|s| (s.id.as_str(), section)));
            match section {
                Section::NeedsYou => found.needs.push(tree),
                Section::Working => found.works.push(tree),
            }
        }
        waits.sort();
        found.asking = waits.into_iter().map(|w| w.2).collect();
        // What blocks an agent first, then what has waited longest.
        let line: HashMap<&str, usize> = before.iter().enumerate().map(|(i, r)| (r.2.as_str(), i)).collect();
        let rank: HashMap<&str, usize> = found.asking.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
        let place = |tree: &Vec<&SessionRecord>| {
            let was = self.list_held.as_ref().and_then(|_| line.get(tree[0].id.as_str()).copied()).unwrap_or(usize::MAX);
            (was, tree.iter().filter_map(|s| rank.get(s.id.as_str()).copied()).min().unwrap_or(usize::MAX))
        };
        let mut needs = std::mem::take(&mut found.needs);
        needs.sort_by_cached_key(place);
        found.needs = needs;
        found
    }

    fn urgency(&self, s: &SessionRecord) -> u8 {
        match self.row_state(s) {
            Some(RowState::Asks) => 0,
            Some(RowState::Failed) => 1,
            _ => 2,
        }
    }

    /// The next session that waits for the person and that the key has not opened in this round.
    pub(super) fn next_asking(&mut self) -> Option<String> {
        let asking = &self.asking;
        self.asked_round.retain(|id| asking.contains(id));
        let open = self.selected_session_id.as_deref();
        let next = |round: &[String]| asking.iter().find(|id| Some(id.as_str()) != open && !round.contains(id)).cloned();
        let found = next(&self.asked_round).or_else(|| {
            self.asked_round.clear();
            next(&[])
        });
        self.asked_round.extend(found.clone());
        found
    }
}

/// Whether an answer ends with a question to the person.
pub(crate) fn ends_asking(answer: &str) -> bool {
    let last = answer.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    last.trim_end_matches(['*', '_', '`', '"', '\'', ')', '\u{201d}', '\u{bb}', ' ']).ends_with('?')
}
