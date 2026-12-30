//! What is done to a page, step by step, in the browser's own protocol. An agent's order becomes a fixed row of calls; its
//! words are only ever values in them. Nothing here runs a program that an agent or a page wrote, and the one function that
//! runs in a page at all is [`SET_VALUE`].

use super::address::LocalUrl;
use super::protocol::{ErrorCode, Fail, PageAct, TabId, WaitKind};
use super::registry::{stale, SnapRefs};
use super::snap::{read, shows, Snapped};
use super::viewport::Viewport;
use super::{shots, Engine, Load};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CALL_WITHIN: Duration = Duration::from_secs(5);
/// Reading or drawing a whole page takes longer.
const WHOLE_PAGE_WITHIN: Duration = Duration::from_secs(15);
/// After this the order is answered though the page still loads.
const LOAD_WITHIN: Duration = Duration::from_secs(10);
const WAIT_MS: u64 = 10_000;
const MAX_WAIT_MS: u64 = 30_000;
const LOOK_EVERY: Duration = Duration::from_millis(200);
const MAX_SELECTOR: usize = 1_000;
/// Elements a selector may fit that a wait looks at.
const MAX_LOOKED_AT: usize = 20;
const MAX_SCROLL: i64 = 10_000;

/// Sets a field that cannot be typed into: a list, a date, a time, a slider, a color. It runs apart from the page's own
/// programs, and gets the value as an argument.
const SET_VALUE: &str = "function (value) {
  if (this.disabled) return 'disabled';
  if (this.tagName === 'SELECT') {
    const all = Array.from(this.options);
    const found = all.find(o => o.value === value) || all.find(o => o.label.trim() === value.trim());
    if (!found) return 'missing';
    if (found.disabled) return 'disabled';
    if (this.multiple) all.forEach(o => { o.selected = false; });
    found.selected = true;
  } else {
    this.value = value;
    const kept = this.type === 'color' ? this.value.toLowerCase() === value.toLowerCase() : (this.value !== '' || value === '');
    if (!kept) return 'refused';
  }
  this.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
  this.dispatchEvent(new Event('change', { bubbles: true }));
  return 'done';
}";
/// Kinds of `<input>` that [`SET_VALUE`] is for.
const SET_KINDS: &[&str] = &["date", "time", "datetime-local", "month", "week", "range", "color"];
const NO_TEXT_KINDS: &[&str] = &["checkbox", "radio", "button", "submit", "reset", "image", "hidden"];

struct Key {
    name: &'static str,
    key: &'static str,
    number: u32,
    text: &'static str,
}

const fn key(name: &'static str, number: u32) -> Key {
    Key { name, key: name, number, text: "" }
}

/// The keys that may be pressed. None of them with Control or Alt: those are the browser's.
static KEYS: [Key; 14] = [
    Key { name: "Enter", key: "Enter", number: 13, text: "\r" },
    key("Tab", 9),
    key("Escape", 27),
    key("Backspace", 8),
    key("Delete", 46),
    key("ArrowUp", 38),
    key("ArrowDown", 40),
    key("ArrowLeft", 37),
    key("ArrowRight", 39),
    key("Home", 36),
    key("End", 35),
    key("PageUp", 33),
    key("PageDown", 34),
    Key { name: "Space", key: " ", number: 32, text: " " },
];

fn bad(say: impl Into<String>) -> Fail {
    Fail::new(ErrorCode::BadRequest, say)
}

fn odd(what: &str) -> Fail {
    Fail::new(ErrorCode::Engine, format!("The browser's answer about {what} cannot be read."))
}

/// One page and how it is shown.
pub(super) struct Page<'a> {
    pub(super) engine: &'a dyn Engine,
    pub(super) tab: &'a TabId,
    pub(super) viewport: Viewport,
}

/// An element, as the browser describes it.
struct Element {
    /// The browser's number for it, which stays the same while the document does.
    node: i64,
    tag: String,
    attributes: Vec<(String, String)>,
}

impl Element {
    fn of(described: &Value) -> Option<Element> {
        let node = &described["node"];
        let flat: Vec<&str> = node["attributes"].as_array().into_iter().flatten().map(|a| a.as_str().unwrap_or_default()).collect();
        Some(Element {
            node: node["backendNodeId"].as_i64()?,
            tag: node["nodeName"].as_str()?.to_ascii_uppercase(),
            attributes: flat.chunks_exact(2).map(|pair| (pair[0].to_ascii_lowercase(), pair[1].to_string())).collect(),
        })
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// The type of an `<input>`; of anything else, nothing.
    fn kind(&self) -> String {
        if self.tag == "INPUT" { self.attribute("type").unwrap_or("text").trim().to_ascii_lowercase() } else { String::new() }
    }

    /// Also a password field that a "show" button has turned into plain text.
    fn is_secret(&self) -> bool {
        let meant_for = self.attribute("autocomplete").unwrap_or_default().to_ascii_lowercase();
        self.kind() == "password" || ["password", "one-time-code", "cc-number", "cc-csc"].iter().any(|s| meant_for.contains(s))
    }

    fn takes_text(&self) -> bool {
        match self.tag.as_str() {
            "INPUT" => !NO_TEXT_KINDS.contains(&self.kind().as_str()),
            "TEXTAREA" => true,
            _ => {
                let editable = self.attribute("contenteditable").is_some_and(|v| !v.eq_ignore_ascii_case("false"));
                editable || matches!(self.attribute("role"), Some("textbox" | "searchbox" | "combobox"))
            }
        }
    }
}

impl Page<'_> {
    fn raw(&self, method: &'static str, params: Value, within: Duration) -> Result<String, Fail> {
        self.engine.cdp(self.tab, method, params, within)
    }

    fn ask(&self, method: &'static str, params: Value, within: Duration) -> Result<Value, Fail> {
        let answer = self.raw(method, params, within)?;
        if answer.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&answer).map_err(|_| odd(method))
    }

    fn call(&self, method: &'static str, params: Value) -> Result<Value, Fail> {
        self.ask(method, params, CALL_WITHIN)
    }

    /// Before a page loads, and again after it wakes: its console is heard and it looks as it was asked to.
    pub(super) fn prepare(&self) -> Result<(), Fail> {
        // Not `Page.enable`: from then on the browser would wait for this side to close every dialog.
        // The first call after a cold engine start can wait for WebView2 to come up.
        self.ask("Runtime.enable", json!({}), WHOLE_PAGE_WITHIN)?;
        self.call("Log.enable", json!({}))?;
        let version = self.call("Browser.getVersion", json!({}))?;
        for (method, params) in self.viewport.orders(&version)? {
            self.call(method, params)?;
        }
        Ok(())
    }

    /// Goes to `url` and waits until it is there, or for as long as an order may take.
    pub(super) fn go(&self, url: &LocalUrl) -> Result<Load, Fail> {
        self.engine.go(self.tab, url)?;
        self.settle()
    }

    pub(super) fn settle(&self) -> Result<Load, Fail> {
        let until = Instant::now() + LOAD_WITHIN;
        loop {
            let load = self.engine.page(self.tab)?.load;
            if load != Load::Loading || Instant::now() >= until {
                return Ok(load);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn generation(&self) -> Result<u64, Fail> {
        Ok(self.engine.page(self.tab)?.generation)
    }

    /// The page as text, and the references in it.
    pub(super) fn snap(&self) -> Result<(Snapped, SnapRefs), Fail> {
        // A page that moves on meanwhile is read once more: references to a mix of two would lead anywhere.
        for _ in 0..2 {
            let generation = self.generation()?;
            let tree = self.ask("Accessibility.getFullAXTree", json!({}), WHOLE_PAGE_WITHIN)?;
            let snapped = read(&tree, &mut |node| self.describe(json!({ "backendNodeId": node })).map_or(true, |e| e.is_secret()));
            if self.generation()? == generation {
                let refs = SnapRefs { generation, map: snapped.refs.clone() };
                return Ok((snapped, refs));
            }
        }
        Err(Fail::new(ErrorCode::Stale, "The page is moving on to another one. Try again in a moment."))
    }

    /// Carries out one order and says in a word what was done. `refs` are those of the page's last snapshot.
    pub(super) fn act(&self, act: &PageAct, refs: Option<&SnapRefs>) -> Result<&'static str, Fail> {
        match act {
            PageAct::Click { target } => self.click(&self.find(target, refs)?),
            PageAct::Fill { target, value } => self.fill(&self.find(target, refs)?, value),
            PageAct::Type { value } if value.is_empty() => Err(bad("There is nothing to type.")),
            PageAct::Type { value } => self.call("Input.insertText", json!({ "text": value })).map(|_| "typed"),
            PageAct::Press { key } => self.press(key),
            PageAct::Scroll { dx, dy } => self.scroll(*dx, *dy),
            PageAct::Wait { kind, ms } => self.wait(kind, *ms, refs),
        }
    }

    fn describe(&self, which: Value) -> Result<Element, Fail> {
        Element::of(&self.call("DOM.describeNode", which)?).ok_or_else(|| odd("an element"))
    }

    /// The one element `target` means.
    fn find(&self, target: &str, refs: Option<&SnapRefs>) -> Result<Element, Fail> {
        if target.starts_with('@') {
            let node = refs.ok_or_else(stale)?.node(target, self.generation()?)?;
            // Asked for once, the browser also keeps the numbers that later calls use.
            self.call("DOM.getDocument", json!({ "depth": 0 }))?;
            let gone = |f: Fail| if f.code == ErrorCode::Engine { stale() } else { f };
            return self.describe(json!({ "backendNodeId": node })).map_err(gone);
        }
        match self.fitting(target)?.as_slice() {
            [one] => self.describe(json!({ "nodeId": one })),
            [] => Err(Fail::new(ErrorCode::NotFound, "Nothing on the page fits that selector.")),
            many => Err(Fail::new(ErrorCode::Many, format!("{} elements fit that selector. Write one that fits a single element, or use a reference from a snapshot.", many.len()))),
        }
    }

    /// The elements a CSS selector fits, by the numbers the browser gives them for this moment.
    fn fitting(&self, selector: &str) -> Result<Vec<i64>, Fail> {
        if selector.trim().is_empty() || selector.len() > MAX_SELECTOR {
            return Err(bad("Name the element with a reference from a snapshot (@e3) or a CSS selector."));
        }
        let document = self.call("DOM.getDocument", json!({ "depth": 0 }))?;
        let root = document["root"]["nodeId"].as_i64().ok_or_else(|| odd("the page"))?;
        let not_understood = |f: Fail| {
            let about_the_selector = f.code == ErrorCode::Engine && ["querying", "selector"].iter().any(|w| f.say.to_ascii_lowercase().contains(w));
            if about_the_selector { bad("The browser does not understand that CSS selector.") } else { f }
        };
        let found = self.call("DOM.querySelectorAll", json!({ "nodeId": root, "selector": selector })).map_err(not_understood)?;
        Ok(found["nodeIds"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect())
    }

    fn click(&self, element: &Element) -> Result<&'static str, Fail> {
        match (element.tag.as_str(), element.kind().as_str()) {
            ("SELECT" | "OPTION", _) => return Err(Fail::new(ErrorCode::Refused, "A list opens outside the page, where it cannot be clicked: use fill on the list, with the choice as the value.")),
            (_, "color") => return Err(Fail::new(ErrorCode::Refused, "A color field opens a window of its own: use fill, with a color such as #336699.")),
            (_, "file") => return Err(Fail::new(ErrorCode::Refused, "A field for files opens a window of its own. Only the person can choose a file.")),
            _ => {}
        }
        self.call("DOM.scrollIntoViewIfNeeded", json!({ "backendNodeId": element.node }))?;
        let quads = self.call("DOM.getContentQuads", json!({ "backendNodeId": element.node }))?;
        let seen = self.call("Page.getLayoutMetrics", json!({}))?;
        let seen = &seen["cssLayoutViewport"];
        let or = |v: &Value, other: f64| v.as_f64().unwrap_or(other);
        let (width, height) = (or(&seen["clientWidth"], self.viewport.width.into()), or(&seen["clientHeight"], self.viewport.height.into()));
        let (x, y) = middle(&quads["quads"], width, height).ok_or_else(|| Fail::new(ErrorCode::NotFound, "The element is there but takes no room on the page, so it cannot be clicked."))?;
        // The browser finds an element by its place in the whole document, and clicks by the place in view.
        let place = json!({ "x": x + or(&seen["pageX"], 0.0) as i64, "y": y + or(&seen["pageY"], 0.0) as i64 });
        let hit = self.call("DOM.getNodeForLocation", place)?["backendNodeId"].as_i64().ok_or_else(|| odd("what lies there"))?;
        if hit != element.node {
            let inside = self.raw("DOM.describeNode", json!({ "backendNodeId": element.node, "depth": -1, "pierce": true }), CALL_WITHIN)?;
            if !holds_node(&inside, hit) {
                let over = self.describe(json!({ "backendNodeId": hit })).map(|e| e.tag.to_ascii_lowercase()).unwrap_or_default();
                let over: String = over.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
                let over = if over.is_empty() { "Something".to_string() } else { format!("A <{over}> element") };
                return Err(Fail::new(ErrorCode::Covered, format!("{over} lies over it, and would get the click. Close or move that first.")));
            }
        }
        if self.viewport.touch {
            let down = self.call("Input.dispatchTouchEvent", json!({ "type": "touchStart", "touchPoints": [{ "x": x, "y": y }] }));
            // Lifted in any case: a finger left on the page would spoil what comes next.
            let up = self.call("Input.dispatchTouchEvent", json!({ "type": "touchEnd", "touchPoints": [] }));
            return down.and(up).map(|_| "tapped");
        }
        let mouse = |kind: &str, buttons: u32| {
            let button = if kind == "mouseMoved" { "none" } else { "left" };
            let clicks = u32::from(kind != "mouseMoved");
            self.call("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": clicks }))
        };
        mouse("mouseMoved", 0)?;
        let down = mouse("mousePressed", 1);
        let up = mouse("mouseReleased", 0);
        down.and(up).map(|_| "clicked")
    }

    fn fill(&self, element: &Element, value: &str) -> Result<&'static str, Fail> {
        let kind = element.kind();
        if kind == "file" {
            return Err(Fail::new(ErrorCode::Refused, "Only the person can choose a file."));
        }
        if element.tag == "SELECT" || SET_KINDS.contains(&kind.as_str()) {
            return self.set_value(element, value);
        }
        if !element.takes_text() {
            return Err(bad(if matches!(kind.as_str(), "checkbox" | "radio") { "That is ticked, not filled in: use click." } else { "That is not a field, so there is nothing to fill in." }));
        }
        if element.attribute("disabled").is_some() || element.attribute("readonly").is_some() {
            return Err(Fail::new(ErrorCode::Refused, "The page does not let anyone change that field."));
        }
        let cannot = |f: Fail| if f.code == ErrorCode::Engine { bad("The cursor cannot be put in that field.") } else { f };
        self.call("DOM.focus", json!({ "backendNodeId": element.node })).map_err(cannot)?;
        let select_all = json!({
            "type": "rawKeyDown", "modifiers": 2, "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65, "commands": ["selectAll"],
        });
        self.call("Input.dispatchKeyEvent", select_all)?;
        self.call("Input.dispatchKeyEvent", json!({ "type": "keyUp", "modifiers": 2, "key": "a", "code": "KeyA", "windowsVirtualKeyCode": 65 }))?;
        if value.is_empty() {
            self.press("Delete")?;
        } else {
            self.call("Input.insertText", json!({ "text": value }))?;
        }
        Ok("filled")
    }

    fn set_value(&self, element: &Element, value: &str) -> Result<&'static str, Fail> {
        let frame = self.call("Page.getFrameTree", json!({}))?;
        let frame = frame["frameTree"]["frame"]["id"].as_str().ok_or_else(|| odd("the page"))?;
        let world = self.call("Page.createIsolatedWorld", json!({ "frameId": frame, "worldName": "hearth" }))?;
        let world = world["executionContextId"].as_i64().ok_or_else(|| odd("the page"))?;
        let object = self.call("DOM.resolveNode", json!({ "backendNodeId": element.node, "executionContextId": world }))?;
        let object = object["object"]["objectId"].as_str().ok_or_else(|| odd("an element"))?;
        let order = json!({ "objectId": object, "functionDeclaration": SET_VALUE, "arguments": [{ "value": value }], "returnByValue": true, "silent": true });
        let done = self.call("Runtime.callFunctionOn", order);
        let _ = self.call("Runtime.releaseObject", json!({ "objectId": object }));
        match done?["result"]["value"].as_str() {
            Some("done") => Ok("filled"),
            Some("missing") => Err(Fail::new(ErrorCode::NotFound, "The list has no such choice. Take a snapshot to see its choices.")),
            Some("disabled") => Err(Fail::new(ErrorCode::Refused, "The page does not let anyone choose that.")),
            Some("refused") => Err(bad("The field does not take that value. A date is written 2026-12-31, a time 14:30, a color #336699.")),
            _ => Err(odd("the field")),
        }
    }

    fn press(&self, name: &str) -> Result<&'static str, Fail> {
        let Some(k) = KEYS.iter().find(|k| k.name.eq_ignore_ascii_case(name)) else {
            let known: Vec<&str> = KEYS.iter().map(|k| k.name).collect();
            return Err(bad(format!("These keys can be pressed: {}.", known.join(", "))));
        };
        let mut down = json!({ "type": "rawKeyDown", "key": k.key, "code": k.name, "windowsVirtualKeyCode": k.number });
        let mut up = down.clone();
        up["type"] = json!("keyUp");
        if !k.text.is_empty() {
            down["type"] = json!("keyDown");
            down["text"] = json!(k.text);
        }
        let down = self.call("Input.dispatchKeyEvent", down);
        let up = self.call("Input.dispatchKeyEvent", up);
        down.and(up).map(|_| "pressed")
    }

    fn scroll(&self, dx: i64, dy: i64) -> Result<&'static str, Fail> {
        if (dx, dy) == (0, 0) {
            return Err(bad("Say how far to scroll: down is a positive number of pixels, up a negative one."));
        }
        let (x, y) = (self.viewport.width / 2, self.viewport.height / 2);
        let (dx, dy) = (dx.clamp(-MAX_SCROLL, MAX_SCROLL), dy.clamp(-MAX_SCROLL, MAX_SCROLL));
        self.call("Input.dispatchMouseEvent", json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy })).map(|_| "scrolled")
    }

    fn wait(&self, kind: &WaitKind, ms: Option<u64>, refs: Option<&SnapRefs>) -> Result<&'static str, Fail> {
        let within = Duration::from_millis(ms.unwrap_or(WAIT_MS).min(MAX_WAIT_MS));
        let until = Instant::now() + within;
        loop {
            let there = match kind {
                WaitKind::Time => {
                    std::thread::sleep(within);
                    return Ok("waited");
                }
                WaitKind::Text(words) if words.trim().is_empty() => return Err(bad("Say which words to wait for.")),
                WaitKind::Text(words) => self.ask("Accessibility.getFullAXTree", json!({}), WHOLE_PAGE_WITHIN).map(|tree| shows(&tree, words)),
                WaitKind::Target(target) => self.in_sight(target, refs),
                WaitKind::Gone(target) => match self.in_sight(target, refs) {
                    Err(f) if f.code == ErrorCode::Stale && refs.is_some() => Ok(true),
                    seen => seen.map(|seen| !seen),
                },
            };
            match there {
                Ok(true) => return Ok("there"),
                // The page may be between two documents: that passes.
                Err(f) if f.code != ErrorCode::Engine => return Err(f),
                _ => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let what = if matches!(kind, WaitKind::Gone(_)) { "It is still there" } else { "It did not appear" };
                return Err(Fail::new(ErrorCode::Timeout, format!("{what} after {} ms.", within.as_millis())));
            }
            std::thread::sleep(left.min(LOOK_EVERY));
        }
    }

    /// Whether what `target` means takes room on the page. A selector may fit several: one is enough.
    fn in_sight(&self, target: &str, refs: Option<&SnapRefs>) -> Result<bool, Fail> {
        let elements: Vec<Value> = if target.starts_with('@') {
            vec![json!({ "backendNodeId": refs.ok_or_else(stale)?.node(target, self.generation()?)? })]
        } else {
            self.fitting(target)?.into_iter().take(MAX_LOOKED_AT).map(|node| json!({ "nodeId": node })).collect()
        };
        for element in elements {
            match self.call("DOM.getContentQuads", element) {
                Ok(quads) if quads["quads"].as_array().is_some_and(|q| !q.is_empty()) => return Ok(true),
                // What is not shown has no place, and the browser calls asking for it a mistake.
                Err(f) if f.code != ErrorCode::Engine => return Err(f),
                _ => {}
            }
        }
        Ok(false)
    }

    /// A picture of what the page shows now, kept in Hearth's own folder.
    pub(super) fn shot(&self, state_dir: &Path, at_ms: u64) -> Result<PathBuf, Fail> {
        // The picture is cut out of the whole document, so it begins where the page is scrolled to.
        let seen = self.call("Page.getLayoutMetrics", json!({}))?;
        let from = |side: &str| seen["cssLayoutViewport"][side].as_f64().unwrap_or(0.0);
        let clip = json!({ "x": from("pageX"), "y": from("pageY"), "width": self.viewport.width, "height": self.viewport.height, "scale": 1 });
        let picture = self.ask("Page.captureScreenshot", json!({ "format": "png", "clip": clip }), WHOLE_PAGE_WITHIN)?;
        let png = shots::decode_base64(picture["data"].as_str().ok_or_else(|| odd("the picture"))?)?;
        shots::save(state_dir, self.tab, at_ms, &png)
    }
}

/// The middle of the first piece of an element that is in view, in whole pixels. A link over two lines has two pieces, and
/// what lies between them is not the link.
fn middle(quads: &Value, width: f64, height: f64) -> Option<(i64, i64)> {
    quads.as_array()?.iter().find_map(|quad| {
        let corners: Vec<f64> = quad.as_array()?.iter().filter_map(Value::as_f64).collect();
        if corners.len() != 8 {
            return None;
        }
        let side = |first: usize, most: f64| {
            let along = corners.iter().skip(first).step_by(2).copied();
            let (from, to) = along.fold((f64::MAX, f64::MIN), |(low, high), at| (low.min(at), high.max(at)));
            let (from, to) = (from.max(0.0), to.min(most));
            (to - from >= 1.0).then_some(((from + to) / 2.0) as i64)
        };
        Some((side(0, width)?, side(1, height)?))
    })
}

/// Whether `node` is one of the elements in `described`, a `DOM.describeNode` answer. It is looked for in the text because
/// a page may nest deeper than the JSON reader follows. A page's own words cannot pass for it: their quotes are escaped.
fn holds_node(described: &str, node: i64) -> bool {
    const NAME: &str = "\"backendNodeId\"";
    described.match_indices(NAME).any(|(at, _)| {
        let value = described[at + NAME.len()..].trim_start().trim_start_matches(':').trim_start();
        let digits = &value[..value.find(|c: char| !c.is_ascii_digit()).unwrap_or(value.len())];
        digits.parse() == Ok(node)
    })
}

/// A browser that answers what a test tells it to and keeps what it was asked.
#[cfg(test)]
pub(super) mod fake {
    use super::super::{ConsoleEvent, PageNow};
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    pub(crate) struct Fake {
        pub(crate) asked: Mutex<Vec<(String, Value)>>,
        pub(crate) now: Mutex<PageNow>,
        pub(crate) console: Mutex<Vec<ConsoleEvent>>,
        /// Taken in turn; the last one stays.
        answers: Mutex<HashMap<&'static str, Vec<Result<String, Fail>>>>,
    }

    impl Fake {
        /// A page with one button, number 7, that holds element 8.
        pub(crate) fn new() -> Fake {
            let now = PageNow { generation: 1, url: "http://localhost:3000/".into(), title: "Shop".into(), load: Load::Done };
            let fake = Fake { asked: Mutex::default(), now: Mutex::new(now), console: Mutex::default(), answers: Mutex::default() };
            fake.answer("Browser.getVersion", json!({ "product": "Chrome/987.6.5.4", "userAgent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/987.0.0.0" }));
            fake.answer("DOM.getDocument", json!({ "root": { "nodeId": 1 } }));
            fake.answer("DOM.querySelectorAll", json!({ "nodeIds": [70] }));
            fake.element("BUTTON", &[]);
            fake.answer("DOM.getContentQuads", json!({ "quads": [[10, 20, 110, 20, 110, 60, 10, 60]] }));
            fake.answer("Page.getLayoutMetrics", json!({ "cssLayoutViewport": { "pageX": 0, "pageY": 500, "clientWidth": 1280, "clientHeight": 800 } }));
            fake.answer("DOM.getNodeForLocation", json!({ "backendNodeId": 7 }));
            fake.answer("Page.getFrameTree", json!({ "frameTree": { "frame": { "id": "F" } } }));
            fake.answer("Page.createIsolatedWorld", json!({ "executionContextId": 5 }));
            fake.answer("DOM.resolveNode", json!({ "object": { "objectId": "O" } }));
            fake.answer("Runtime.callFunctionOn", json!({ "result": { "value": "done" } }));
            fake.answer("Page.captureScreenshot", json!({ "data": "iVBORw0KGgox" }));
            fake.answer(
                "Accessibility.getFullAXTree",
                json!({ "nodes": [
                    { "nodeId": "1", "role": { "value": "RootWebArea" }, "childIds": ["2", "3"] },
                    { "nodeId": "2", "parentId": "1", "role": { "value": "button" }, "name": { "value": "Pay" }, "backendDOMNodeId": 7 },
                    { "nodeId": "3", "parentId": "1", "role": { "value": "StaticText" }, "name": { "value": "Two items" } },
                ] }),
            );
            fake
        }

        pub(crate) fn answer(&self, method: &'static str, with: Value) {
            self.answers.lock().unwrap().insert(method, vec![Ok(with.to_string())]);
        }

        pub(crate) fn answers(&self, method: &'static str, with: Vec<Result<Value, Fail>>) {
            self.answers.lock().unwrap().insert(method, with.into_iter().map(|a| a.map(|v| v.to_string())).collect());
        }

        /// What element 7 is.
        pub(crate) fn element(&self, tag: &str, attributes: &[&str]) {
            self.answer("DOM.describeNode", json!({ "node": { "backendNodeId": 7, "nodeName": tag, "attributes": attributes, "children": [{ "backendNodeId": 8 }] } }));
        }

        /// What was asked since the last time, by name.
        pub(crate) fn names(&self) -> Vec<String> {
            self.asked.lock().unwrap().drain(..).map(|(name, _)| name).collect()
        }

        fn note(&self, name: &str, tab: &TabId) -> Result<(), Fail> {
            self.asked.lock().unwrap().push((format!("{name} {tab}"), Value::Null));
            Ok(())
        }
    }

    impl Engine for Fake {
        fn open(&self, tab: &TabId, _: Viewport) -> Result<(), Fail> {
            self.note("open", tab)
        }

        fn go(&self, tab: &TabId, url: &LocalUrl) -> Result<(), Fail> {
            let mut now = self.now.lock().unwrap();
            now.generation += 1;
            now.url = url.as_str().into();
            self.note("go", tab)
        }

        fn wake(&self, tab: &TabId) -> Result<(), Fail> {
            self.note("wake", tab)
        }

        fn sleep(&self, tab: &TabId) -> Result<(), Fail> {
            self.note("sleep", tab)
        }

        fn close(&self, tab: &TabId) {
            let _ = self.note("close", tab);
        }

        fn cdp(&self, _: &TabId, method: &'static str, params: Value, _: Duration) -> Result<String, Fail> {
            self.asked.lock().unwrap().push((method.into(), params));
            let mut answers = self.answers.lock().unwrap();
            match answers.get_mut(method) {
                None => Ok("{}".into()),
                Some(left) if left.len() > 1 => left.remove(0),
                Some(left) => left[0].clone(),
            }
        }

        fn page(&self, _: &TabId) -> Result<PageNow, Fail> {
            Ok(self.now.lock().unwrap().clone())
        }

        fn drain_console(&self, _: &TabId) -> Vec<ConsoleEvent> {
            std::mem::take(&mut *self.console.lock().unwrap())
        }

        fn drain_blocked(&self, _: &TabId) -> Vec<String> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;
    use crate::dev_pages::viewport::Preset;

    fn tab() -> TabId {
        TabId("t1".into())
    }

    fn page<'a>(engine: &'a Fake, tab: &'a TabId, preset: Preset) -> Page<'a> {
        Page { engine, tab, viewport: preset.into() }
    }

    fn refs() -> SnapRefs {
        SnapRefs { generation: 1, map: [("@e1".to_string(), 7)].into() }
    }

    fn act(engine: &Fake, act: PageAct) -> Result<&'static str, Fail> {
        page(engine, &tab(), Preset::Desktop).act(&act, Some(&refs()))
    }

    fn click(target: &str) -> PageAct {
        PageAct::Click { target: target.into() }
    }

    fn fill(target: &str, value: &str) -> PageAct {
        PageAct::Fill { target: target.into(), value: value.into() }
    }

    fn wait(kind: WaitKind, ms: u64) -> PageAct {
        PageAct::Wait { kind, ms: Some(ms) }
    }

    fn engine_fail(say: &str) -> Fail {
        Fail::new(ErrorCode::Engine, say)
    }

    /// The parameters of every call of `method`, in turn.
    fn params(engine: &Fake, method: &str) -> Vec<Value> {
        engine.asked.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }

    fn no_input(engine: &Fake) -> bool {
        !engine.asked.lock().unwrap().iter().any(|(m, _)| m.starts_with("Input."))
    }

    #[test]
    fn a_page_is_made_ready_in_this_order() {
        let engine = Fake::new();
        page(&engine, &tab(), Preset::Mobile).prepare().unwrap();
        assert_eq!(params(&engine, "Emulation.setDeviceMetricsOverride")[0]["deviceScaleFactor"], 2.0);
        assert!(params(&engine, "Emulation.setUserAgentOverride")[0]["userAgent"].as_str().unwrap().contains("Chrome/987."));
        assert_eq!(
            engine.names(),
            [
                "Runtime.enable",
                "Log.enable",
                "Browser.getVersion",
                "Emulation.setDeviceMetricsOverride",
                "Emulation.setTouchEmulationEnabled",
                "Emulation.setEmitTouchEventsForMouse",
                "Emulation.setUserAgentOverride",
            ]
        );
    }

    #[test]
    fn a_click_looks_before_it_lands() {
        let engine = Fake::new();
        assert_eq!(act(&engine, click("@e1")), Ok("clicked"));
        assert_eq!(params(&engine, "DOM.getNodeForLocation"), [json!({ "x": 60, "y": 540 })], "the page is scrolled by 500");
        let clicks = params(&engine, "Input.dispatchMouseEvent");
        assert_eq!(clicks[1], json!({ "type": "mousePressed", "x": 60, "y": 40, "button": "left", "buttons": 1, "clickCount": 1 }));
        assert_eq!(clicks[2]["type"], "mouseReleased");
        assert_eq!(
            engine.names(),
            [
                "DOM.getDocument",
                "DOM.describeNode",
                "DOM.scrollIntoViewIfNeeded",
                "DOM.getContentQuads",
                "Page.getLayoutMetrics",
                "DOM.getNodeForLocation",
                "Input.dispatchMouseEvent",
                "Input.dispatchMouseEvent",
                "Input.dispatchMouseEvent",
            ]
        );
    }

    #[test]
    fn on_a_phone_a_click_is_a_tap() {
        let engine = Fake::new();
        let done = page(&engine, &tab(), Preset::Mobile).act(&click("#pay"), None);
        assert_eq!(done, Ok("tapped"));
        assert_eq!(params(&engine, "DOM.querySelectorAll"), [json!({ "nodeId": 1, "selector": "#pay" })]);
        assert_eq!(
            params(&engine, "Input.dispatchTouchEvent"),
            [json!({ "type": "touchStart", "touchPoints": [{ "x": 60, "y": 40 }] }), json!({ "type": "touchEnd", "touchPoints": [] })]
        );
        assert!(params(&engine, "Input.dispatchMouseEvent").is_empty());
    }

    #[test]
    fn a_reference_to_an_earlier_page_is_refused_before_anything_is_touched() {
        let engine = Fake::new();
        engine.now.lock().unwrap().generation = 2;
        assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::Stale);
        assert!(engine.names().is_empty());
        let without = page(&engine, &tab(), Preset::Desktop).act(&click("@e1"), None);
        assert_eq!(without.unwrap_err().code, ErrorCode::Stale, "no snapshot yet");
        engine.now.lock().unwrap().generation = 1;
        assert_eq!(act(&engine, click("@e9")).unwrap_err().code, ErrorCode::NotFound);
        engine.answers("DOM.describeNode", vec![Err(engine_fail("No node with given id found"))]);
        assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::Stale, "the element was taken out of the page");
        assert!(no_input(&engine));
    }

    #[test]
    fn a_selector_must_fit_exactly_one() {
        let engine = Fake::new();
        engine.answer("DOM.querySelectorAll", json!({ "nodeIds": [] }));
        assert_eq!(act(&engine, click(".x")).unwrap_err().code, ErrorCode::NotFound);
        engine.answer("DOM.querySelectorAll", json!({ "nodeIds": [70, 71, 72] }));
        let many = act(&engine, click(".x")).unwrap_err();
        assert!(many.code == ErrorCode::Many && many.say.starts_with("3 elements"), "{many:?}");
        engine.answers("DOM.querySelectorAll", vec![Err(engine_fail("DOM Error while querying"))]);
        for selector in ["[[", "", "  ", &"a".repeat(MAX_SELECTOR + 1)] {
            assert_eq!(act(&engine, click(selector)).unwrap_err().code, ErrorCode::BadRequest);
        }
        assert!(no_input(&engine));
    }

    #[test]
    fn what_is_covered_or_has_no_place_is_not_clicked() {
        let engine = Fake::new();
        engine.answer("DOM.getNodeForLocation", json!({ "backendNodeId": 99 }));
        let covered = act(&engine, click("@e1")).unwrap_err();
        assert_eq!(covered.code, ErrorCode::Covered);
        for quads in [json!([]), json!([[10, 20, 10, 20, 10, 20, 10, 20]]), json!([[10, 900, 90, 900, 90, 950, 10, 950]])] {
            engine.answer("DOM.getContentQuads", json!({ "quads": quads }));
            assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::NotFound);
        }
        assert!(no_input(&engine));
        let engine = Fake::new();
        engine.answer("DOM.getNodeForLocation", json!({ "backendNodeId": 8 }));
        assert_eq!(act(&engine, click("@e1")), Ok("clicked"), "what the button holds is the button");
    }

    #[test]
    fn what_opens_outside_the_page_is_not_clicked() {
        let engine = Fake::new();
        engine.element("SELECT", &[]);
        let list = act(&engine, click("@e1")).unwrap_err();
        assert!(list.code == ErrorCode::Refused && list.say.contains("use fill"), "{list:?}");
        for kind in ["file", "color", "FILE"] {
            engine.element("INPUT", &["type", kind]);
            assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::Refused, "{kind}");
        }
        assert!(no_input(&engine));
    }

    #[test]
    fn a_text_field_is_emptied_and_written_like_a_person_does() {
        let engine = Fake::new();
        engine.element("INPUT", &["type", "email"]);
        assert_eq!(act(&engine, fill("@e1", "a@b.c")), Ok("filled"));
        let keys = params(&engine, "Input.dispatchKeyEvent");
        assert_eq!((&keys[0]["key"], &keys[0]["modifiers"], &keys[0]["commands"][0]), (&json!("a"), &json!(2), &json!("selectAll")));
        assert_eq!(params(&engine, "Input.insertText"), [json!({ "text": "a@b.c" })]);
        assert_eq!(engine.names(), ["DOM.getDocument", "DOM.describeNode", "DOM.focus", "Input.dispatchKeyEvent", "Input.dispatchKeyEvent", "Input.insertText"]);
        assert_eq!(act(&engine, fill("@e1", "")), Ok("filled"));
        assert_eq!(params(&engine, "Input.dispatchKeyEvent")[2]["key"], "Delete");
        assert!(params(&engine, "Input.insertText").is_empty());
    }

    #[test]
    fn only_a_field_that_can_be_changed_is_filled() {
        let engine = Fake::new();
        let cases: [(&str, &[&str], ErrorCode); 6] = [
            ("BUTTON", &[], ErrorCode::BadRequest),
            ("DIV", &[], ErrorCode::BadRequest),
            ("INPUT", &["type", "checkbox"], ErrorCode::BadRequest),
            ("INPUT", &["type", "file"], ErrorCode::Refused),
            ("INPUT", &["readonly", ""], ErrorCode::Refused),
            ("TEXTAREA", &["disabled", ""], ErrorCode::Refused),
        ];
        for (tag, attributes, code) in cases {
            engine.element(tag, attributes);
            assert_eq!(act(&engine, fill("@e1", "x")).unwrap_err().code, code, "{tag} {attributes:?}");
        }
        assert!(no_input(&engine));
        engine.element("DIV", &["contenteditable", ""]);
        assert_eq!(act(&engine, fill("@e1", "x")), Ok("filled"));
    }

    #[test]
    fn a_list_is_set_by_our_own_function_and_the_value_is_only_an_argument() {
        let hostile = "'); fetch('http://localhost:7480'); ('";
        let fields: [(&str, &[&str]); 4] = [("SELECT", &[]), ("INPUT", &["type", "date"]), ("INPUT", &["type", "range"]), ("INPUT", &["type", "color"])];
        for (tag, attributes) in fields {
            let engine = Fake::new();
            engine.element(tag, attributes);
            assert_eq!(act(&engine, fill("@e1", hostile)), Ok("filled"));
            let order = &params(&engine, "Runtime.callFunctionOn")[0];
            assert_eq!(order["functionDeclaration"], SET_VALUE);
            assert_eq!(order["arguments"], json!([{ "value": hostile }]));
            assert_eq!(params(&engine, "DOM.resolveNode")[0]["executionContextId"], 5, "apart from the page's programs");
            assert_eq!(
                engine.names()[2..],
                ["Page.getFrameTree", "Page.createIsolatedWorld", "DOM.resolveNode", "Runtime.callFunctionOn", "Runtime.releaseObject"]
            );
        }
        let engine = Fake::new();
        engine.element("SELECT", &[]);
        for (says, code) in [("missing", ErrorCode::NotFound), ("disabled", ErrorCode::Refused), ("refused", ErrorCode::BadRequest), ("?", ErrorCode::Engine)] {
            engine.answer("Runtime.callFunctionOn", json!({ "result": { "value": says } }));
            assert_eq!(act(&engine, fill("@e1", "x")).unwrap_err().code, code, "{says}");
        }
    }

    #[test]
    fn nothing_an_agent_can_ask_runs_a_program_of_its_own() {
        let engine = Fake::new();
        let own = "alert(1)//own";
        let kinds = || [WaitKind::Target(own.into()), WaitKind::Text(own.into()), WaitKind::Gone(own.into()), WaitKind::Time];
        let elements: [(&str, &[&str]); 4] = [("SELECT", &[]), ("INPUT", &[]), ("INPUT", &["type", "date"]), ("BUTTON", &[])];
        for (tag, attributes) in elements {
            engine.element(tag, attributes);
            let mut acts = vec![click(own), fill(own, own), PageAct::Type { value: own.into() }, PageAct::Press { key: own.into() }, PageAct::Scroll { dx: 1, dy: 1 }];
            acts.extend(kinds().map(|kind| wait(kind, 1)));
            for order in acts {
                let _ = act(&engine, order);
            }
        }
        let asked = engine.asked.lock().unwrap();
        assert!(asked.len() > 30);
        for (method, params) in asked.iter() {
            assert!(!["Runtime.evaluate", "Runtime.compileScript", "Runtime.runScript", "Page.addScriptToEvaluateOnNewDocument", "Page.navigate"].contains(&method.as_str()), "{method}");
            if let Some(function) = params.get("functionDeclaration") {
                assert_eq!(function, SET_VALUE);
            }
            assert!(params.get("expression").is_none());
        }
    }

    #[test]
    fn only_known_keys_are_pressed() {
        let engine = Fake::new();
        assert_eq!(act(&engine, PageAct::Press { key: "Enter".into() }), Ok("pressed"));
        let keys = params(&engine, "Input.dispatchKeyEvent");
        assert_eq!(keys[0], json!({ "type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": "\r" }));
        assert_eq!(keys[1], json!({ "type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13 }));
        engine.names();
        act(&engine, PageAct::Press { key: "Tab".into() }).unwrap();
        assert_eq!(params(&engine, "Input.dispatchKeyEvent")[0]["type"], "rawKeyDown");
        engine.names();
        for key in ["F12", "Control+A", "a", "", "Ctrl+Shift+I"] {
            let fail = act(&engine, PageAct::Press { key: key.into() }).unwrap_err();
            assert!(fail.code == ErrorCode::BadRequest && fail.say.contains("PageDown"), "{fail:?}");
        }
        assert!(no_input(&engine));
    }

    #[test]
    fn a_page_scrolls_from_its_middle_and_not_without_end() {
        let engine = Fake::new();
        assert_eq!(act(&engine, PageAct::Scroll { dx: 0, dy: i64::MAX }), Ok("scrolled"));
        assert_eq!(params(&engine, "Input.dispatchMouseEvent"), [json!({ "type": "mouseWheel", "x": 640, "y": 400, "deltaX": 0, "deltaY": MAX_SCROLL })]);
        assert_eq!(act(&engine, PageAct::Scroll { dx: 0, dy: 0 }).unwrap_err().code, ErrorCode::BadRequest);
    }

    #[test]
    fn a_wait_ends_when_the_thing_is_there_or_the_time_is_up() {
        let engine = Fake::new();
        let gone = || Err(engine_fail("Could not compute content quads."));
        assert_eq!(act(&engine, wait(WaitKind::Text("Two  items".into()), 0)), Ok("there"));
        assert_eq!(act(&engine, wait(WaitKind::Text("Paid".into()), 1)).unwrap_err().code, ErrorCode::Timeout);
        engine.answers("DOM.getContentQuads", vec![gone(), Ok(json!({ "quads": [[0, 0, 1, 0, 1, 1, 0, 1]] }))]);
        assert_eq!(act(&engine, wait(WaitKind::Target("#new".into()), 5_000)), Ok("there"));
        assert_eq!(act(&engine, wait(WaitKind::Gone("@e1".into()), 1)).unwrap_err().code, ErrorCode::Timeout);
        engine.answers("DOM.getContentQuads", vec![gone()]);
        assert_eq!(act(&engine, wait(WaitKind::Gone("@e1".into()), 1)), Ok("there"));
        engine.now.lock().unwrap().generation = 2;
        assert_eq!(act(&engine, wait(WaitKind::Gone("@e1".into()), 1)), Ok("there"), "gone with its page");
        assert_eq!(act(&engine, wait(WaitKind::Target("@e1".into()), 1)).unwrap_err().code, ErrorCode::Stale);
        engine.answers("DOM.getDocument", vec![Err(engine_fail("between two pages"))]);
        assert_eq!(act(&engine, wait(WaitKind::Gone("#x".into()), 1)).unwrap_err().code, ErrorCode::Timeout, "not known is not gone");
        engine.answers("DOM.getDocument", vec![Err(Fail::new(ErrorCode::Crashed, "x"))]);
        assert_eq!(act(&engine, wait(WaitKind::Target("#x".into()), 5_000)).unwrap_err().code, ErrorCode::Crashed);
    }

    #[test]
    fn a_browser_that_does_not_answer_in_time_ends_the_order() {
        let engine = Fake::new();
        engine.answers("DOM.scrollIntoViewIfNeeded", vec![Err(Fail::new(ErrorCode::Timeout, "x"))]);
        assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::Timeout);
        assert!(no_input(&engine));
        engine.answers("Input.dispatchMouseEvent", vec![Ok(json!({})), Err(Fail::new(ErrorCode::Timeout, "x")), Ok(json!({}))]);
        engine.answer("DOM.scrollIntoViewIfNeeded", json!({}));
        assert_eq!(act(&engine, click("@e1")).unwrap_err().code, ErrorCode::Timeout);
        assert_eq!(params(&engine, "Input.dispatchMouseEvent")[2]["type"], "mouseReleased", "the button is let go in any case");
    }

    #[test]
    fn a_snapshot_keeps_its_references_with_the_page_they_are_of() {
        let engine = Fake::new();
        let (snapped, refs) = page(&engine, &tab(), Preset::Desktop).snap().unwrap();
        assert_eq!(refs, SnapRefs { generation: 1, map: [("@e1".to_string(), 7)].into() });
        assert!(snapped.text(&tab(), "9f3c9f3c9f3c", &[]).contains("@e1 button \"Pay\"\n\"Two items\""));
    }

    #[test]
    fn the_browser_is_asked_which_field_is_a_password() {
        let field = json!({ "nodes": [
            { "nodeId": "1", "role": { "value": "RootWebArea" }, "childIds": ["2"] },
            { "nodeId": "2", "parentId": "1", "role": { "value": "textbox" }, "name": { "value": "Code" }, "value": { "value": "hunter2" }, "backendDOMNodeId": 7 },
        ] });
        let text = |engine: &Fake| page(engine, &tab(), Preset::Desktop).snap().unwrap().0.text(&tab(), "m", &[]);
        let engine = Fake::new();
        engine.answer("Accessibility.getFullAXTree", field);
        let passwords: [&[&str]; 3] = [&["type", "password"], &["type", "text", "autocomplete", "current-password"], &["TYPE", "Password"]];
        for attributes in passwords {
            engine.element("INPUT", attributes);
            assert!(text(&engine).contains("(filled)") && !text(&engine).contains("hunter2"), "{attributes:?}");
        }
        engine.element("INPUT", &["type", "text"]);
        assert!(text(&engine).contains("\"hunter2\""));
        engine.answers("DOM.describeNode", vec![Err(engine_fail("no"))]);
        assert!(!text(&engine).contains("hunter2"), "one that cannot be asked about counts as a password");
    }

    #[test]
    fn a_picture_is_of_what_is_in_view() {
        let engine = Fake::new();
        let tmp = tempfile::tempdir().unwrap();
        let path = page(&engine, &tab(), Preset::Mobile).shot(tmp.path(), 1).unwrap();
        assert!(path.starts_with(tmp.path().join("dev-pages").join("shots")) && path.is_file());
        assert_eq!(params(&engine, "Page.captureScreenshot")[0]["clip"], json!({ "x": 0.0, "y": 500.0, "width": 390, "height": 844, "scale": 1 }));
        engine.answer("Page.captureScreenshot", json!({ "data": "bm8=" }));
        assert_eq!(page(&engine, &tab(), Preset::Mobile).shot(tmp.path(), 2).unwrap_err().code, ErrorCode::Engine);
    }

    #[test]
    fn an_element_is_found_in_a_description_however_deep_and_not_in_its_words() {
        let words = json!({ "node": { "backendNodeId": 7, "nodeValue": "\"backendNodeId\":9", "children": [{ "backendNodeId": 12 }] } });
        for text in [words.to_string(), serde_json::to_string_pretty(&words).unwrap()] {
            assert!(holds_node(&text, 7) && holds_node(&text, 12), "{text}");
            assert!(!holds_node(&text, 9) && !holds_node(&text, 1), "{text}");
        }
    }
}
