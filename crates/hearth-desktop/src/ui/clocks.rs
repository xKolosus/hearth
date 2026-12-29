//! Times that move on their own: a label that says how long ago, or how long is left, is written again when its words
//! change, without anything being built again. A label out of sight waits until it is seen.

use super::*;
use hyperpane::widgets::Kind;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

type Words = Box<dyn Fn(DateTime<Utc>) -> String>;

/// What stands on the node now, and how to say it at another time.
struct Clock {
    said: String,
    words: Words,
    /// A picture painted from the time: repainted when `words` changes, which it never shows.
    paints: bool,
}

thread_local! {
    /// By node. A freed node's number is used again, so a clock counts only while its label still says what it wrote.
    static CLOCKS: RefCell<HashMap<Id, Clock>> = RefCell::default();
    /// When the times on screen last moved.
    static TICKED: Cell<Option<DateTime<Utc>>> = const { Cell::new(None) };
}

/// Keeps `label` saying what `words` gives for the time. The label was made with the words for `now`.
pub(super) fn keep(label: Id, now: DateTime<Utc>, words: impl Fn(DateTime<Utc>) -> String + 'static) {
    add(label, now, Box::new(words), false);
}

/// Repaints `node`, a picture drawn from the time, whenever `state` changes.
pub(super) fn repaint(node: Id, now: DateTime<Utc>, state: impl Fn(DateTime<Utc>) -> String + 'static) {
    add(node, now, Box::new(state), true);
}

/// A label that says how long ago `ts` was.
pub(super) fn keep_ago(label: Id, ts: Option<DateTime<Utc>>, now: DateTime<Utc>) {
    if ts.is_some() {
        keep(label, now, move |now| format_ago(ts, now));
    }
}

fn add(node: Id, now: DateTime<Utc>, words: Words, paints: bool) {
    let clock = Clock { said: words(now), words, paints };
    CLOCKS.with_borrow_mut(|all| all.insert(node, clock));
}

/// The time that the clocks on screen show now. A label built between two ticks says this one, so that its seconds do not
/// run ahead and then stand still.
pub(super) fn shown(now: DateTime<Utc>) -> DateTime<Utc> {
    let fresh = |at: &DateTime<Utc>| (0..2000).contains(&(now - *at).num_milliseconds());
    TICKED.get().filter(fresh).unwrap_or(now)
}

/// Brings the times on screen up to `now`, once a second.
pub(crate) fn tick(ui: &mut Ui, now: DateTime<Utc>) {
    TICKED.set(Some(now));
    CLOCKS.with_borrow_mut(|all| {
        all.retain(|&id, clock| {
            if !still_ours(ui, id, clock) {
                return false;
            }
            if !on_screen(ui, id) {
                return true;
            }
            let words = (clock.words)(now);
            if words != clock.said {
                if clock.paints {
                    ui.mark_dirty(id);
                } else {
                    ui.set_text(id, &words);
                }
                clock.said = words;
            }
            true
        });
    });
}

fn still_ours(ui: &Ui, id: Id, clock: &Clock) -> bool {
    let Some(node) = ui.nodes.get(id).filter(|n| n.parent.is_some()) else { return false };
    match &node.kind {
        Kind::Text(label) => !clock.paints && label.run.text == clock.said,
        Kind::Paint(_) => clock.paints,
        _ => false,
    }
}

fn on_screen(ui: &Ui, id: Id) -> bool {
    let mut at = Some(id);
    while let Some(n) = at {
        let node = &ui.nodes[n];
        if !node.visible {
            return false;
        }
        at = node.parent;
    }
    !ui.nodes[id].vis.is_empty()
}

/// How many clocks run, for the tests.
#[cfg(test)]
pub(crate) fn count() -> usize {
    CLOCKS.with_borrow(HashMap::len)
}
