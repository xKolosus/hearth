//! A focus: one project goes first until a time the person sets. This file holds what a focus is, which jobs are its
//! project's, and where it is kept; how it orders the queue is `focus_turns`. Its two tables are added without a schema
//! bump, like `anvil_slot_order`, so an older Hearth simply ignores them.

use super::slot::{SlotId, SlotState};
use super::store::RECENT_FINISHED;
use crate::db::HearthDb;
use crate::path_key::path_parts;
use chrono::{DateTime, Days, Duration, NaiveTime, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// The longest a focus may last, and the longest one may be made to last by changing it, before a waiting job of
/// another project goes first once.
pub const MAX_FOCUS_HOURS: i64 = 24;
/// The longest project name and reason kept.
const NAME_CHARS: usize = 80;
const WHY_CHARS: usize = 200;

/// One project goes first until `until`. Only the person sets or ends it (`hearth anvil focus`): no agent's tool does,
/// and `set_by` tells when it came from inside an agent's session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    /// The project's name, as people say it.
    pub project: String,
    /// Its repository's main folder, when known: then every worktree and folder of that repository counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub until: DateTime<Utc>,
    /// Other projects' jobs wait until the end, even when there is room.
    #[serde(default)]
    pub only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_by: Option<String>,
}

/// One line of at most `most` characters, or `None` when nothing is left.
fn one_line(text: &str, most: usize) -> Option<String> {
    let line = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    let line: String = line.join(" ").chars().take(most).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_string())
}

fn folder_name(folder: &str) -> Option<String> {
    Path::new(folder).file_name().map(|n| n.to_string_lossy().to_string())
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Focus {
    /// The focus as it is kept, or why it cannot be: it needs a project and an end, at most a day from `now`.
    pub fn checked(self, now: DateTime<Utc>) -> Result<Focus, String> {
        let project = one_line(&self.project, NAME_CHARS).ok_or("a focus needs a project")?;
        if self.until <= now {
            return Err("a focus needs an end that is still to come".into());
        }
        if self.until - now > Duration::hours(MAX_FOCUS_HOURS) {
            return Err(format!("a focus lasts at most {MAX_FOCUS_HOURS} hours"));
        }
        Ok(Focus {
            project,
            folder: self.folder.filter(|f| !f.trim().is_empty()),
            why: self.why.as_deref().and_then(|w| one_line(w, WHY_CHARS)),
            set_by: self.set_by.as_deref().and_then(|w| one_line(w, NAME_CHARS)),
            ..self
        })
    }

    /// The project's name with a capital, as a sentence starts.
    pub fn title(&self) -> String {
        let mut letters = self.project.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
    }

    /// "Hearth goes first until 21:45", with the end as the reader's clock shows it.
    pub fn line(&self, ends_at: &str) -> String {
        let project = self.title();
        if self.only {
            format!("only {project} runs until {ends_at}")
        } else {
            format!("{project} goes first until {ends_at}")
        }
    }

    /// Whether a job is this project's: by its repository's folder when both are known, whatever name it was given;
    /// else by its name (`--repo`), case ignored.
    pub fn covers(&self, folder: Option<&str>, repo: &str) -> bool {
        match (folder, self.folder.as_deref()) {
            (Some(job), Some(mine)) => path_parts(Path::new(job)) == path_parts(Path::new(mine)),
            (Some(job), None) => {
                same_name(repo, &self.project) || folder_name(job).is_some_and(|n| same_name(&n, &self.project))
            }
            (None, mine) => {
                same_name(repo, &self.project)
                    || mine.and_then(folder_name).is_some_and(|n| same_name(&n, repo))
            }
        }
    }
}

/// The next time a clock in the zone of `now` shows `text` ("21:45"), today or tomorrow.
pub fn next_clock<Tz: TimeZone>(text: &str, now: DateTime<Tz>) -> Result<DateTime<Utc>, String> {
    let bad = || format!("\"{text}\" is not a time of day such as 21:45");
    let time = NaiveTime::parse_from_str(text.trim(), "%H:%M").map_err(|_| bad())?;
    let today = now.date_naive();
    [Some(today), today.checked_add_days(Days::new(1))]
        .into_iter()
        .flatten()
        .filter_map(|day| now.timezone().from_local_datetime(&day.and_time(time)).earliest())
        .find(|at| *at > now)
        .map(|at| at.with_timezone(&Utc))
        .ok_or_else(bad)
}

/// The focus that is on, and what keeps the others from never getting a turn. Kept whole in hearth.db.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusBook {
    pub active: Option<Focus>,
    /// When this unbroken time of one focus after another began.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// When the last focus ended.
    #[serde(default)]
    pub ended_at: Option<DateTime<Utc>>,
    /// One job of another project, waiting since before this, goes first even during the focus.
    #[serde(default)]
    pub owed_before: Option<DateTime<Utc>>,
}

/// What Anvil knows of a slot for a focus, beside its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotProject {
    /// The main folder of the repository the job runs in.
    pub folder: Option<String>,
    /// How many jobs of its own project started ahead of it during a focus, for a long job.
    pub passed: u8,
}

impl SlotProject {
    pub fn is_default(&self) -> bool {
        *self == SlotProject::default()
    }
}

pub(crate) fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS anvil_focus (
             id INTEGER PRIMARY KEY CHECK (id = 1),
             book TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS anvil_slot_project (
             slot_id INTEGER PRIMARY KEY,
             folder TEXT,
             passed INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|e| format!("sqlite migrate anvil_focus: {e}"))
}

impl HearthDb {
    pub fn save_anvil_focus(&self, book: &FocusBook) -> Result<(), String> {
        let text = serde_json::to_string(book).map_err(|e| format!("save anvil focus: {e}"))?;
        self.conn
            .execute(
                "INSERT INTO anvil_focus (id, book) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET book = excluded.book",
                params![text],
            )
            .map(|_| ())
            .map_err(|e| format!("save anvil focus: {e}"))
    }

    /// The stored focus; an empty book when none was ever set.
    pub fn load_anvil_focus(&self) -> Result<FocusBook, String> {
        let text: Option<String> = self
            .conn
            .query_row("SELECT book FROM anvil_focus WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| format!("anvil focus: {e}"))?;
        text.map_or(Ok(FocusBook::default()), |t| serde_json::from_str(&t).map_err(|e| format!("anvil focus: {e}")))
    }

    pub fn save_anvil_project(&self, id: SlotId, p: &SlotProject) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO anvil_slot_project (slot_id, folder, passed) VALUES (?1, ?2, ?3)
                 ON CONFLICT(slot_id) DO UPDATE SET folder = excluded.folder, passed = excluded.passed",
                params![id as i64, p.folder, p.passed],
            )
            .map(|_| ())
            .map_err(|e| format!("save anvil project {id}: {e}"))
    }

    /// The projects of queued and running slots: what a restarted serve gives its scheduler back.
    pub fn load_live_anvil_projects(&self) -> Result<HashMap<SlotId, SlotProject>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.slot_id, p.folder, p.passed FROM anvil_slot_project p
                 JOIN anvil_slots s ON s.id = p.slot_id WHERE s.state IN (?1, ?2)",
            )
            .map_err(|e| format!("anvil projects: {e}"))?;
        let rows = stmt
            .query_map(params![SlotState::Queued.as_str(), SlotState::Running.as_str()], |r| {
                let passed = r.get::<_, i64>(2)?.clamp(0, i64::from(u8::MAX)) as u8;
                Ok((r.get::<_, i64>(0)?.max(0) as SlotId, SlotProject { folder: r.get(1)?, passed }))
            })
            .map_err(|e| format!("anvil projects: {e}"))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// The main folder of the repository each kept slot runs in, where known.
    pub fn load_anvil_folders(&self) -> Result<HashMap<SlotId, String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT slot_id, folder FROM anvil_slot_project WHERE folder IS NOT NULL")
            .map_err(|e| format!("anvil folders: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?.max(0) as SlotId, r.get(1)?)))
            .map_err(|e| format!("anvil folders: {e}"))?;
        rows.collect::<Result<_, _>>().map_err(|e| format!("anvil folders: {e}"))
    }

    /// Forgets the projects of slots that are neither queued nor running, but for the last finished ones that are still
    /// shown. Returns how many went.
    pub fn prune_anvil_projects(&self) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM anvil_slot_project
                 WHERE slot_id NOT IN (SELECT id FROM anvil_slots WHERE state IN (?1, ?2))
                   AND slot_id NOT IN (SELECT id FROM anvil_slots WHERE state NOT IN (?1, ?2) ORDER BY id DESC LIMIT ?3)",
                params![SlotState::Queued.as_str(), SlotState::Running.as_str(), RECENT_FINISHED],
            )
            .map_err(|e| format!("prune anvil projects: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 23, h, m, 0).unwrap()
    }

    fn focus(project: &str, folder: Option<&str>) -> Focus {
        Focus {
            project: project.into(),
            folder: folder.map(str::to_string),
            until: at(21, 45),
            only: false,
            why: None,
            set_by: None,
        }
    }

    #[test]
    fn a_focus_needs_a_project_and_an_end_within_a_day() {
        let now = at(12, 0);
        let ends = |until| Focus { until, ..focus("hearth", None) }.checked(now);
        assert!(ends(at(12, 1)).is_ok() && ends(now + Duration::hours(24)).is_ok());
        assert!(ends(now).unwrap_err().contains("still to come"));
        assert!(ends(now - Duration::minutes(1)).is_err());
        assert!(ends(now + Duration::hours(24) + Duration::seconds(1)).unwrap_err().contains("24 hours"));
        assert!(focus(" \n ", None).checked(now).unwrap_err().contains("project"));
        let loose = Focus { why: Some(" the\nrelease ".into()), set_by: Some(" ".into()), ..focus(" hearth ", Some(" ")) };
        let kept = loose.checked(now).unwrap();
        assert_eq!((kept.project.as_str(), kept.why.as_deref()), ("hearth", Some("the release")));
        assert_eq!((kept.set_by, kept.folder), (None, None));
    }

    #[test]
    fn a_focus_reads_as_a_sentence() {
        let f = focus("hearth", None);
        assert_eq!(f.line("21:45"), "Hearth goes first until 21:45");
        assert_eq!(Focus { only: true, ..f }.line("21:45"), "only Hearth runs until 21:45");
    }

    #[test]
    fn a_job_is_the_projects_by_its_folder_first_and_by_its_name_only_without_one() {
        let f = focus("hearth", Some("/code/hearth"));
        assert!(f.covers(Some("/code/hearth"), "anything"), "whatever name it was given");
        assert!(!f.covers(Some("/code/lore"), "hearth"), "its folder is another project's");
        assert!(!f.covers(Some("/code/hearth-site"), "hearth-site"));
        assert!(f.covers(None, " HEARTH "));
        assert!(!f.covers(None, "hearth-site"));
        let named = focus("The front end", Some("/code/hearth"));
        assert!(named.covers(None, "hearth"), "a job without a folder may give the folder's name");
        let nowhere = focus("Hearth", None);
        assert!(nowhere.covers(Some("/code/hearth"), "x") && nowhere.covers(Some("/elsewhere"), "hearth"));
        assert!(!nowhere.covers(Some("/code/lore"), "lore"));
    }

    #[test]
    fn a_time_of_day_is_the_next_one_on_the_persons_clock() {
        let zone = FixedOffset::east_opt(3600).unwrap();
        let now = at(17, 0).with_timezone(&zone); // 18:00 there
        assert_eq!(next_clock("21:45", now), Ok(at(20, 45)));
        assert_eq!(next_clock(" 7:05 ", now), Ok(at(6, 5) + Duration::days(1)), "past today: tomorrow's");
        assert_eq!(next_clock("18:00", now), Ok(at(17, 0) + Duration::days(1)), "now is not to come");
        for bad in ["", "soon", "25:00", "21.45", "21:45:10"] {
            assert!(next_clock(bad, now).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_focus_and_the_projects_of_live_slots_are_kept() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = HearthDb::open_path(&dir.path().join("hearth.db")).unwrap();
        migrate(&db.conn).unwrap();
        assert_eq!(db.load_anvil_focus(), Ok(FocusBook::default()));
        let active = Some(focus("hearth", Some("/code/hearth")));
        let book = FocusBook { active, since: Some(at(9, 0)), ..FocusBook::default() };
        db.save_anvil_focus(&FocusBook::default()).unwrap();
        db.save_anvil_focus(&book).unwrap();
        assert_eq!(db.load_anvil_focus(), Ok(book));
        db.save_anvil_project(7, &SlotProject { folder: Some("/code/hearth".into()), passed: 1 }).unwrap();
        assert!(db.load_live_anvil_projects().unwrap().is_empty(), "slot 7 is not a live row");
        assert_eq!(db.prune_anvil_projects(), Ok(1));
    }
}
