//! The screens as the person gets them: words, controls, keyboard order, what a screen reader hears, and a picture of
//! each in `target/setup-shots` to hold beside the drawing.

use crate::agents::Agent;
use crate::app::key_act;
use crate::draw::{self, View};
use crate::flow::tests::facts;
use crate::install::{Installed, Step, Wanted};
use crate::look;
use crate::page::{first, page, Act, Page, State};
use crate::running::{How, Window};
use hyperpane::widgets::{Clipboard, Key, Kind, Mods, Style, Ui, UiEvent};
use hyperpane::SystemColors;
use std::path::PathBuf;

fn folder() -> PathBuf {
    r"C:\Users\ana\AppData\Local\Programs\Hearth".into()
}

fn old(version: &str) -> Installed {
    Installed { folder: folder(), version: version.into() }
}

fn wanted(update: bool) -> Wanted {
    Wanted { folder: folder(), startup: true, path: true, tools: false, update, how: How::WhenIdle }
}

fn update(version: &str, window: Window, waiting: bool) -> State {
    State::Update { wanted: wanted(true), from: Some(old(version)), window, waiting }
}

fn one_agent() -> Window {
    Window::Working { agents: 1, on: vec!["orchard: Fix the search order".into()] }
}

/// Every screen, by the name of its picture. The first four are the drawing's.
fn screens() -> Vec<(&'static str, State)> {
    let ask = first(crate::install::Plan::Install, folder());
    let long = r"D:\Work\Programs and tools that I use every day\Artificial intelligence\Desktop\Hearth";
    let working = |step, done, cancelling| State::Working { wanted: wanted(false), step, done, cancelling };
    let ask_uninstall = |tools, window| State::AskUninstall { from: old("0.2.0"), delete_data: false, tools, window };
    vec![
        ("1-ask", ask.clone()),
        ("2-installing", working(Step::StartMenu, 0.62, false)),
        ("3-done", State::Done { agents: vec![(Agent::ClaudeCode, 214), (Agent::Antigravity, 115)], notes: Vec::new() }),
        ("4-update-busy", update("0.1.0", one_agent(), false)),
        ("ask-problem", State::Ask { wanted: Wanted { folder: long.into(), ..wanted(false) }, problem: Some("Choose a folder without ; or % in its name.".into()) }),
        ("ask-running-already", State::Update { wanted: wanted(false), from: None, window: Window::Idle, waiting: false }),
        ("installing-cancelled", working(Step::Copy, 0.4, true)),
        ("done-with-notes", State::Done { agents: vec![(Agent::ClaudeCode, 1)], notes: vec!["Hearth's tools were not added to Claude Code (claude did not answer).".into()] }),
        ("done-no-agents", State::Done { agents: Vec::new(), notes: Vec::new() }),
        ("update", update("0.1.0", Window::Closed, false)),
        ("update-idle-window", update("0.1.0", Window::Idle, false)),
        ("update-waiting", update("0.1.0", one_agent(), true)),
        ("update-two-agents", update("0.1.0", Window::Working { agents: 2, on: vec!["orchard: Fix the search order".into()] }, false)),
        ("update-unknown", update("0.1.0", Window::Unknown, false)),
        ("repair", update("0.2.0", Window::Closed, false)),
        ("newer-installed", State::TooOld { from: old("0.3.0") }),
        ("uninstall", ask_uninstall(vec![Agent::ClaudeCode, Agent::Antigravity], Window::Closed)),
        ("uninstall-busy", ask_uninstall(Vec::new(), one_agent())),
        ("uninstalling", State::Uninstalling),
        ("uninstalled", State::Uninstalled { notes: Vec::new() }),
        ("failed", State::Failed { why: r"Could not replace C:\Users\ana\AppData\Local\Programs\Hearth\hearth.exe: Access is denied. (os error 5)".into(), back: Box::new(ask) }),
        ("not-finished", State::Broken(crate::payload::PayloadError::Missing.to_string())),
    ]
}

fn state(name: &str) -> State {
    screens().into_iter().find(|(n, _)| *n == name).unwrap().1
}

/// A screen laid out in a window of the size the program gives it.
fn laid_out(page: &Page, contrast: Option<&SystemColors>) -> (Ui, View, f32) {
    let mut ui = Ui::new(look::theme(&look::palette(contrast)));
    ui.set_high_contrast(contrast.is_some());
    let view = draw::build(&mut ui, page, contrast);
    let height = view.height(&mut ui, page);
    ui.size = (draw::width(), height);
    ui.layout();
    (ui, view, height)
}

fn save(name: &str, ui: &mut Ui, height: f32, scale: f32) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/setup-shots").join(format!("{name}.png"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let (w, h) = ((draw::width() * scale) as u32, (height * scale) as u32);
    let (_, pixels) = hyperpane::skia::render_offscreen(ui, w, h, scale);
    let file = std::fs::File::create(path).unwrap();
    let mut png = png::Encoder::new(file, w, h);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().unwrap().write_image_data(pixels.data()).unwrap();
}

struct NoClipboard;
impl Clipboard for NoClipboard {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _: &str) {}
}

/// Every text on the window, checked to be whole and inside it.
fn words(ui: &Ui, height: f32, what: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open = vec![ui.root];
    while let Some(id) = open.pop() {
        let n = &ui.nodes[id];
        if !n.visible {
            continue;
        }
        open.extend(n.children.iter().rev());
        let text = n.text().to_string();
        if text.is_empty() {
            continue;
        }
        assert!(n.rect.right() <= draw::width() && n.rect.bottom() <= height, "{what}: {text:?} is outside the window");
        if let Kind::Text(l) = &n.kind {
            // Only the folder's path may be shortened.
            assert!(l.run.width <= n.rect.w + 0.5 || text.contains('\\'), "{what}: {text:?} is cut");
        }
        out.push(text);
    }
    out
}

#[test]
fn every_screen_is_drawn_whole_at_every_text_size_and_contrast() {
    let contrast = SystemColors::high_contrast_black();
    for (name, state) in screens() {
        let page = page(&state, &facts());
        for (text, colors, folder) in [(1.0, None, ""), (1.5, None, "text-150/"), (2.25, None, "text-225/"), (1.0, Some(&contrast), "contrast/")] {
            hyperpane::text::set_text_scale(text);
            let (mut ui, _, height) = laid_out(&page, colors);
            let what = format!("{folder}{name}");
            let words = words(&ui, height, &what);
            assert!(words.iter().any(|w| *w == page.title), "{what}");
            save(&what, &mut ui, height, 1.5);
            hyperpane::text::set_text_scale(1.0);
        }
    }
}

#[test]
fn the_keyboards_place_shows() {
    let page = page(&state("1-ask"), &facts());
    for at in 0..5 {
        let (mut ui, view, height) = laid_out(&page, None);
        ui.focus(Some(view.acts[at].0), true);
        save(&format!("keyboard/{at}"), &mut ui, height, 1.5);
    }
}

#[test]
fn the_drawn_screens_say_what_the_drawing_says() {
    let said = |name: &str| {
        let page = page(&state(name), &facts());
        let (ui, _, height) = laid_out(&page, None);
        assert_eq!(height, page.height, "{name}: as high as drawn");
        words(&ui, height, name)
    };
    assert_eq!(
        said("1-ask"),
        [
            "Hearth Setup",
            "Install Hearth",
            "One place for the AI agents working on this PC.",
            "Start Hearth's tray icon with Windows",
            "So you hear when an agent needs you",
            "Use ",
            "hearth",
            " in the terminal",
            "Adds Hearth's folder to your PATH",
            "Let Claude Code and Antigravity use Hearth's tools",
            "Adds Hearth to their settings. You can do it later",
            "For you only, no administrator needed · 32 MB",
            r"AppData\Local\Programs\Hearth",
            "Change…",
            "Install",
        ]
    );
    assert_eq!(
        said("2-installing"),
        [
            "Hearth Setup",
            "Installing Hearth",
            "This takes a few seconds.",
            "Checked the files",
            "Copied Hearth",
            "Adding it to the Start menu",
            "Starting the tray icon",
            "Cancel",
        ]
    );
    assert_eq!(
        said("3-done"),
        [
            "Hearth Setup",
            "Hearth is ready",
            "It found Claude Code and Antigravity on this PC.",
            "Claude Code",
            "214 sessions",
            "Antigravity",
            "115 sessions",
            "Find it later in the Start menu.",
            "Close",
            "Open Hearth",
        ]
    );
    assert_eq!(
        said("4-update-busy"),
        [
            "Hearth Setup",
            "Update Hearth to 0.2.0",
            "You have 0.1.0. Your settings and history stay.",
            "One agent is still working in Hearth",
            "orchard: Fix the search order",
            "Hearth can wait for its answer and then update by itself.",
            "Stop it and update",
            "Update when done",
        ]
    );
}

#[test]
fn tab_goes_through_the_controls_in_reading_order() {
    for (name, state) in screens() {
        let page = page(&state, &facts());
        let (mut ui, view, _) = laid_out(&page, None);
        let mut seen = Vec::new();
        for _ in 0..view.acts.len() {
            ui.key(Key::Tab, Mods::NONE, &mut NoClipboard);
            seen.extend(ui.focused.and_then(|id| view.act_of(id)));
        }
        let all: Vec<Act> = view.acts.iter().map(|(_, a)| *a).collect();
        assert_eq!(seen, all, "{name}");
        // Space presses what has the keyboard.
        if let Some(&(id, _)) = view.acts.last() {
            let pressed = ui.key(Key::Space, Mods::NONE, &mut NoClipboard);
            assert_eq!(pressed, [UiEvent::Clicked(id)], "{name}");
        }
    }
    let ask = page(&state("1-ask"), &facts());
    let (_, view, _) = laid_out(&ask, None);
    let order: Vec<Act> = view.acts.iter().map(|(_, a)| *a).collect();
    assert_eq!(order, [Act::Startup, Act::Path, Act::Tools, Act::ChangeFolder, Act::Install]);
}

#[test]
fn enter_does_the_main_thing_and_escape_leaves() {
    let ask = page(&state("1-ask"), &facts());
    assert_eq!(key_act(&ask, None, Key::Enter), Some(Act::Install));
    assert_eq!(key_act(&ask, Some(Act::Tools), Key::Enter), Some(Act::Install), "Space ticks, Enter goes on");
    assert_eq!(key_act(&ask, Some(Act::ChangeFolder), Key::Enter), None, "the button's own");
    assert_eq!(key_act(&ask, None, Key::Escape), Some(Act::Close));
    let installing = page(&state("2-installing"), &facts());
    assert_eq!(key_act(&installing, None, Key::Enter), None);
    assert_eq!(key_act(&installing, None, Key::Escape), Some(Act::Cancel));
    let waiting = page(&state("update-waiting"), &facts());
    assert_eq!((key_act(&waiting, None, Key::Enter), key_act(&waiting, None, Key::Escape)), (None, Some(Act::Cancel)));
}

#[test]
fn a_screen_reader_hears_the_words_and_the_ticks() {
    let (ui, view, _) = laid_out(&page(&state("1-ask"), &facts()), None);
    let heard = hyperpane::access::dump(&ui, "Hearth Setup");
    for part in [
        "Use hearth in the terminal, ticked. Adds Hearth's folder to your PATH",
        "Let Claude Code and Antigravity use Hearth's tools, not ticked.",
        "Change the folder",
        "Install",
    ] {
        assert!(heard.contains(part), "{part}\n{heard}");
    }
    for (id, _) in &view.acts {
        assert!(ui.name(*id).is_some() || !ui.nodes[*id].text().is_empty());
    }
    let (ui, ..) = laid_out(&page(&state("2-installing"), &facts()), None);
    assert!(hyperpane::access::dump(&ui, "Hearth Setup").contains("62 percent done"));
}

/// The line round the logo's tile is one pixel: it shows on every side at each of Windows' sizes.
#[test]
fn the_logo_is_whole_on_every_side() {
    for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0] {
        for off in [0.0f32, 0.3, 0.5, 0.7] {
            let mut ui = Ui::new(look::theme(&look::palette(None)));
            let holder = ui.column(ui.root, Style::new().pad(10.0 + off, 10.0 + off, 0.0, 0.0));
            let logo = ui.custom(holder, look::emblem(), Style::new().size(44.0, 44.0));
            let side = (80.0 * scale) as u32;
            let (_, picture) = hyperpane::skia::render_offscreen(&mut ui, side, side, scale);
            ui.size = (80.0, 80.0);
            ui.layout();
            let r = ui.nodes[logo].rect;
            let (x, y, n) = ((r.x * scale).round() as u32, (r.y * scale).round() as u32, (44.0 * scale).round() as u32);
            let made = hearth_icon::raster(n);
            for (dx, dy) in [(n / 2, 0), (n / 2, n - 1), (0, n / 2), (n - 1, n / 2)] {
                let at = |bytes: &[u8], i: u32| bytes[i as usize * 4..][..3].to_vec();
                assert_eq!(at(picture.data(), (y + dy) * side + x + dx), at(&made, dy * n + dx), "{scale} +{off}: ({dx}, {dy})");
            }
        }
    }
}

/// Windows tells its colours and text size before the first frame, and the window only knows the buttons it was made with.
#[test]
fn the_title_bar_keeps_its_buttons_when_the_window_is_drawn_again() {
    let page = page(&state("1-ask"), &facts());
    let (mut ui, view, _) = laid_out(&page, None);
    let made = view.bar.title_bar();
    for contrast in [None, Some(SystemColors::high_contrast_black())] {
        let view = draw::repaint(&mut ui, &view, &page, contrast.as_ref());
        ui.layout();
        for button in [made.close, made.min] {
            let r = ui.nodes[button].rect;
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            ui.mouse_down(x, y, false, false);
            assert!(matches!(ui.mouse_up(x, y), Some(UiEvent::Clicked(id)) if id == button));
        }
        for (id, _) in &view.acts {
            assert!(![made.min, made.max, made.close].contains(id), "a control of the page is not a title bar button");
        }
    }
}

#[test]
fn the_keyboard_stays_where_it_was_when_the_page_changes() {
    let (mut ui, view, _) = laid_out(&page(&state("1-ask"), &facts()), None);
    ui.focus(Some(view.acts[1].0), true);
    let mut ticked = state("1-ask");
    if let State::Ask { wanted, .. } = &mut ticked {
        wanted.path = false;
    }
    let view = draw::change(&mut ui, &view, &page(&ticked, &facts()), None);
    assert_eq!(ui.focused.and_then(|id| view.act_of(id)), Some(Act::Path));
    let view = draw::change(&mut ui, &view, &page(&state("3-done"), &facts()), None);
    assert_eq!(ui.focused.and_then(|id| view.act_of(id)), Some(Act::Open), "the new page's main button");
}
