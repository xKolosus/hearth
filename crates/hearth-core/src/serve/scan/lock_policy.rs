//! What the machine's build lock (Parrots master's build.lock) allows Hearth's background work to do. The one
//! place that reads meaning into a lock line, for serve's scanner and the CLI alike.

/// What the machine's build lock allows a scan to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockState {
    Free,
    /// A build holds the machine: only named files may be read.
    Held,
    /// A timed measurement is running: nothing at all.
    Timed,
}

pub fn lock_state(line: Option<&str>) -> LockState {
    match line.map(str::trim) {
        None | Some("") => LockState::Free,
        Some(l) if l.starts_with("timed:") => LockState::Timed,
        Some(_) => LockState::Held,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_line_says_what_a_scan_may_do() {
        assert_eq!(lock_state(None), LockState::Free);
        assert_eq!(lock_state(Some("  \n")), LockState::Free);
        assert_eq!(lock_state(Some("parrots-characters slot_gait30, cap 20 min")), LockState::Held);
        assert_eq!(lock_state(Some("timed: hyperpane A/B round 3")), LockState::Timed);
    }
}
