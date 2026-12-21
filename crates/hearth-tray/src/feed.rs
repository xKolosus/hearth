//! What `follow` hands the UI thread: either what serve's scan and Anvil say now, or that serve is not answering.

use crate::anvil_line::AnvilLine;
use crate::tray_state::SessionView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub sessions: Vec<SessionView>,
    pub anvil: AnvilLine,
    pub unread_mail: u32,
    /// One line per provider with quota buckets in the stored snapshot ("CLAUDE quota: 5h 40% left (2h) · Wk 70% left").
    pub quota: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed {
    Live(Observation),
    /// No serve answers (or it is an older build without the shared scan); the next try is 30 s away.
    ServeDown,
}
