//! The app as a person uses it: a finger on what is there, with made-up answers of a PC. `HEARTH_PHONE_PICTURES=<folder>`
//! also draws each screen into it, at the size of a common phone.

use hearth_phone::app::{App, Ask};
use hearth_phone::link::{PostError, Said, Why};
use hearth_phone::words::stop_clock_at;
use hyperpane::platform::Insets;
use hyperpane::canvas::Rect;
use hyperpane::widgets::{Kind, Ui};
use serde_json::{json, Value};

const NOW: i64 = 1_798_225_200;

fn at(ago: i64) -> String {
    // Every time of these tests is written as an offset from one second, so no calendar is needed here.
    let t = NOW - ago;
    let (day, s) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let first = 1_798_156_800 / 86_400; // 25 December 2026
    format!("2026-12-{:02}T{:02}:{:02}:{:02}+00:00", 25 + day - first, s / 3_600, s / 60 % 60, s % 60)
}

fn session(id: &str, title: &str, project: &str, provider: &str, doing: Option<&str>, needs: bool, ago: i64) -> Value {
    json!({"id": id, "title": title, "project": project, "provider": provider, "state": "", "active": doing.is_some(), "needs_you": needs, "last_activity": at(ago), "doing": doing, "question": needs})
}

fn sessions() -> Value {
    json!({"sessions": [
        session("s4", "Prices with and without tax", "tidepool-shop", "anthropic", None, false, 7_500),
        session("s1", "Checkout page for guests", "tidepool-shop", "anthropic", Some("Waiting for your answer"), true, 240),
        session("s2", "Export a month of orders", "tidepool-shop", "google", Some("Editing orders_csv.rs"), false, 12),
        session("s3", "Lamp timetable in the harbour visitors' guide", "lighthouse", "anthropic", Some("Running the tests"), false, 5),
        session("s5", "Rain radar tiles load twice", "weather-station", "opencode", None, false, 100_000),
        session("s6", "A smaller picture for the front page", "lighthouse", "groq", None, false, 800_000),
    ]})
}

fn queue() -> Value {
    let job = |state: &str, position: u64, who: &str, project: &str, kind: &str, secs: u64, expected: Option<u64>, private: bool| json!({"id": position, "state": state, "position": position, "who": who, "project": project, "private": private, "kind": kind, "secs": secs, "expected": expected, "tonight": false});
    json!({"running": 1, "queued": 3, "free_cores": 1, "free_ram_mb": 5_800, "jobs": [
        job("queued", 2, "", "", "test", 610, None, true),
        job("running", 0, "tidepool-lead", "tidepool-shop", "test", 412, Some(930), false),
        job("queued", 1, "lighthouse-ui", "lighthouse", "build", 1_895, Some(360), false),
        job("queued", 3, "weather-api", "weather-station", "bench", 70, None, false),
        job("done", 0, "harbour-guide", "lighthouse", "test", 95, None, false),
        job("timed_out", 0, "", "", "build", 1_200, None, true),
    ]})
}

fn usage() -> Value {
    let w = |group: &str, window: &str, left: u32, to_go: i64, over: bool| json!({"group": group, "window": window, "left_percent": left, "resets_at": at(-to_go), "over": over});
    json!({"plans": [
        {"provider": "anthropic", "name": "Anthropic (Claude)", "windows": [w("Claude Models", "5h", 71, 7_800, false), w("Claude Models", "week", 38, 310_000, false)]},
        {"provider": "google", "name": "Antigravity", "windows": [w("Gemini Models", "5h", 92, 15_000, false), w("Gemini Models", "week", 64, 400_000, false), w("Claude & GPT", "week", 0, 187_000, false)]},
    ]})
}

fn page() -> Value {
    let i = |who: &str, text: &str| json!({"at": at(60), "who": who, "text": text});
    json!({"id": "s3", "title": "Lamp timetable", "project": "lighthouse", "provider": "anthropic", "state": "", "doing": "Running the tests", "questions": [],
        "next": 900, "more": false, "older": true, "fresh": true, "items": [
        i("you", "The timetable on the guide's second page is from last winter. Put this year's in, and check that the hours fit the phone."),
        i("agent", "I'll look at where the hours come from first."),
        i("tool", "Read guide/pages/visit.md"), i("tool", "Searched for \"opening hours\""), i("tool", "Ran cargo test -p guide"),
        i("agent", "## What was wrong\nThe page had its **own copy** of the hours. It now reads them from `hours.toml`, as the front page does:\n\n- winter: 10:00 to 16:00\n- from March on: 09:30 to 19:00\n\n```\n[winter]\nopen = \"10:00\"\n```\nOn a phone the table fits without scrolling sideways."),
        i("you", "Nice. Run everything once more?"),
        i("tool", "Ran cargo test"),
    ]})
}

/// How the phone names the first PC to itself.
const KEY: &str = "one";

struct Hand {
    ui: Ui,
    app: App,
    t: f64,
}

impl Hand {
    fn new(pc: Option<&str>) -> Hand {
        stop_clock_at(NOW);
        let (mut ui, mut app) = App::new(pc.iter().map(|n| (KEY.to_string(), n.to_string())).collect());
        ui.size = (412.0, 892.0);
        app.keep_clear(&mut ui, Insets { left: 0.0, top: 36.0, right: 0.0, bottom: 24.0, keyboard: 0.0 });
        let mut h = Hand { ui, app, t: 1.0 };
        h.settle();
        h
    }
    fn full() -> Hand {
        let mut h = Hand::new(Some("demo-pc"));
        h.hear(vec![Said::Sessions(sessions()), Said::Queue(queue()), Said::Usage(usage()), Said::Reached(None)]);
        h
    }
    fn hear(&mut self, said: Vec<Said>) {
        self.hear_from(KEY, said);
    }
    fn hear_from(&mut self, pc: &str, said: Vec<Said>) {
        self.app.hear(&mut self.ui, pc, said);
        self.settle();
    }
    fn settle(&mut self) {
        for _ in 0..1000 {
            for e in self.ui.take_events() {
                self.app.event(&mut self.ui, e);
            }
            self.ui.layout();
            self.t += 1.0 / 60.0;
            if !self.ui.touch_frame(self.t) {
                return;
            }
        }
        panic!("it never rests");
    }
    fn down(&mut self, words: &str) -> (f32, f32) {
        let (x, y) = self.find(words);
        self.t += 1.0;
        self.ui.touch_down(x, y, self.t);
        (x, y)
    }
    fn up(&mut self, (x, y): (f32, f32)) {
        self.t += 0.05;
        if let Some(e) = self.ui.touch_up(x, y, self.t) {
            self.app.event(&mut self.ui, e);
        }
        self.settle();
    }
    fn tap(&mut self, words: &str) {
        let at = self.down(words);
        self.up(at);
    }
    /// All that can be read on the screen, from the top.
    fn read(&self) -> Vec<(String, f32, f32)> {
        let (mut out, mut stack) = (Vec::new(), vec![self.ui.root]);
        while let Some(id) = stack.pop() {
            let n = &self.ui.nodes[id];
            if !n.visible {
                continue;
            }
            let v = n.vis;
            let text = if n.text().is_empty() { self.ui.name(id).unwrap_or_default() } else { n.text() };
            if !text.is_empty() && v.w > 1.0 && v.h > 1.0 {
                out.push((text.to_string(), v.x + v.w / 2.0, v.y + v.h / 2.0));
            }
            stack.extend(n.children.iter().rev());
        }
        out
    }
    fn find(&self, words: &str) -> (f32, f32) {
        let all = self.read();
        let hit = all.iter().find(|t| t.0 == words).or_else(|| all.iter().find(|t| t.0.contains(words)));
        hit.map(|t| (t.1, t.2)).unwrap_or_else(|| panic!("no {words:?} in {all:#?}"))
    }
    /// Where the drawings of this size are, from the top.
    fn drawings(&self, size: f32) -> Vec<Rect> {
        let (mut out, mut stack) = (Vec::new(), vec![self.ui.root]);
        while let Some(id) = stack.pop() {
            let n = &self.ui.nodes[id];
            if n.visible {
                if matches!(n.kind, Kind::Paint(_)) && (n.rect.w - size).abs() < 0.1 && (n.rect.h - size).abs() < 0.1 {
                    out.push(n.rect);
                }
                stack.extend(n.children.iter().rev());
            }
        }
        out
    }
    fn sees(&self, words: &str) -> bool {
        self.read().iter().any(|t| t.0.contains(words))
    }
    fn picture(&mut self, name: &str) {
        self.picture_sized(name, 412.0, 892.0);
    }
    fn picture_sized(&mut self, name: &str, w: f32, h: f32) {
        let Some(dir) = std::env::var_os("HEARTH_PHONE_PICTURES") else { return };
        let scale = 2.0;
        let (_, picture) = hyperpane::skia::render_offscreen(&mut self.ui, (w * scale) as u32, (h * scale) as u32, scale);
        std::fs::create_dir_all(&dir).unwrap();
        let file = std::fs::File::create(std::path::Path::new(&dir).join(format!("app-{name}.png"))).unwrap();
        let mut png = png::Encoder::new(std::io::BufWriter::new(file), picture.width(), picture.height());
        png.set_color(png::ColorType::Rgba);
        png.write_header().unwrap().write_image_data(picture.data()).unwrap();
        self.settle();
    }
}

#[test]
fn now_says_first_what_needs_you_then_who_works_and_what_runs() {
    let mut h = Hand::full();
    h.picture("1-now");
    let order = ["Needs you", "Checkout page for guests", "Working", "Lamp timetable", "Export a month", "Build queue", "tidepool-lead"];
    let ys: Vec<f32> = order.iter().map(|w| h.find(w).1).collect();
    assert!(ys.windows(2).all(|y| y[0] < y[1]), "{ys:?}");
    assert!(!h.sees("Prices with"), "one that rests is no news");
    assert!(h.sees("Now, 1 waiting for you"), "the badge says so on every page");
}

#[test]
fn with_nothing_to_do_it_says_so() {
    let mut h = Hand::new(Some("demo-pc"));
    assert!(h.sees("Reading from your PC"));
    h.hear(vec![Said::Sessions(json!({"sessions": []})), Said::Queue(json!({"jobs": [], "queued": 0}))]);
    assert!(h.sees("Nothing needs you") && h.sees("No agent is working") && h.sees("Nothing is running or waiting"));
    h.picture("7-calm");
}

#[test]
fn sessions_can_be_searched_and_filtered() {
    let mut h = Hand::full();
    h.tap("Sessions");
    h.picture("2-sessions");
    assert!(h.sees("Open now") && h.sees("Last 24 hours") && h.sees("This week") && h.sees("Earlier"));
    h.tap("Needs you");
    assert!(h.sees("Checkout page") && !h.sees("Export a month"));
    h.tap("All");
    h.tap("Search sessions");
    for e in h.ui.insert_text("weather") {
        h.app.event(&mut h.ui, e);
    }
    h.settle();
    assert!(h.sees("Rain radar") && !h.sees("Checkout page"));
}

#[test]
fn a_change_does_not_take_a_row_from_under_the_finger() {
    let mut h = Hand::full();
    let at = h.down("Export a month of orders");
    let mut v = sessions();
    v["sessions"][3]["doing"] = json!("Writing the answer");
    h.hear(vec![Said::Sessions(v)]);
    assert!(h.sees("Writing the answer"));
    h.up(at);
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), Some("s2".into()))]);
}

#[test]
fn a_conversation_opens_at_its_end_and_goes_on_by_itself() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), Some("s3".into()))]);
    h.app.talk_number = 4;
    h.hear(vec![Said::Page(3, json!({"items": [{"who": "you", "text": "of another conversation"}]}))]);
    assert!(!h.sees("another conversation"));
    h.hear(vec![Said::Page(4, page())]);
    h.picture("3-conversation");
    assert!(h.sees("Running the tests") && h.sees("Nice. Run everything") && h.sees("Ran cargo test"));
    let more = json!({"doing": null, "next": 990, "fresh": false, "items": [{"who": "agent", "text": "All 214 tests pass."}]});
    h.hear(vec![Said::Page(4, more)]);
    assert!(h.sees("All 214 tests pass.") && h.sees("Nice. Run everything") && !h.sees("Running the tests"));
    assert!(h.app.back(&mut h.ui));
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), None)]);
    h.settle();
    assert!(h.sees("Needs you"));
}

#[test]
fn steps_fold_out_and_a_question_says_where_to_answer_it() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    let mut v = page();
    v["items"] = json!([{"who": "tool", "text": "Read a.rs"}, {"who": "tool", "text": "Read b.rs"}, {"who": "agent", "text": "Which one?"}]);
    v["questions"] = json!([{"text": "Shall guests get an account?", "options": ["Yes, after they paid", "No"]}]);
    h.hear(vec![Said::Page(0, v)]);
    assert!(h.sees("2 steps") && !h.sees("Read a.rs"));
    h.tap("2 steps");
    assert!(h.sees("Read a.rs"));
    h.picture("4-question");
    assert!(h.sees("Shall guests") && h.sees("No") && h.sees("Answer it on the PC"));
}

#[test]
fn a_thought_is_one_line_until_it_is_tapped_and_folds_again() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    let thought = format!("**Where** do the hours come from? The guide may keep its own copy.\n{}The front page reads them from a file.", "One more place to look at.\n".repeat(60));
    let items = json!([
        {"who": "you", "text": "Put this year's in."},
        {"who": "thought", "thought": thought},
        {"who": "thought", "thought": "  "},
        {"who": "agent", "text": "It had its own copy."},
    ]);
    let ask = json!({"id": "q1", "kind": "permission", "wants": "run a command", "detail": "cargo test", "whole": true, "questions": []});
    let page = |v: &mut Value| (v["items"], v["ask"]) = (items.clone(), ask.clone());
    open_page(&mut h, page);
    h.picture("o-thought");
    let folded = "Thought · Where do the hours come from? The guide…";
    assert!(h.sees(folded) && h.sees("It had its own copy.") && !h.sees("The front page reads"));
    assert_eq!(h.read().iter().filter(|t| t.0.starts_with("Thought")).count(), 1, "one without words is no line");
    let line = h.ui.nodes.iter().find(|n| n.text() == folded).and_then(|n| n.parent).expect("its line");
    assert!(h.ui.nodes[line].rect.h >= 44.0, "room for a finger");
    let was = h.find(folded);
    read_it();
    h.tap(folded);
    h.picture("p-thought-open");
    assert!(h.sees("The front page reads them from a file.") && !h.sees(folded));
    let now = h.find("Thought");
    assert!((now.1 - was.1).abs() < 1.0, "its line stays under the finger, at the end of the page too: {was:?} {now:?}");
    // News leaves it open.
    let more = json!({"may_act": true, "fresh": false, "next": 990, "ask": ask, "items": [{"who": "agent", "text": "Now it reads the file."}]});
    h.hear(vec![Said::Page(0, more)]);
    assert!(h.sees("The front page reads") && (h.find("Thought").1 - was.1).abs() < 1.0);
    h.tap("Thought");
    assert!(h.sees(folded) && !h.sees("The front page reads") && h.sees("Now it reads the file."));
    // The request was read before the thought was opened: folding it does not make the person wait again.
    h.tap("Allow");
    assert_eq!(act(&mut h).2["ask"], "q1");
    // Opened anew, a conversation has all its thoughts folded.
    h.tap(folded);
    back(&mut h);
    h.tap("Lamp timetable");
    open_page(&mut h, page);
    assert!(h.sees(folded) && !h.sees("The front page reads"));
    h.tap("Allow");
    assert!(!h.app.asks().iter().any(|a| matches!(a, Ask::Act { .. })), "it just came");
}

#[test]
fn a_project_has_its_tile_in_the_list_and_where_projects_are_mixed() {
    let named = |h: &Hand, name: &str| h.read().iter().filter(|t| t.0 == name).count();
    let mut h = Hand::full();
    assert_eq!((named(&h, "tidepool-shop"), named(&h, "lighthouse"), h.drawings(18.0).len()), (2, 1, 3), "each row says whose it is");
    h.tap("Sessions");
    assert_eq!(h.drawings(18.0).len(), 6);
    let mut one = sessions();
    one["sessions"].as_array_mut().unwrap().retain(|s| s["project"] == "lighthouse");
    h.hear(vec![Said::Sessions(one)]);
    assert!(h.sees("Lamp timetable") && h.drawings(18.0).is_empty(), "all of one project need no tile");
    h.tap("Projects");
    let mut v = projects();
    v["projects"].as_array_mut().unwrap().push(json!({"name": "hearth", "default_branch": "main", "main_dirty": 0, "worktrees": []}));
    h.hear(vec![Said::Projects(Ok(v))]);
    h.picture("q-project-tiles");
    let tiles = h.drawings(26.0);
    assert_eq!(tiles.len(), 2);
    for (tile, name) in tiles.iter().zip(["harbour", "hearth"]) {
        let (x, y) = h.find(name);
        assert!(tile.right() < x && tile.y < y && y < tile.bottom(), "beside {name}: {tile:?} {x} {y}");
    }
    // Above the letters: the tone of the one, and the charcoal of Hearth's own mark.
    let (_, picture) = hyperpane::skia::render_offscreen(&mut h.ui, 412, 892, 1.0);
    for (tile, want) in tiles.iter().zip([[0x36, 0x29, 0x2D], [0x21, 0x1C, 0x19]]) {
        let at = ((tile.y + 2.5) as usize * 412 + (tile.x + 13.0) as usize) * 4;
        let seen = &picture.data()[at..at + 3];
        assert!(seen.iter().zip(want).all(|(a, b): (&u8, i32)| (*a as i32 - b).abs() < 8), "{seen:x?} {want:x?}");
    }
    h.tap("harbour");
    assert!(h.app.asks().iter().any(|a| matches!(a, Ask::ProjectDiff { project, .. } if project == "harbour")), "its row is tapped as before");
}

#[test]
fn a_long_list_keeps_each_number_on_one_line() {
    for scale in [1.0, 1.6] {
        hyperpane::text::set_text_scale(scale);
        let mut h = Hand::full();
        h.tap("Lamp timetable");
        let list: String = (1..=120).map(|n| format!("{n}. lamp\n")).collect();
        let mut v = page();
        v["items"] = json!([{"who": "agent", "text": list}]);
        h.hear(vec![Said::Page(0, v)]);
        let tall = |sign: &str| h.ui.nodes.iter().find(|n| n.text() == sign).unwrap_or_else(|| panic!("no {sign}")).rect.h;
        for sign in ["10.", "88.", "120."] {
            assert_eq!(tall(sign), tall("1."), "{sign} at text size {scale}");
        }
        h.picture(if scale == 1.0 { "c-list" } else { "c-list-large" });
    }
    hyperpane::text::set_text_scale(1.0);
}

/// The conversation, as a PC gives it to a phone that may answer.
fn open_page(h: &mut Hand, change: impl FnOnce(&mut Value)) {
    let mut v = page();
    v["may_act"] = json!(true);
    change(&mut v);
    h.hear(vec![Said::Page(0, v)]);
}

/// As long as a person needs at least before a request can be answered.
fn read_it() {
    std::thread::sleep(std::time::Duration::from_millis(750));
}

fn write(h: &mut Hand, text: &str) {
    h.tap("Message");
    for e in h.ui.insert_text(text) {
        h.app.event(&mut h.ui, e);
    }
    h.settle();
}

/// The only thing asked of the PC: where, its mark, and what it says.
fn act(h: &mut Hand) -> (&'static str, String, Value) {
    match &h.app.asks()[..] {
        [Ask::Act { pc, path, mark, body }] if pc == KEY => (path, mark.clone(), body.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_message_goes_once_and_its_words_stay_until_the_pc_has_them() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    h.hear(vec![Said::Page(0, page())]);
    assert!(!h.sees("Message") && !h.sees("Send"), "a phone that only watches has nothing to write in");
    open_page(&mut h, |v| v["runs_here"] = json!(true));
    write(&mut h, "Use the winter hours");
    h.picture("7-message");
    h.tap("Send");
    h.tap("Send");
    let (path, mark, body) = act(&mut h);
    assert_eq!((path, &body["id"], &body["text"]), ("/say", &json!("s3"), &json!("Use the winter hours")));
    h.hear(vec![Said::Acted(mark.clone(), Err("The PC does not answer.".into()))]);
    assert!(h.sees("The PC does not answer.") && h.sees("Use the winter hours"));
    h.tap("Send");
    assert_eq!(act(&mut h).1, mark, "the PC can tell that it is the same one");
    h.hear(vec![Said::Acted(mark.clone(), Ok(Some("It reads this at its next step.".into())))]);
    assert!(h.sees("It reads this at its next step.") && !h.sees("Use the winter hours"));
    write(&mut h, "And the summer ones");
    h.tap("Send");
    let second = act(&mut h).1;
    assert_ne!(second, mark);
    h.tap("Stop");
    assert!(h.app.asks().is_empty(), "one thing at a time");
    // The next message is begun while this one is on its way.
    let (x, y) = h.find("And the summer ones");
    h.t += 1.0;
    h.ui.touch_down(x + 100.0, y, h.t);
    h.up((x + 100.0, y));
    for e in h.ui.insert_text("\nThen show me") {
        h.app.event(&mut h.ui, e);
    }
    h.settle();
    h.hear(vec![Said::Acted(second, Ok(None))]);
    assert!(h.sees("Then show me") && !h.sees("And the summer ones"));
    h.tap("Send");
    assert_eq!(act(&mut h).2["text"], "Then show me");
}

#[test]
fn the_keyboard_covers_no_request_and_goes_once_it_is_answered() {
    let bars = |keyboard: f32| Insets { left: 0.0, top: 36.0, right: 0.0, bottom: 24.0, keyboard };
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    open_page(&mut h, |v| v["ask"] = json!({"id": "q1", "kind": "permission", "wants": "run a command", "detail": "cargo test", "whole": true, "questions": []}));
    h.tap("Message");
    assert!(h.ui.focused.is_some());
    h.app.keep_clear(&mut h.ui, bars(300.0));
    h.settle();
    read_it();
    let allow = h.read().into_iter().find(|t| t.0 == "Allow").expect("the button");
    assert!(allow.2 < 892.0 - 300.0 - 60.0, "above the keyboard and the row to write in: {allow:?}");
    h.tap("Allow");
    assert_eq!(h.ui.focused, None);
    // Sent away with Back, it stays away until the row is tapped again.
    h.tap("Message");
    h.app.keep_clear(&mut h.ui, bars(0.0));
    assert_eq!(h.ui.focused, None);
}

#[test]
fn a_permission_is_answered_and_what_is_not_shown_whole_cannot_be_allowed() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    let ask = |whole: bool| json!({"id": "q1", "kind": "permission", "wants": "run a command", "detail": "cargo test -p guide", "whole": whole, "questions": []});
    open_page(&mut h, |v| v["ask"] = ask(true));
    assert!(h.sees("It wants to run a command") && h.sees("cargo test -p guide"));
    h.picture("8-permission");
    h.tap("Allow");
    assert!(h.app.asks().is_empty(), "it just came");
    read_it();
    h.tap("Allow");
    let (path, mark, body) = act(&mut h);
    assert_eq!((path, &body["ask"], &body["reply"]), ("/answer", &json!("q1"), &json!("allow")));
    assert!(!h.sees("Do not allow"), "it is on its way");
    h.hear(vec![Said::Acted(mark, Ok(None))]);
    assert!(!h.sees("It wants to"));
    open_page(&mut h, |v| v["ask"] = ask(false));
    assert!(h.sees("Allow it on the PC") && h.sees("Do not allow"));
    assert!(!h.read().iter().any(|t| t.0 == "Allow"));
    write(&mut h, "Only the guide's tests");
    read_it();
    h.tap("Do not allow");
    let (_, _, body) = act(&mut h);
    assert_eq!((&body["reply"], &body["text"]), (&json!("deny"), &json!("Only the guide's tests")));
    // Another request takes its place under the finger: what is tapped then was meant for the first.

    let second = |id: &str| json!({"id": id, "kind": "permission", "wants": "run a command", "detail": "del /s x", "whole": true, "questions": []});
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    open_page(&mut h, |v| v["ask"] = ask(true));
    open_page(&mut h, |v| v["ask"] = second("q9"));
    h.tap("Allow");
    assert!(h.app.asks().is_empty(), "not read yet");
    std::thread::sleep(std::time::Duration::from_millis(750));
    h.tap("Allow");
    let (_, mark, body) = act(&mut h);
    assert_eq!(body["ask"], "q9");
    // The next one may come right after an answer, where the finger still is.
    h.hear(vec![Said::Acted(mark, Ok(None))]);
    open_page(&mut h, |v| v["ask"] = second("q10"));
    h.tap("Allow");
    assert!(h.app.asks().is_empty(), "a second tap was for the one before");
    // It comes while a finger rests there, and the finger leaves long after.
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    open_page(&mut h, |v| v["ask"] = second("q11"));
    let place = h.find("Allow");
    open_page(&mut h, |_| {});
    h.ui.touch_down(place.0, place.1, 10.0);
    open_page(&mut h, |v| v["ask"] = second("q12"));
    read_it();
    if let Some(e) = h.ui.touch_up(place.0, place.1, 11.0) {
        h.app.event(&mut h.ui, e);
    }
    assert!(h.app.asks().is_empty(), "the finger came down on something else");
    // A long one is read from its top.
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    open_page(&mut h, |_| {});
    open_page(&mut h, |v| {
        v["ask"] = second("long");
        v["ask"]["detail"] = json!(format!("first line\n{}last line", "echo x\n".repeat(80)));
    });
    assert!(h.sees("It wants to run a command") && !h.read().iter().any(|t| t.0 == "Allow"));
    // Told only to watch from now on, it can answer nothing.
    let mut v = page();
    v["ask"] = ask(true);
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.hear(vec![Said::Page(0, v)]);
    assert!(h.sees("this phone may only watch") && !h.sees("Do not allow"));
}

#[test]
fn a_question_is_answered_with_its_options_or_with_own_words() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    let two = json!({"id": "q2", "kind": "questions", "wants": "", "detail": "", "whole": true, "questions": [
        {"text": "Which hours?", "multi": false, "options": [{"label": "Winter", "means": "10:00 to 16:00"}, {"label": "Summer", "means": "09:30 to 19:00"}]},
        {"text": "Where?", "multi": true, "options": [{"label": "Front page", "means": ""}, {"label": "Guide", "means": ""}]},
    ]});
    open_page(&mut h, |v| v["ask"] = two.clone());
    write(&mut h, "Go on");
    h.tap("Send");
    assert!(h.app.asks().is_empty(), "written before the question was read, it is no answer");
    // With no words in the field, each question needs a choice.
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    open_page(&mut h, |v| v["ask"] = two.clone());
    read_it();
    h.app.asks();
    h.tap("Winter");
    h.tap("Summer");
    h.picture("9-questions");
    h.tap("Send the answer");
    assert!(h.app.asks().is_empty() && h.sees("Choose an answer for each question"));
    h.tap("Guide");
    h.tap("Front page");
    h.tap("Send the answer");
    let (path, _, body) = act(&mut h);
    assert_eq!((path, &body["reply"], &body["answers"]), ("/answer", &json!("answers"), &json!(["Summer", "Front page, Guide"])));
}

#[test]
fn the_queue_and_the_plans_have_their_pages() {
    let mut h = Hand::full();
    h.tap("Queue");
    h.picture("5-queue");
    assert!(h.sees("Running for 6:52") && h.sees("Waiting · 3") && h.sees("Private project") && h.sees("5.7 GB free"));
    // What has ended waits for nothing.
    assert!(h.sees("harbour-guide · test") && h.sees("Finished") && h.sees("Private project · build") && h.sees("Ran out of time"));
    stop_clock_at(NOW + 60);
    h.app.tick(&mut h.ui);
    assert!(h.sees("Running for 7:52"));
    stop_clock_at(NOW);
    h.tap("Usage");
    h.picture("6-usage");
    assert!(h.sees("Claude") && h.sees("5 hours") && !h.sees("Claude Models") && h.sees("71% left") && h.sees("Used up") && h.sees("Gemini, week") && h.sees("Starts again in 2h 10m"));
}

#[test]
fn out_of_reach_it_shows_what_was_there_and_how_old_it_is() {
    let h = Hand::full();
    let kept = h.app.saved().unwrap();
    let mut h = Hand::new(Some("demo-pc"));
    h.app.restore(&mut h.ui, &kept);
    h.settle();
    assert!(h.sees("Checkout page for guests"), "at once, before the PC answers");
    h.hear(vec![Said::Lost(Why::Silent)]);
    assert!(!h.sees("Out of reach"), "the phone only changes networks");
    stop_clock_at(NOW + 300);
    h.app.tick(&mut h.ui);
    h.settle();
    assert!(h.sees("Out of reach. This is from 5m ago."));
    assert!(h.sees("Wake it"));
    h.picture("8-out-of-reach");
    h.tap("Try again");
    assert_eq!(h.app.asks(), [Ask::TryAgain(KEY.into())]);
    assert!(h.sees("Looking for demo-pc") && !h.sees("Try again"));
    h.hear(vec![Said::Lost(Why::Elsewhere)]);
    assert!(h.sees("Try again") && h.sees("the same Wi-Fi"));
    h.hear(vec![Said::Lost(Why::OtherCertificate)]);
    assert!(h.sees("connect it with a new code"));
    h.hear(vec![Said::Reached(None)]);
    assert!(!h.sees("Out of reach"));
    stop_clock_at(NOW);
}

#[test]
fn a_code_from_a_link_asks_to_confirm_before_connecting() {
    let link = |ip: &str| format!("hearth://HEARTH1/{}/0F3A0F3A0F3A0F3A0F3A/7480/{ip}", "A".repeat(52));
    let mut h = Hand::new(None);
    h.app.scanned(&mut h.ui, &link("127.0.0.1"));
    h.settle();
    assert!(h.app.asks().is_empty() && h.sees("leads to this phone itself"));
    h.app.scanned(&mut h.ui, &link("8.8.8.8"));
    h.settle();
    assert!(h.app.asks().is_empty() && h.sees("outside your network"));
    h.app.scanned(&mut h.ui, &link("192.168.1.20"));
    h.settle();
    assert!(h.app.asks().is_empty() && h.sees("192.168.1.20") && h.sees("Connect only if"));
    h.tap("Connect");
    assert!(matches!(&h.app.asks()[..], [Ask::Pair(_)]) && h.sees("Connecting…"));
    h.hear(vec![Said::Paired("demo-pc".into()), Said::Sessions(sessions())]);
    assert!(h.sees("Checkout page"), "straight to what the PC does");
}

/// A finger that goes from `from` to `to` and stays there: the list moves by it and has no speed left.
fn drag(h: &mut Hand, from: f32, to: f32) {
    h.t += 1.0;
    h.ui.touch_down(200.0, from, h.t);
    for i in 1..=20 {
        h.t += 1.0 / 60.0;
        h.ui.touch_move(200.0, from + (to - from) * i as f32 / 20.0, h.t);
        h.ui.layout();
    }
    h.t += 0.3;
}

#[test]
fn news_moves_nothing_under_a_finger_or_an_eye_and_goes_on_at_the_end() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.talk_number = 4;
    let say = |n: usize| json!({"who": if n % 2 == 0 { "agent" } else { "you" }, "text": format!("Line number {n}.")});
    let news = |from: usize, to: usize| Said::Page(4, json!({"doing": null, "next": to, "fresh": from == 0, "items": (from..to).map(say).collect::<Vec<_>>()}));
    h.hear(vec![news(0, 290)]);
    assert!(h.sees("Line number 289."), "it opens at its end");
    // The finger has just begun to scroll up, and is still down.
    drag(&mut h, 400.0, 440.0);
    let was = h.find("Line number 285.");
    h.hear(vec![news(290, 291)]);
    assert_eq!(h.find("Line number 285."), was, "a finger's width above the end");
    h.ui.touch_up(200.0, 440.0, h.t);
    h.settle();
    // So many that the oldest go.
    h.hear(vec![news(291, 330)]);
    let now = h.find("Line number 285.");
    assert!((now.1 - was.1).abs() < 1.5, "{was:?} {now:?}");
    // Back at its end, it goes on by itself.
    for _ in 0..12 {
        drag(&mut h, 700.0, 150.0);
        h.ui.touch_up(200.0, 150.0, h.t);
        h.settle();
    }
    assert!(h.sees("Line number 329."));
    h.hear(vec![news(330, 331)]);
    assert!(h.sees("Line number 330."));
}

#[test]
fn it_connects_with_the_pcs_code_and_lets_go_again() {
    let mut h = Hand::new(None);
    h.picture("9-connect");
    h.tap("The PC's code");
    for e in h.ui.insert_text("hello") {
        h.app.event(&mut h.ui, e);
    }
    h.tap("Connect");
    assert!(h.sees("no code of Hearth's") && h.app.asks().is_empty());
    h.app.offered(&mut h.ui, &format!("HEARTH1/{}/0F3A0F3A0F3A0F3A0F3A/7480/192.168.1.20\n", "A".repeat(52)));
    h.settle();
    assert!(h.sees("Another app handed over this code. It leads to 192.168.1.20."));
    h.tap("Connect");
    assert!(matches!(&h.app.asks()[..], [Ask::Pair(o)] if o.addresses.len() == 1));
    h.app.scanned(&mut h.ui, "hearth://again");
    assert!(h.app.asks().is_empty(), "one at a time");
    h.hear(vec![Said::Paired("demo-pc".into()), Said::Sessions(sessions())]);
    assert!(h.sees("demo-pc") && h.sees("Checkout page"));
    h.tap("Connected to demo-pc");
    assert!(!h.sees("Watch only"), "the PC did not say yet");
    h.hear(vec![Said::Reached(Some(false))]);
    assert!(h.sees("Watch only"));
    h.hear(vec![Said::Reached(Some(true))]);
    assert!(h.sees("Watch, answer and send"));
    h.tap("Connect another PC");
    assert!(h.sees("Connect to your PC") && h.app.asks().is_empty());
    assert!(h.app.back(&mut h.ui));
    h.settle();
    h.tap("Connected to demo-pc");
    h.tap("Disconnect demo-pc");
    assert_eq!(h.app.asks(), [Ask::Disconnect(KEY.into())]);
    assert!(h.sees("Connect to your PC") && h.app.saved().is_none());
}

/// A second PC: one of its agents asks something, another works.
fn second_pc() -> Value {
    let mut v = sessions();
    let all = v["sessions"].as_array_mut().unwrap();
    all.remove(0);
    all.truncate(1);
    all[0]["title"] = json!("Backup every night");
    let mut works = all[0].clone();
    works["id"] = json!("s9");
    works["title"] = json!("Label printer");
    (works["needs_you"], works["question"], works["doing"]) = (json!(false), json!(false), json!("Editing print.rs"));
    all.push(works);
    v
}

#[test]
fn several_pcs_are_watched_at_once_and_one_is_shown() {
    let mut h = Hand::full();
    h.hear_from("two", vec![Said::Paired("studio-pc".into()), Said::Sessions(second_pc()), Said::Reached(None)]);
    assert!(h.sees("Connected to studio-pc") && h.sees("Now, 2 waiting for you"));
    h.tap("Connected to studio-pc");
    assert!(h.sees("Your PCs") && h.sees("demo-pc, 1 needs you"));
    h.picture("a-pcs");
    h.tap("demo-pc, 1 needs you");
    assert!(h.sees("Connected to demo-pc") && h.sees("Checkout page") && h.sees("Backup every night"));
    assert!(h.sees("studio-pc · Waiting for your answer") && h.sees("studio-pc · Editing print.rs") && !h.sees("demo-pc · "));
    h.picture("b-now-of-two");
    h.tap("Sessions");
    assert!(h.sees("Checkout page") && !h.sees("Backup every night"), "a list is of one PC");
    // One that asks on the other PC opens there, and answers of the shown PC do not get into it.
    h.tap("Now, 2 waiting");
    h.tap("Backup every night");
    let first = second_pc()["sessions"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(h.app.asks(), [Ask::Talk("two".into(), Some(first))]);
    h.app.talk_number = 1;
    h.hear(vec![Said::Page(1, json!({"items": [{"who": "agent", "text": "from the wrong PC"}]})), Said::Lost(Why::Silent)]);
    h.hear_from("two", vec![Said::Page(1, json!({"items": [{"who": "agent", "text": "Shall I keep seven days?"}]}))]);
    assert!(h.sees("Shall I keep seven days?") && !h.sees("wrong PC"));
    stop_clock_at(NOW + 60);
    h.app.tick(&mut h.ui);
    h.settle();
    assert!(!h.sees("Out of reach"), "it is the other PC that is gone");
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert!(h.sees("Out of reach"));
    stop_clock_at(NOW);
}

#[test]
fn a_tapped_notification_opens_its_conversation_and_nothing_unknown() {
    let mut h = Hand::full();
    h.hear_from("two", vec![Said::Paired("studio-pc".into()), Said::Sessions(second_pc()), Said::Reached(None)]);
    assert!(!h.app.open(&mut h.ui, "nobody", "s3"), "no such PC");
    assert!(!h.app.open(&mut h.ui, KEY, "s99"), "no such session");
    assert!(!h.app.open(&mut h.ui, KEY, "s9"), "a session of the other PC");
    h.settle();
    assert!(h.app.asks().is_empty() && h.sees("Connected to studio-pc"), "nothing moved");
    assert!(h.app.open(&mut h.ui, KEY, "s3"));
    h.settle();
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), Some("s3".into()))]);
    assert!(h.sees("Lamp timetable"));
    // Tapped again, it is there already.
    assert!(h.app.open(&mut h.ui, KEY, "s3") && h.app.asks().is_empty());
    // One on the other PC, while this one is open.
    assert!(h.app.open(&mut h.ui, "two", "s9"));
    h.settle();
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), None), Ask::Talk("two".into(), Some("s9".into()))]);
    assert!(h.sees("Label printer"));
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert!(h.sees("Connected to studio-pc") && h.sees("Needs you"));
}

#[test]
fn a_pc_that_goes_leaves_the_others_as_they_are() {
    let mut h = Hand::full();
    h.hear_from("two", vec![Said::Paired("studio-pc".into()), Said::Sessions(second_pc())]);
    let kept = h.app.saved().unwrap();
    let (mut ui, mut app) = App::new(vec![(KEY.into(), "demo-pc".into()), ("two".into(), "studio-pc".into())]);
    app.restore(&mut ui, &kept);
    (h.ui.size, ui.size) = ((412.0, 892.0), (412.0, 892.0));
    (h.ui, h.app) = (ui, app);
    h.settle();
    assert!(h.sees("Connected to studio-pc") && h.sees("Checkout page") && h.sees("Backup every night"), "both are there at the next start");
    h.tap("Sessions");
    h.hear(vec![Said::PutOut]);
    assert!(h.sees("Backup every night") && h.app.asks().is_empty(), "nothing moves on the screen");
    h.tap("Connected to studio-pc");
    assert!(h.sees("Your PC") && !h.sees("demo-pc"));
    h.hear_from("two", vec![Said::PutOut]);
    assert!(h.sees("studio-pc no longer knows this phone"));
}

/// A PC that turned bad, or a fault in it: the app stays usable and is so after the next start.
#[test]
fn a_pc_that_sends_far_too_much_does_not_stop_the_app() {
    let mut h = Hand::full();
    let start = std::time::Instant::now();
    let mark = |what: &str| eprintln!("MEASURED {what} after {:?}", start.elapsed());
    let one = |i: usize| session(&format!("x{i}"), "Lots", "p", "anthropic", None, true, 5);
    h.hear(vec![
        Said::Sessions(json!({"sessions": (0..50_000).map(one).collect::<Vec<_>>()})),
        Said::Queue(json!({"queued": 9, "jobs": vec![json!({"state": "queued", "who": "w", "project": "p", "kind": "test", "secs": 1}); 20_000]})),
    ]);
    mark("a flood of sessions");
    assert!(h.sees("Needs you · 3000") && h.ui.nodes.len() < 2_000, "{} parts", h.ui.nodes.len());
    h.tap("Sessions");
    h.tap("Lots");
    h.app.asks();
    // Questions that grow under the same number.
    let ask = |n: usize| json!({"id": "q", "kind": "questions", "wants": "", "detail": "", "whole": true, "questions": vec![json!({"text": "Which?", "multi": false, "options": [{"label": "This", "means": ""}]}); n]});
    open_page(&mut h, |v| v["ask"] = ask(1));
    h.tap("This");
    open_page(&mut h, |v| v["ask"] = ask(3));
    let last = h.read().into_iter().filter(|t| t.0 == "This").last().expect("an option");
    h.up((last.1, last.2));
    mark("questions");
    // An endless conversation is kept by its end, and a short word at its end costs little.
    let long = "word and another ".repeat(450);
    for i in 0..12 {
        open_page(&mut h, |v| {
            v["fresh"] = json!(i == 0);
            v["items"] = json!((0..40).map(|k| json!({"who": "agent", "text": format!("{i} {k} {long}")})).collect::<Vec<_>>());
        });
        mark("a long part");
    }
    let mut times: Vec<_> = (0..7)
        .map(|i| {
            let t = std::time::Instant::now();
            open_page(&mut h, |v| v["items"] = json!([{"who": "agent", "text": format!("Short {i}")}]));
            t.elapsed()
        })
        .collect();
    times.sort();
    println!("MEASURED a short word at the end of the longest conversation: {times:?}");
    assert!(h.sees("Short 6") && times[3].as_millis() < 100, "{times:?}");
}

fn projects() -> Value {
    let tree = |slug: &str, session: Value, dirty: u64, ahead: u64, own: bool| json!({"slug": slug, "branch": format!("hearth/{slug}"), "session_id": session, "dirty": dirty, "ahead": ahead, "behind": 0, "merged": false, "own": own});
    json!({"projects": [{"name": "harbour", "default_branch": "main", "main_dirty": 2, "worktrees": [
        tree("fix-hours", json!("s3"), 1, 2, true),
        tree("old-try", Value::Null, 0, 0, false),
    ]}]})
}

#[test]
fn projects_show_their_copies_and_a_copy_opens_its_session() {
    let mut h = Hand::full();
    h.tap("Sessions");
    assert!(h.app.asks().is_empty(), "nothing is read until it is asked for");
    h.tap("Projects");
    assert_eq!(h.app.asks(), [Ask::Projects(KEY.into())]);
    assert!(h.sees("Reading…"));
    h.hear(vec![Said::Projects(Ok(projects()))]);
    h.picture("d-projects");
    for words in ["harbour", "Main checkout", "main", "2 uncommitted", "fix-hours", "hearth/fix-hours", "dirty (1)", "2 ahead", "old-try", "clean", "external"] {
        assert!(h.sees(words), "{words}");
    }
    h.tap("old-try");
    assert!(h.app.asks().is_empty(), "no session to go to");
    h.tap("Refresh");
    assert_eq!(h.app.asks(), [Ask::Projects(KEY.into())]);
    h.hear(vec![Said::Projects(Ok(projects()))]);
    h.tap("fix-hours");
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), Some("s3".into()))]);
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), None)]);
    assert!(h.sees("fix-hours"), "back to the projects");
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert!(h.sees("Search sessions"));
}

#[test]
fn changes_list_the_files_and_a_file_shows_its_lines() {
    let mut h = Hand::full();
    h.tap("Lamp timetable");
    h.app.asks();
    h.hear(vec![Said::Page(0, page())]);
    let ask = |file: Option<&str>| Ask::Diff { pc: KEY.into(), id: "s3".into(), file: file.map(str::to_string) };
    h.tap("Changes");
    assert_eq!(h.app.asks(), [ask(None)]);
    let mut v = json!({"id": "s3", "project": "lighthouse", "branch": "hearth/fix-hours", "base": "main", "total_files": 2, "files": [{"path": "src/main.rs", "added": 12, "removed": 3}, {"path": "guide/visit.md", "added": 1, "removed": 0}]});
    h.hear(vec![Said::Diff { id: "s3".into(), file: None, got: Ok(v.clone()) }]);
    h.picture("e-changes");
    for words in ["hearth/fix-hours vs main", "2 files changed", "src/main.rs", "+12", "-3", "guide/visit.md"] {
        assert!(h.sees(words), "{words}");
    }
    h.tap("src/main.rs");
    assert_eq!(h.app.asks(), [ask(Some("src/main.rs"))]);
    v["file"] = json!("src/main.rs");
    v["patch"] = json!("@@ -1,3 +1,5 @@\n fn main() {\n-    let a = 1;\n+    let a = 2;\n }\n");
    v["truncated"] = json!(true);
    let got = |file: &str, v: &Value| Said::Diff { id: "s3".into(), file: Some(file.into()), got: Ok(v.clone()) };
    h.hear(vec![got("guide/visit.md", &json!({"patch": "@@ of another file"}))]);
    assert!(!h.sees("another file") && h.sees("Reading…"));
    h.hear(vec![got("src/main.rs", &v)]);
    h.picture("f-diff");
    for words in ["@@ -1,3 +1,5 @@", "-    let a = 1;", "+    let a = 2;", "Only the start of this change"] {
        assert!(h.sees(words), "{words}");
    }
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert!(h.sees("2 files changed"));
    assert!(h.app.back(&mut h.ui));
    h.settle();
    assert!(h.sees("Nice. Run everything") && h.app.asks().is_empty(), "the conversation stayed open");
    assert!(h.app.back(&mut h.ui));
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), None)]);
}

#[test]
fn an_older_pc_says_calmly_to_update_hearth() {
    let mut h = Hand::full();
    h.tap("Sessions");
    h.tap("Projects");
    h.hear(vec![Said::Projects(Err("Update Hearth on this PC to see projects.".into()))]);
    assert!(h.sees("Update Hearth on this PC to see projects.") && !h.sees("Reading…"));
    assert!(h.app.back(&mut h.ui));
    h.settle();
    h.tap("Lamp timetable");
    h.tap("Changes");
    h.hear(vec![Said::Diff { id: "s3".into(), file: None, got: Err("Update Hearth on this PC to see changes.".into()) }]);
    assert!(h.sees("Update Hearth on this PC to see changes.") && !h.sees("Reading…"));
    assert!(h.app.back(&mut h.ui));
    h.settle();
    h.hear(vec![Said::Page(0, page())]);
    assert!(h.sees("Nice. Run everything"), "the phone is still connected");
}

/// A project on the screen, opened from the list of projects, with what was asked for on the way taken.
fn open_project(may_act: bool) -> Hand {
    let mut h = Hand::full();
    h.hear(vec![Said::Reached(Some(may_act))]);
    h.tap("Sessions");
    h.tap("Projects");
    h.hear(vec![Said::Projects(Ok(projects()))]);
    h.app.asks();
    h.tap("harbour");
    h
}

fn diff_ask(file: Option<&str>) -> Ask {
    Ask::ProjectDiff { pc: KEY.into(), project: "harbour".into(), file: file.map(str::to_string) }
}

fn files_ask(path: &str) -> Ask {
    Ask::ProjectFiles { pc: KEY.into(), project: "harbour".into(), path: path.into() }
}

fn file_ask(path: &str) -> Ask {
    Ask::ProjectFile { pc: KEY.into(), project: "harbour".into(), path: path.into() }
}

fn changed(file: Option<&str>, v: Value) -> Said {
    Said::ProjectDiff { project: "harbour".into(), file: file.map(str::to_string), got: Ok(v) }
}

fn folder(path: &str, entries: Value) -> Said {
    Said::ProjectFiles { project: "harbour".into(), path: path.into(), got: Ok(json!({"project": "harbour", "path": path, "entries": entries})) }
}

fn file(path: &str, v: Value) -> Said {
    Said::ProjectFile { project: "harbour".into(), path: path.into(), got: Ok(v) }
}

fn root_entries() -> Value {
    json!([
        {"name": "src", "path": "src", "is_dir": true, "size": null, "status": "M", "sensitive": false},
        {"name": ".env", "path": ".env", "is_dir": false, "size": 42, "status": null, "sensitive": true},
        {"name": "logo.png", "path": "logo.png", "is_dir": false, "size": 4_300, "status": "?", "sensitive": false},
    ])
}

fn back(h: &mut Hand) {
    assert!(h.app.back(&mut h.ui));
    h.settle();
}

#[test]
fn a_project_opens_on_its_changes_and_a_file_shows_its_lines_or_all_of_it() {
    let mut h = open_project(false);
    assert_eq!(h.app.asks(), [diff_ask(None)]);
    assert!(h.sees("Changes") && h.sees("Files") && h.sees("Worktrees") && h.sees("Reading…"));
    let mut v = json!({"id": "", "project": "harbour", "branch": "main", "base": "main", "total_files": 1, "files": [{"path": "src/lib.rs", "added": 12, "removed": 3}]});
    h.hear(vec![changed(None, v.clone())]);
    h.picture("g-project-changes");
    assert!(h.sees("1 file changed") && h.sees("+12") && !h.sees("vs main"));
    h.tap("src/lib.rs");
    assert_eq!(h.app.asks(), [diff_ask(Some("src/lib.rs"))]);
    v["file"] = json!("src/lib.rs");
    v["patch"] = json!("@@ -1 +1 @@\n-old line\n+new line\n");
    h.hear(vec![changed(Some("src/lib.rs"), v)]);
    assert!(h.sees("+new line") && h.sees("Diff"));
    h.tap("File");
    assert_eq!(h.app.asks(), [file_ask("src/lib.rs")]);
    h.hear(vec![file("src/lib.rs", json!({"text": "pub fn lamp() {}\n", "binary": false, "sensitive": false, "truncated": true, "size": 4200}))]);
    h.picture("h-project-file");
    assert!(h.sees("pub fn lamp() {}") && h.sees("Only the start of this file") && !h.sees("+new line"));
    h.tap("Diff");
    assert!(h.sees("+new line") && h.app.asks().is_empty(), "read already");
    h.tap("Refresh");
    assert_eq!(h.app.asks(), [diff_ask(Some("src/lib.rs"))]);
    back(&mut h);
    assert!(h.sees("1 file changed"));
    back(&mut h);
    assert!(h.sees("Main checkout"), "back to the projects");
    h.tap("Main checkout");
    assert_eq!(h.app.asks(), [diff_ask(None)], "the card opens it too");
}

#[test]
fn folders_are_gone_into_and_back_out_of_and_hidden_and_binary_files_say_so() {
    let mut h = open_project(false);
    h.app.asks();
    h.tap("Files");
    assert_eq!(h.app.asks(), [files_ask("")]);
    h.hear(vec![folder("", root_entries())]);
    h.picture("i-project-files");
    for words in ["harbour", "src/", "M", ".env", "hidden", "logo.png", "4.2 KB", "?"] {
        assert!(h.sees(words), "{words}");
    }
    assert!(!h.sees("42 B"), "nothing is told about a hidden file");
    h.tap("src/");
    assert_eq!(h.app.asks(), [files_ask("src")]);
    h.hear(vec![folder("", root_entries())]);
    assert!(h.sees("Reading…") && !h.sees("logo.png"), "a late answer for the folder before");
    h.hear(vec![folder("src", json!([{"name": "deep", "path": "src/deep", "is_dir": true}]))]);
    assert!(h.sees("harbour / src"));
    h.tap("deep/");
    assert_eq!(h.app.asks(), [files_ask("src/deep")]);
    h.hear(vec![folder("src/deep", json!([]))]);
    assert!(h.sees("harbour / src / deep") && h.sees("Nothing to show in this folder."));
    back(&mut h);
    assert_eq!(h.app.asks(), [files_ask("src")]);
    h.tap("Back");
    assert_eq!(h.app.asks(), [files_ask("")]);
    h.hear(vec![folder("", root_entries())]);
    h.tap(".env");
    assert_eq!(h.app.asks(), [file_ask(".env")]);
    h.hear(vec![file(".env", json!({"text": null, "sensitive": true, "note": "File hidden for a key or environment file."}))]);
    assert!(h.sees("File hidden for a key or environment file."));
    assert!(!h.read().iter().any(|t| t.0 == "Diff"), "a file that was not opened from Changes");
    back(&mut h);
    assert!(h.sees("logo.png") && h.app.asks().is_empty());
    h.tap("logo.png");
    h.hear(vec![file("logo.png", json!({"text": null, "binary": true}))]);
    assert!(h.sees("This is not a text file"));
    back(&mut h);
    back(&mut h);
    assert!(h.sees("Main checkout"), "from the main folder back to the projects");
}

/// The copies of a project: one that may be cleaned, and two that may not.
fn copies() -> Value {
    let tree = |slug: &str, session: Value, dirty: u64, merged: bool, own: bool| json!({"slug": slug, "branch": format!("hearth/{slug}"), "session_id": session, "dirty": dirty, "ahead": 0, "behind": 0, "merged": merged, "own": own});
    json!({"projects": [{"name": "harbour", "default_branch": "main", "main_dirty": 0, "worktrees": [
        tree("done-hours", json!("s3"), 0, true, true),
        tree("half-done", Value::Null, 2, true, true),
        tree("someones", Value::Null, 0, true, false),
    ]}]})
}

fn cleans(h: &Hand) -> usize {
    h.read().iter().filter(|t| t.0 == "Clean").count()
}

#[test]
fn a_merged_clean_copy_is_cleaned_once_and_the_projects_are_read_again() {
    let mut watching = open_project(false);
    watching.tap("Worktrees");
    watching.hear(vec![Said::Projects(Ok(copies()))]);
    assert!(watching.sees("done-hours") && cleans(&watching) == 0, "a phone that only watches cleans nothing");

    let mut h = open_project(true);
    h.app.asks();
    h.tap("Worktrees");
    assert!(h.app.asks().is_empty(), "they are here already");
    h.hear(vec![Said::Projects(Ok(copies()))]);
    h.picture("j-project-worktrees");
    assert_eq!(cleans(&h), 1, "only the merged, clean one that Hearth made");
    h.tap("Clean");
    let mark = match &h.app.asks()[..] {
        [Ask::CleanWorktree { pc, project, branch, mark }] if pc == KEY && project == "harbour" && branch == "hearth/done-hours" => mark.clone(),
        other => panic!("{other:?}"),
    };
    assert!(h.sees("Cleaning…") && cleans(&h) == 0);
    h.hear(vec![Said::CleanedWorktree(mark, Err("A session is still running in this worktree.".into()))]);
    assert!(h.sees("A session is still running") && cleans(&h) == 1 && h.app.asks().is_empty());
    h.tap("Clean");
    let mark = match &h.app.asks()[..] {
        [Ask::CleanWorktree { mark, .. }] => mark.clone(),
        other => panic!("{other:?}"),
    };
    h.hear(vec![Said::CleanedWorktree(mark, Ok(Some("Cleaned worktree and deleted merged branch hearth/done-hours.".into())))]);
    assert_eq!(h.app.asks(), [Ask::Projects(KEY.into())]);
    let mut left = copies();
    left["projects"][0]["worktrees"].as_array_mut().unwrap().remove(0);
    h.hear(vec![Said::Projects(Ok(left))]);
    assert!(h.sees("Cleaned worktree and deleted") && h.sees("half-done") && cleans(&h) == 0);
}

#[test]
fn a_copy_of_a_project_opens_its_session_and_back_returns_to_the_project() {
    let mut h = open_project(true);
    h.tap("Worktrees");
    h.hear(vec![Said::Projects(Ok(copies()))]);
    h.app.asks();
    h.tap("done-hours");
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), Some("s3".into()))]);
    back(&mut h);
    assert_eq!(h.app.asks(), [Ask::Talk(KEY.into(), None)]);
    assert!(h.sees("half-done") && h.sees("Worktrees"));
}

#[test]
fn an_older_pc_says_calmly_to_update_hearth_on_a_project_too() {
    let mut h = open_project(false);
    h.hear(vec![Said::ProjectDiff { project: "harbour".into(), file: None, got: Err("Update Hearth on this PC to see changes.".into()) }]);
    assert!(h.sees("Update Hearth on this PC to see changes.") && !h.sees("Reading…"));
    h.tap("Files");
    h.hear(vec![Said::ProjectFiles { project: "harbour".into(), path: String::new(), got: Err("Update Hearth on this PC to see files.".into()) }]);
    assert!(h.sees("Update Hearth on this PC to see files."));
}

fn tap_last(h: &mut Hand, words: &str) {
    let all = h.read();
    let hit = all.iter().filter(|t| t.0 == words).last().unwrap_or_else(|| panic!("no {words:?} in {all:#?}"));
    let (x, y) = (hit.1, hit.2);
    h.t += 1.0;
    h.ui.touch_down(x, y, h.t);
    h.up((x, y));
}

fn model_catalog_json() -> Value {
    json!({"providers": [
        {
            "provider": "anthropic",
            "label": "Claude",
            "startable": true,
            "installed": true,
            "logged_in": true,
            "efforts": ["low", "high"],
            "stale": false,
            "models": [
                {"id": "claude-next", "label": "Claude Next", "efforts": ["low", "high"], "older": false},
                {"id": "claude-old", "label": "Claude Old", "efforts": [], "older": true}
            ]
        },
        {
            "provider": "groq",
            "label": "Groq",
            "startable": false,
            "installed": false,
            "logged_in": false,
            "efforts": [],
            "stale": false,
            "models": [
                {"id": "hidden-model", "label": "Hidden Model", "efforts": [], "older": false}
            ]
        }
    ]})
}

#[test]
fn new_session_screen_hidden_for_watch_only_and_sends_mark_idempotently() {
    // Hidden on Sessions and Project for watch-only phones, and toggles dynamically when may_act changes.
    let mut watch = Hand::full();
    watch.hear(vec![Said::Reached(Some(false))]);
    watch.tap("Sessions");
    assert!(!watch.sees("+ New"), "watch-only hides + New on Sessions");
    watch.hear(vec![Said::Reached(Some(true))]);
    assert!(watch.sees("+ New"), "+ New appears dynamically when may_act turns true");
    watch.hear(vec![Said::Reached(Some(false))]);
    assert!(!watch.sees("+ New"), "+ New hides dynamically when may_act turns false");
    let mut watch_proj = open_project(false);
    assert!(!watch_proj.sees("+ New"), "watch-only hides + New on Project");
    watch_proj.hear(vec![Said::Reached(Some(true))]);
    assert!(watch_proj.sees("+ New"), "+ New appears dynamically on Project");

    // Shown and functional when may_act == true.
    let mut h = Hand::full();
    h.hear(vec![Said::Reached(Some(true))]);
    h.tap("Sessions");
    assert!(h.sees("+ New"));
    h.app.asks();
    h.tap("+ New");
    let asks = h.app.asks();
    assert!(asks.contains(&Ask::Projects(KEY.into())), "{asks:?}");
    assert!(asks.contains(&Ask::Models(KEY.into())), "{asks:?}");
    h.hear(vec![Said::Projects(Ok(projects())), Said::Models(Ok(model_catalog_json()))]);
    assert!(h.sees("harbour") && h.sees("Claude Next"));
    assert!(!h.sees("Hidden Model"), "non-startable provider is hidden");
    assert!(!h.sees("Claude Old"), "older models start collapsed");
    h.tap("Show older models (1)");
    assert!(h.sees("Claude Old"));
    h.tap("Hide older models");
    assert!(!h.sees("Claude Old"));
    // Selecting an older model keeps it visible even after collapsing older models.
    h.tap("Show older models (1)");
    h.tap("Claude Old");
    h.tap("Hide older models");
    assert!(h.sees("Claude Old"), "selected older model stays visible");
    h.tap("Claude Next");
    h.tap("high");
    assert!(h.sees("On"));
    h.tap("New worktree");
    assert!(h.sees("Off"));
    h.tap("New worktree");
    assert!(h.sees("On"));
    h.tap("Prompt");
    for e in h.ui.insert_text("Build the timetable") {
        h.app.event(&mut h.ui, e);
    }
    h.settle();
    h.picture("k-new-session");
    h.tap("Start session");
    h.tap("Start session");
    let (mark, body) = match &h.app.asks()[..] {
        [Ask::NewSession { pc, mark, body }] if pc == KEY => (mark.clone(), body.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(body, json!({"id": "harbour", "provider": "anthropic", "model": "claude-next", "effort": "high", "worktree": true, "prompt": "Build the timetable"}));
    assert!(h.sees("Starting…"));

    // Transient error keeps prompt and reuses the same mark on retry.
    h.hear(vec![Said::StartedSession(mark.clone(), Err(PostError { why: "The PC does not answer.".into(), keep_mark: true }))]);
    assert!(h.sees("The PC does not answer.") && h.sees("Build the timetable"));
    h.tap("Start session");
    let retry_mark = match &h.app.asks()[..] {
        [Ask::NewSession { mark, .. }] => mark.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(retry_mark, mark, "retry reuses the exact same mark");

    // PC refusal clears the mark so retrying gets a fresh mark.
    h.hear(vec![Said::StartedSession(mark.clone(), Err(PostError { why: "Invalid model.".into(), keep_mark: false }))]);
    assert!(h.sees("Invalid model."));
    h.tap("Start session");
    let fresh_mark = match &h.app.asks()[..] {
        [Ask::NewSession { mark, .. }] => mark.clone(),
        other => panic!("{other:?}"),
    };
    assert_ne!(fresh_mark, mark, "refusal clears mark for fresh retry");

    // Success refreshes projects and opens the created session.
    h.hear(vec![Said::StartedSession(fresh_mark, Ok(json!({"done": true, "session_id": "s-new", "branch": "hearth/new", "note": "Started on hearth/new."})))]);
    let after = h.app.asks();
    assert!(after.contains(&Ask::Projects(KEY.into())), "{after:?}");
    assert!(after.contains(&Ask::Talk(KEY.into(), Some("s-new".into()))), "{after:?}");
}

#[test]
fn new_session_null_id_returns_with_note_and_refreshes_sessions() {
    let mut h = Hand::full();
    h.hear(vec![Said::Reached(Some(true))]);
    h.tap("Sessions");
    h.tap("+ New");
    h.hear(vec![Said::Projects(Ok(projects())), Said::Models(Ok(model_catalog_json()))]);
    h.tap("Prompt");
    for e in h.ui.insert_text("Still naming") {
        h.app.event(&mut h.ui, e);
    }
    h.settle();
    h.app.asks();
    h.tap("Start session");
    let mark = match &h.app.asks()[..] {
        [Ask::NewSession { mark, .. }] => mark.clone(),
        other => panic!("{other:?}"),
    };
    h.hear(vec![Said::StartedSession(mark, Ok(json!({"done": true, "session_id": null, "branch": "hearth/naming", "note": "Started; still naming session."})))]);
    let after = h.app.asks();
    assert!(after.contains(&Ask::Sessions(KEY.into())), "{after:?}");
    assert!(after.contains(&Ask::Projects(KEY.into())), "{after:?}");
    assert!(!after.iter().any(|a| matches!(a, Ask::Talk(..))), "{after:?}");
    assert!(h.sees("Search sessions") && h.sees("Started; still naming session."));
}

fn landing_copies() -> Value {
    json!({"projects": [{"name": "harbour", "default_branch": "main", "main_dirty": 0, "worktrees": [
        {"slug": "ready-fix", "branch": "hearth/ready-fix", "session_id": null, "dirty": 0, "ahead": 2, "behind": 0, "merged": false, "own": true},
        {"slug": "done-hours", "branch": "hearth/done-hours", "session_id": "s3", "dirty": 0, "ahead": 0, "behind": 0, "merged": true, "own": true},
        {"slug": "busy-fix", "branch": "hearth/busy-fix", "session_id": "s2", "dirty": 0, "ahead": 1, "behind": 0, "merged": false, "own": true},
    ]}]})
}

#[test]
fn land_plan_enforces_unread_delay_and_refreshes_on_confirm() {
    let mut h = open_project(true);
    h.tap("Worktrees");
    h.hear(vec![Said::Projects(Ok(landing_copies()))]);
    assert_eq!(h.read().iter().filter(|t| t.0 == "Bring in").count(), 1, "only idle, clean, ahead, unmerged worktree");
    assert_eq!(cleans(&h), 1, "Clean and Bring in are mutually exclusive");
    h.app.asks();
    h.tap("Bring in");
    assert_eq!(h.app.asks(), [Ask::PlanLand { pc: KEY.into(), project: "harbour".into(), branch: "hearth/ready-fix".into() }]);
    let plan = json!({
        "project": "harbour",
        "branch": "hearth/ready-fix",
        "into": "main",
        "head": "head1",
        "base_head": "base1",
        "commits": 2,
        "newer": 1,
        "uncommitted": 0,
        "files": [{"path": "src/lib.rs", "added": 5, "removed": 1}],
        "total_files": 1,
        "clashes": [],
        "blocked": null,
        "ready": true
    });
    h.hear(vec![Said::LandingPlan { project: "harbour".into(), branch: "hearth/ready-fix".into(), got: Ok(plan) }]);
    h.picture("l-land-plan");
    assert!(h.sees("Bring in") && h.sees("hearth/ready-fix -> main") && h.sees("2 commits") && h.sees("1 commit") && h.sees("src/lib.rs"));
    // Tapping a file on the landing plan does not open a dead diff page.
    h.tap("src/lib.rs");
    assert!(h.app.asks().is_empty() && h.sees("Bring into main"));
    // Tapped immediately before UNREAD (700 ms) passes: ignored!
    tap_last(&mut h, "Bring into main");
    assert!(h.app.asks().is_empty(), "must wait for UNREAD before confirming");
    read_it();
    tap_last(&mut h, "Bring into main");
    let mark = match &h.app.asks()[..] {
        [Ask::LandWorktree { pc, project, branch, expected_head, expected_base_head, mark }]
            if pc == KEY && project == "harbour" && branch == "hearth/ready-fix" && expected_head == "head1" && expected_base_head == "base1" =>
        {
            mark.clone()
        }
        other => panic!("{other:?}"),
    };
    assert!(h.sees("Bringing in…"));
    h.hear(vec![Said::LandedWorktree(mark, Ok(json!({"done": true, "into": "main", "branch": "hearth/ready-fix", "note": "Brought hearth/ready-fix into main."})))]);
    assert_eq!(h.app.asks(), [Ask::Projects(KEY.into())]);
    assert!(h.sees("Brought hearth/ready-fix into main.") && h.sees("Worktrees"));
}

#[test]
fn land_plan_wraps_long_branch_on_360dp() {
    let long_branch = "hearth/fix-long-branch-name-that-wraps-on-narrow-phones";
    assert!(long_branch.len() >= 40);
    let mut h = Hand::full();
    h.ui.size = (360.0, 800.0);
    h.app.keep_clear(&mut h.ui, Insets { left: 0.0, top: 36.0, right: 0.0, bottom: 24.0, keyboard: 0.0 });
    h.hear(vec![Said::Reached(Some(true))]);
    h.tap("Sessions");
    h.tap("Projects");
    h.hear(vec![Said::Projects(Ok(json!({"projects": [{"name": "harbour", "default_branch": "main", "main_dirty": 0, "worktrees": [
        {"slug": "long-fix", "branch": long_branch, "session_id": null, "dirty": 0, "ahead": 1, "behind": 0, "merged": false, "own": true}
    ]}]})))]);
    h.tap("harbour");
    h.tap("Worktrees");
    h.app.asks();
    h.tap("Bring in");
    h.hear(vec![Said::LandingPlan {
        project: "harbour".into(),
        branch: long_branch.into(),
        got: Ok(json!({
            "project": "harbour",
            "branch": long_branch,
            "into": "main",
            "head": "head1",
            "base_head": "base1",
            "commits": 1,
            "newer": 0,
            "uncommitted": 0,
            "files": [{"path": "src/lib.rs", "added": 3, "removed": 1}],
            "total_files": 1,
            "clashes": [],
            "blocked": null,
            "ready": true
        })),
    }]);
    let want = format!("{long_branch} -> main");
    let node = h.ui.nodes.iter().find(|n| n.text() == want).expect("wrapping branch summary");
    assert!(node.vis.w <= 360.0 && node.vis.h > 45.0, "expected wrapped paragraph at 360dp: {:?}", node.vis);
    h.picture_sized("n-land-plan-360", 360.0, 800.0);
}

#[test]
fn land_plan_shows_clashes_without_confirm_button() {
    let mut h = open_project(true);
    h.tap("Worktrees");
    h.hear(vec![Said::Projects(Ok(landing_copies()))]);
    h.tap("Bring in");
    h.app.asks();
    let plan = json!({
        "project": "harbour",
        "branch": "hearth/ready-fix",
        "into": "main",
        "head": "head1",
        "base_head": "base1",
        "commits": 2,
        "newer": 3,
        "uncommitted": 0,
        "files": [{"path": "src/lib.rs", "added": 5, "removed": 1}],
        "total_files": 1,
        "clashes": ["src/lib.rs", "src/main.rs"],
        "blocked": "Main branch moved.",
        "ready": false
    });
    h.hear(vec![Said::LandingPlan { project: "harbour".into(), branch: "hearth/ready-fix".into(), got: Ok(plan) }]);
    h.picture("m-land-clashes");
    for words in ["Clashes", "src/lib.rs", "src/main.rs", "Blocked", "Main branch moved."] {
        assert!(h.sees(words), "{words}");
    }
    assert_eq!(h.read().iter().filter(|t| t.0 == "Bring into main").count(), 0, "never a confirm button");
    assert!(h.sees("Bring in"), "stable header");
}
