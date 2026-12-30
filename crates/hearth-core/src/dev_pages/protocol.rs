//! What an agent's command and Hearth's window say to each other about pages: one line of JSON each way.
//!
//! [`Envelope`], [`Op`] and [`PageAct`] have no `Debug`: the first holds the door's secret, the others what an agent types
//! into a page, which can be a password. Neither may end up in a log.

use super::viewport::Preset;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Both sides must speak the same one.
pub const VERSION: u32 = 1;

/// `t1`, `t2`, …: never given out twice while the window is open.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TabId(pub String);

impl std::fmt::Display for TabId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Not allowed, whoever asks.
    Refused,
    BadRequest,
    /// Not an address of this PC.
    NotLocal,
    /// Another session's page.
    NotYours,
    NoTab,
    /// No room for one more page.
    Full,
    /// The page has changed since the snapshot the reference comes from.
    Stale,
    NotFound,
    /// More than one element fits.
    Many,
    /// Something else lies on top of the element.
    Covered,
    Timeout,
    Engine,
    Crashed,
}

/// Why something was not done, in words for whoever asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fail {
    pub code: ErrorCode,
    pub say: String,
}

impl Fail {
    pub fn new(code: ErrorCode, say: impl Into<String>) -> Fail {
        Fail { code, say: say.into() }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.say)
    }
}

impl std::error::Error for Fail {}

#[derive(Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub token: String,
    /// The session that asks. Its pages are its own.
    pub session: String,
    #[serde(default)]
    pub project: Option<String>,
    pub op: Op,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    /// A page of the caller's that already has this `label` is used again instead of opening one more.
    Open {
        url: String,
        #[serde(default)]
        viewport: Preset,
        #[serde(default)]
        label: Option<String>,
    },
    List {
        #[serde(default)]
        all: bool,
    },
    Snap {
        tab: TabId,
    },
    Act {
        tab: TabId,
        act: PageAct,
    },
    Viewport {
        tab: TabId,
        viewport: Preset,
    },
    Shot {
        tab: TabId,
    },
    Console {
        tab: TabId,
        #[serde(default)]
        clear: bool,
    },
    Close {
        tab: TabId,
    },
}

/// A `target` is a reference from the last snapshot (`@e3`) or a CSS selector that fits one element.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageAct {
    Click {
        target: String,
    },
    /// Puts `value` in place of what the field holds.
    Fill {
        target: String,
        value: String,
    },
    /// Writes where the cursor is.
    Type {
        value: String,
    },
    Press {
        key: String,
    },
    Scroll {
        #[serde(default)]
        dx: i64,
        #[serde(default)]
        dy: i64,
    },
    Wait {
        kind: WaitKind,
        #[serde(default)]
        ms: Option<u64>,
    },
}

/// What to wait for.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    /// Until the element is there to be seen.
    Target(String),
    /// Until the page shows these words.
    Text(String),
    /// Until the element can no longer be seen.
    Gone(String),
    /// Just the time.
    Time,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok { data: Value },
    Err { code: ErrorCode, say: String },
}

impl From<Result<Value, Fail>> for Reply {
    fn from(done: Result<Value, Fail>) -> Reply {
        match done {
            Ok(data) => Reply::Ok { data },
            Err(Fail { code, say }) => Reply::Err { code, say },
        }
    }
}

impl Reply {
    pub fn into_result(self) -> Result<Value, Fail> {
        match self {
            Reply::Ok { data } => Ok(data),
            Reply::Err { code, say } => Err(Fail { code, say }),
        }
    }
}

/// One page as the window's strip and the `list` command show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabRow {
    pub id: TabId,
    /// [`HUMAN`](super::HUMAN) for a page the person opened.
    pub owner_session: String,
    pub project: Option<String>,
    pub label: Option<String>,
    /// Of another session's page, no more than its `origin`.
    pub url: String,
    pub origin: String,
    pub title: String,
    pub viewport: Preset,
    pub asleep: bool,
    pub pinned: bool,
    /// Errors in its console since it was last loaded on purpose or its console cleared.
    pub errors: usize,
    /// The places outside this PC it was kept from reaching.
    pub blocked_hosts: Vec<String>,
    /// It is being opened, or an order is being carried out on it.
    pub busy: bool,
    /// How long ago it was last used.
    pub last_used_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_order_with_only_what_it_needs_is_read() {
        let e: Envelope = serde_json::from_value(json!({
            "v": 1, "token": "x", "session": "s", "op": { "open": { "url": "http://localhost" } },
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(e.project.is_none());
        assert!(matches!(e.op, Op::Open { viewport: Preset::Desktop, label: None, .. }));
    }

    #[test]
    fn every_order_comes_back_from_the_wire_as_it_was() {
        let tab = || TabId("t1".into());
        let acts = [
            PageAct::Click { target: "@e1".into() },
            PageAct::Fill { target: "#a".into(), value: "b".into() },
            PageAct::Type { value: "c".into() },
            PageAct::Press { key: "Enter".into() },
            PageAct::Scroll { dx: 0, dy: -300 },
            PageAct::Wait { kind: WaitKind::Text("Saved".into()), ms: Some(5) },
            PageAct::Wait { kind: WaitKind::Time, ms: None },
        ];
        let mut ops: Vec<Op> = acts.into_iter().map(|act| Op::Act { tab: tab(), act }).collect();
        ops.extend([
            Op::Open { url: "u".into(), viewport: Preset::Mobile, label: Some("l".into()) },
            Op::List { all: true },
            Op::Snap { tab: tab() },
            Op::Viewport { tab: tab(), viewport: Preset::Custom { width: 300, height: 300 } },
            Op::Shot { tab: tab() },
            Op::Console { tab: tab(), clear: true },
            Op::Close { tab: tab() },
        ]);
        for op in ops {
            let sent = serde_json::to_value(&op).unwrap();
            let Ok(got) = serde_json::from_value::<Op>(sent.clone()) else { panic!("{sent}") };
            assert_eq!(serde_json::to_value(&got).unwrap(), sent);
        }
    }

    #[test]
    fn a_reply_is_a_result_on_the_wire() {
        let no: Reply = Err(Fail::new(ErrorCode::NotYours, "no")).into();
        assert_eq!(serde_json::to_value(&no).unwrap(), json!({ "err": { "code": "not_yours", "say": "no" } }));
        assert_eq!(no.into_result(), Err(Fail::new(ErrorCode::NotYours, "no")));
        assert_eq!(Reply::Ok { data: json!(1) }.into_result(), Ok(json!(1)));
    }
}
