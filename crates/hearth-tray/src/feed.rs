//! What `follow` hands the UI thread: either what serve's scan and Anvil say now, or that serve is not answering.

use crate::anvil_line::AnvilLine;
use crate::tray_state::SessionView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub sessions: Vec<SessionView>,
    pub anvil: AnvilLine,
    pub unread_mail: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feed {
    Live(Observation),
    /// No serve answers (or it is an older build without the shared scan); the next try is 30 s away.
    ServeDown,
}
