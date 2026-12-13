//! Terminal input as the TUI means it: single keys, or text pasted at once. Windows consoles have no bracketed
//! paste: a paste arrives as a burst of key presses, so `q` in a pasted line used to quit and `h` to hand off. A
//! burst of printable keys read in one go is therefore text: its Enter keys are line breaks, never "send", and its
//! letters never run as commands. Elsewhere, bracketed paste delivers the same as one event.

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::Duration;

/// Printable keys in one read from this many on are a paste. Two quick keys from a person can queue while the
/// screen draws; four cannot.
const PASTE_MIN_KEYS: usize = 4;
/// Events taken in one read at most, so a huge paste cannot stall the loop.
const MAX_EVENTS: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(KeyCode, KeyModifiers),
    Paste(String),
    /// A resize or anything else that only needs a redraw.
    Other,
}

/// Waits up to `wait` for input, then takes everything already waiting, grouped into keys and pastes.
pub fn read_input(wait: Duration) -> Vec<Input> {
    if !event::poll(wait).unwrap_or(false) {
        return Vec::new();
    }
    let mut events = Vec::new();
    while events.len() < MAX_EVENTS {
        match event::read() {
            Ok(ev) => events.push(ev),
            Err(_) => break,
        }
        if !event::poll(Duration::ZERO).unwrap_or(false) {
            break;
        }
    }
    group(events)
}

fn printable(k: &KeyEvent) -> Option<char> {
    if k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
        return None;
    }
    match k.code {
        KeyCode::Char(c) => Some(c),
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        _ => None,
    }
}

/// One read's events as the TUI should act on them (pure, so the rule is tested without a terminal).
pub fn group(events: Vec<Event>) -> Vec<Input> {
    let presses: Vec<&KeyEvent> = events
        .iter()
        .filter_map(|e| match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => Some(k),
            _ => None,
        })
        .collect();
    let is_paste = presses.len() >= PASTE_MIN_KEYS && presses.iter().all(|k| printable(k).is_some());
    if is_paste {
        let text: String = presses.iter().filter_map(|k| printable(k)).collect();
        let mut out = vec![Input::Paste(text)];
        out.extend(events.iter().filter(|e| !matches!(e, Event::Key(_))).map(|_| Input::Other));
        return out;
    }
    events
        .into_iter()
        .filter_map(|e| match e {
            Event::Key(k) if k.kind == KeyEventKind::Release => None,
            Event::Key(k) => Some(Input::Key(k.code, k.modifiers)),
            Event::Paste(text) => Some(Input::Paste(text)),
            _ => Some(Input::Other),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventState;

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Press, state: KeyEventState::NONE })
    }

    fn release(code: KeyCode) -> Event {
        Event::Key(KeyEvent { code, modifiers: KeyModifiers::NONE, kind: KeyEventKind::Release, state: KeyEventState::NONE })
    }

    fn typed(text: &str) -> Vec<Event> {
        text.chars()
            .flat_map(|c| {
                let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
                [key(code), release(code)]
            })
            .collect()
    }

    #[test]
    fn a_pasted_burst_is_text_and_its_letters_never_run_as_commands() {
        let got = group(typed("fix it\nq then h\n"));
        assert_eq!(got, vec![Input::Paste("fix it\nq then h\n".into())]);
    }

    #[test]
    fn single_keys_stay_keys() {
        assert_eq!(group(typed("q")), vec![Input::Key(KeyCode::Char('q'), KeyModifiers::NONE)]);
        assert_eq!(group(typed("jk")).len(), 2, "two quick keys from a person are still keys");
        let with_arrow = [typed("abc"), vec![key(KeyCode::Down)]].concat();
        assert_eq!(group(with_arrow).len(), 4, "a burst with a non-text key is not a paste");
    }

    #[test]
    fn a_bracketed_paste_is_text_too() {
        assert_eq!(group(vec![Event::Paste("a\nb".into())]), vec![Input::Paste("a\nb".into())]);
    }
}
