//! Answers the person stopped. Claude Code writes in its transcript neither their words nor that they were stopped, so
//! Hearth keeps both: they stay in the conversation after the next message, and after Hearth is opened again.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const FILE: &str = "stopped-answers.json";
/// The newest are kept.
const KEPT: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct StoppedAnswer {
    pub session: String,
    /// When its question was sent.
    pub sent_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    /// What was written until then; nothing when it was stopped before the first word.
    pub parts: Vec<String>,
}

#[derive(Default)]
pub struct StoppedAnswers {
    list: Vec<StoppedAnswer>,
    file: Option<PathBuf>,
}

impl StoppedAnswers {
    pub fn load(state_dir: &Path) -> Self {
        let file = state_dir.join(FILE);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let all: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        StoppedAnswers { list: all.iter().filter_map(read).collect(), file: Some(file) }
    }

    pub fn of<'a>(&'a self, session: &'a str) -> impl Iterator<Item = &'a StoppedAnswer> {
        self.list.iter().filter(move |s| s.session == session)
    }

    pub fn keep(&mut self, answer: StoppedAnswer) -> Result<(), String> {
        self.list.push(answer);
        self.list.drain(..self.list.len().saturating_sub(KEPT));
        let Some(file) = &self.file else { return Ok(()) };
        let all: Vec<Value> = self.list.iter().map(|s| json!({"session": s.session, "sent_at": s.sent_at.to_rfc3339(), "ended_at": s.ended_at.to_rfc3339(), "parts": s.parts})).collect();
        let new = file.with_extension("json.new");
        let written = std::fs::write(&new, Value::from(all).to_string()).and_then(|()| std::fs::rename(&new, file));
        written.map_err(|e| format!("The stopped answer is not saved: {e}"))
    }
}

fn read(v: &Value) -> Option<StoppedAnswer> {
    let time = |key: &str| Some(DateTime::parse_from_rfc3339(v[key].as_str()?).ok()?.with_timezone(&Utc));
    let sent_at = time("sent_at")?;
    Some(StoppedAnswer {
        session: v["session"].as_str()?.to_string(),
        sent_at,
        // One kept by an older Hearth does not say.
        ended_at: time("ended_at").unwrap_or(sent_at + chrono::Duration::seconds(2)),
        parts: v["parts"].as_array()?.iter().filter_map(|p| p.as_str().map(str::to_string)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_there_again_after_a_restart_and_the_oldest_go() {
        let dir = std::env::temp_dir().join(format!("hearth-stopped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let answer = |n: usize| StoppedAnswer { session: format!("s{}", n % 2), sent_at: Utc::now(), ended_at: Utc::now(), parts: vec![format!("Once {n}")] };
        let mut all = StoppedAnswers::load(&dir);
        let first = answer(1);
        all.keep(first.clone()).unwrap();
        assert_eq!(StoppedAnswers::load(&dir).of("s1").collect::<Vec<_>>(), [&first]);
        for n in 2..=KEPT + 1 {
            all.keep(answer(n)).unwrap();
        }
        let back = StoppedAnswers::load(&dir);
        assert_eq!((back.list.len(), back.list[0].parts[0].as_str()), (KEPT, "Once 2"));
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(StoppedAnswers::load(&dir).list.len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
