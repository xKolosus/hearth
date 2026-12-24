//! An HTML artifact shown as a live page in the Artifact Preview, through `hyperpane-web`.
//!
//! The engine starts when a page opens and ends when it closes. The page reads its own folder (styles, scripts, data, images) and nothing else.

use crate::controller::HearthApp;
use crate::ui::{Engine, RelayUiState};
use hearth_core::os::get_page_engine;
use hearth_core::{bundle_html_artifact, is_excluded_artifact_path};
use hyperpane::platform::Ctx;
use hyperpane::widgets::{Key, Mods, Ui};
use hyperpane_web::{Failure, Host, Options, Response, WebEvent, WebPage};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver};
use std::time::SystemTime;

pub(crate) const TIMER_WEB: usize = 140;
const MAX_ASSET_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct WebPreview {
    pub(crate) page: Option<WebPage>,
    showing: Option<PathBuf>,
    /// When the file was last written, as the page shows it.
    written: Option<SystemTime>,
    /// The engine being installed.
    getting: Option<Receiver<Result<(), String>>>,
    /// It was installed since Hearth started.
    got: bool,
    refused: Refused,
    /// Internet scripts and styles the page names: its content policy stops them, untold.
    outside: Rc<Cell<usize>>,
}

/// The internet addresses a page was refused. The engine also tells of the one behind a link the person clicked, before
/// or after the click: that one is offered to them, so it is not counted.
#[derive(Default)]
struct Refused {
    count: usize,
    last: Option<String>,
    link: Option<String>,
}

impl Refused {
    fn address(&mut self, address: String) {
        if self.link.as_ref() == Some(&address) {
            self.link = None;
        } else {
            self.count += 1;
            self.last = Some(address);
        }
    }

    fn link(&mut self, address: &str) {
        if self.last.as_deref() == Some(address) {
            self.last = None;
            self.count -= 1;
        } else {
            self.link = Some(address.into());
        }
    }
}

/// Esc, F keys and Ctrl or Alt keys go to Hearth, except the ones that edit text (AltGr types letters).
pub(crate) fn wanted(key: Key, mods: Mods) -> bool {
    match key {
        Key::Escape | Key::F(_) | Key::F4 => true,
        Key::A | Key::C | Key::V | Key::X | Key::Y | Key::Z => mods.alt && !mods.ctrl,
        _ => mods.ctrl != mods.alt,
    }
}

fn written(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// What to offer for a page that failed. `got`: the engine was installed since Hearth started.
fn engine_after(why: &Failure, got: bool) -> Engine {
    match why {
        Failure::Other(_) => Engine::Unasked,
        Failure::OldEngine { .. } if got => Engine::NotGot("This PC still starts an older one. Restarting the PC may help".into()),
        _ if got => Engine::NotGot("It is there, but Windows does not start it. Restarting the PC may help".into()),
        Failure::OldEngine { .. } => Engine::Old,
        Failure::NoEngine | Failure::BrokenEngine { .. } => Engine::Missing,
    }
}

impl WebPreview {
    /// The same for a page and for a website: there is one engine, and one download of it.
    pub(crate) fn offer(&self, why: &Failure) -> Engine {
        match engine_after(why, self.got) {
            Engine::Unasked => Engine::Unasked,
            _ if self.getting.is_some() => Engine::Getting,
            offer => offer,
        }
    }

    /// Follows the preview's state and its place in the window; runs after every layout.
    pub(crate) fn placed(&mut self, ui: &Ui, state: &RelayUiState, node: hyperpane::widgets::Id, data: &Path, ctx: &Ctx) {
        let want = state.artifact_preview.path.as_ref().filter(|_| state.page_wanted());
        if want != self.showing.as_ref() {
            self.showing = want.cloned();
            self.written = want.and_then(|p| written(p));
            self.refused = Refused::default();
            self.outside = Rc::default();
            let outside = self.outside.clone();
            self.page = want.map(|path| {
                let dark = state.palette.is_dark();
                WebPage::open(ctx, Options { data: data.to_path_buf(), timer: TIMER_WEB, dark, keys: wanted }, host_for(path, outside))
            });
        }
        if let Some(p) = &self.page {
            p.place(ui, node, ctx, crate::theme::zoom(), state.page_on_screen() && ui.top_overlay().is_none());
        }
    }
}

impl HearthApp {
    /// Installs the part of Windows that shows pages; the page that asked for it opens when it is there.
    pub(crate) fn get_page_engine(&mut self, ui: &mut Ui) {
        if self.web.getting.is_none() {
            let (tx, rx) = channel();
            std::thread::spawn(move || tx.send(get_page_engine()));
            self.web.getting = Some(rx);
        }
        self.state.engine_said(ui, &self.ids, None);
    }

    /// Opens the page again when its file was written since. While its agent works it stays: it may be written many times
    /// over, and someone may be using it.
    pub(crate) fn reload_changed_page(&mut self, ui: &mut Ui) {
        let Some(path) = self.web.showing.clone() else { return };
        let now = written(&path);
        if now.is_none() || now == self.web.written || self.state.selected_is_working() {
            return;
        }
        (self.web.page, self.web.showing) = (None, None);
        let place = self.state.artifact_preview.place;
        self.state.artifact_preview.open_path(&path);
        self.state.artifact_preview.place = place;
        self.state.refresh_preview(ui, &self.ids);
        ui.damage_all();
    }

    pub(crate) fn drain_page_engine(&mut self, ui: &mut Ui) {
        let Some(said) = self.web.getting.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.web.getting = None;
        self.web.got = said.is_ok();
        self.state.engine_said(ui, &self.ids, Some(said));
    }

    pub(crate) fn web_events(&mut self, ui: &mut Ui, ctx: &Ctx) {
        let events = self.web.page.as_ref().map(WebPage::take_events).unwrap_or_default();
        let mut changed = false;
        for e in events {
            match e {
                WebEvent::Shown(_) => {
                    self.state.artifact_preview.web_shown = true;
                    changed = true;
                }
                WebEvent::Failed(why) => {
                    self.web.page = None;
                    self.web.showing = None;
                    self.state.artifact_preview.engine = self.web.offer(&why);
                    self.state.artifact_preview.web_failed = Some(why.to_string());
                    crate::close_guard::take_keyboard(ctx.hwnd());
                    self.state.refresh_preview(ui, &self.ids);
                }
                WebEvent::Key(key, mods) => ctx.post_key_with(key, mods),
                // The page chose the address, so the person sees it and opens it, or not.
                WebEvent::Link(address) => {
                    self.web.refused.link(&address);
                    self.state.artifact_preview.web_link = crate::links::web_address(&address).map(str::to_string);
                    changed = true;
                }
                WebEvent::Refused(address) => {
                    self.web.refused.address(address);
                    changed = true;
                }
            }
        }
        if changed && self.state.artifact_preview.open {
            self.state.artifact_preview.web_note = match self.web.refused.count + self.web.outside.get() {
                0 => String::new(),
                1 => "1 internet address blocked".to_string(),
                n => format!("{n} internet addresses blocked"),
            };
            self.state.sync_web_note(ui, &self.ids);
        }
    }
}

fn host_for(path: &Path, outside: Rc<Cell<usize>>) -> Host {
    let path = path.to_path_buf();
    Box::new(move |asked| {
        if asked == "/" {
            return match bundle_html_artifact(&path) {
                Ok(r) => {
                    outside.set(r.warnings.iter().filter(|w| w.starts_with("External ")).count());
                    Response::html(r.html)
                }
                Err(e) => Response::html(format!("<!doctype html><meta charset=utf-8><p>{}", e.replace('<', "&lt;"))),
            };
        }
        asset(&path, asked).unwrap_or_else(Response::not_found)
    })
}

/// A file beside the page or below it, of a kind pages load.
fn asset(page: &Path, asked: &str) -> Option<Response> {
    let name = percent_decode(asked.trim_start_matches('/'))?;
    if name.contains(['\\', ':', '\0']) || name.split('/').any(|s| s == "..") {
        return None;
    }
    let base = std::fs::canonicalize(page.parent()?).ok()?;
    let file = std::fs::canonicalize(base.join(&name)).ok()?;
    if !file.starts_with(&base) || is_excluded_artifact_path(&file) {
        return None;
    }
    let mime = match file.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "csv" | "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wasm" => "application/wasm",
        _ => return None,
    };
    let meta = std::fs::metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > MAX_ASSET_BYTES {
        return None;
    }
    Some(Response { status: 200, mime: mime.into(), body: std::fs::read(&file).ok()? })
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_is_offered_only_when_a_new_one_would_help() {
        let old = Failure::OldEngine { found: "99.0.1.1".into(), needs: "125.0.2535.41" };
        let broken = Failure::BrokenEngine { found: "141.0.3537.71".into() };
        assert_eq!(engine_after(&Failure::NoEngine, false), Engine::Missing);
        assert_eq!(engine_after(&broken, false), Engine::Missing);
        assert_eq!(engine_after(&old, false), Engine::Old);
        for why in [Failure::NoEngine, broken, old] {
            assert!(matches!(engine_after(&why, true), Engine::NotGot(_)), "not the same download over and over: {why}");
        }
        assert_eq!(engine_after(&Failure::Other("the page stopped working".into()), false), Engine::Unasked);
    }

    #[test]
    fn a_clicked_link_is_not_an_address_that_was_blocked() {
        let (link, script) = ("https://example.com/more", "https://example.com/x.js");
        let mut r = Refused::default();
        r.link(link);
        r.address(link.into());
        assert_eq!(r.count, 0, "told after the click");
        r.address(script.into());
        assert_eq!(r.count, 1);
        r.address(link.into());
        r.link(link);
        assert_eq!(r.count, 1, "told before the click");
        r.address(link.into());
        assert_eq!(r.count, 2, "the page asked for it by itself");
    }

    #[test]
    fn a_page_reads_its_own_folder_and_nothing_else() {
        let top = std::env::temp_dir().join(format!("hearth-web-asset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (inside, outside) = (top.join("page"), top.join("outside"));
        std::fs::create_dir_all(inside.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for f in ["a b.css", "sub/x.js", ".env", "keys.exe"] {
            std::fs::write(inside.join(f), "in").unwrap();
        }
        std::fs::write(outside.join("s.txt"), "out").unwrap();
        // A junction: unlike a symbolic link it needs no special rights.
        let link = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(inside.join("link")).arg(&outside).output().unwrap();
        assert!(link.status.success() && inside.join("link/s.txt").exists(), "the link works");
        let page = inside.join("index.html");
        let get = |p: &str| asset(&page, p).map(|r| r.mime);

        assert_eq!(get("/a%20b.css").as_deref(), Some("text/css; charset=utf-8"));
        assert_eq!(get("/sub/x.js").as_deref(), Some("text/javascript; charset=utf-8"));
        let drive = outside.join("s.txt").display().to_string().replace('\\', "/");
        // A script from the internet is counted for the header.
        std::fs::write(&page, "<script src=\"https://cdn.example.com/x.js\"></script><p>hi").unwrap();
        let outside = Rc::new(Cell::new(0));
        assert_eq!(host_for(&page, outside.clone())("/").status, 200);
        assert_eq!(outside.get(), 1);
        for p in [
            "/../outside/s.txt",
            "/%2e%2e/outside/s.txt",
            "/%2E%2E%2Foutside%2Fs.txt",
            "/sub/../../outside/s.txt",
            "/..\\outside\\s.txt",
            "/..%5Coutside%5Cs.txt",
            &format!("/{drive}"),
            &format!("/{}", drive.replace(':', "%3A")),
            "/link/s.txt",
            "/.env",
            "/keys.exe",
            "/sub",
            "/missing.css",
            "/bad%2",
            "/bad%zz",
            "/a.css%00",
        ] {
            assert_eq!(get(p), None, "{p}");
        }
        std::fs::remove_dir(inside.join("link")).unwrap();
        std::fs::remove_dir_all(&top).unwrap();
    }
}
