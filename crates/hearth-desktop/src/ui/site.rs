//! A website in the Inspector's Pages tab: its address, its buttons and the place its page takes. What it may reach is
//! Hyperpane's `OnlinePage`'s matter; here is only what the person sees and asks for. Internet websites stay human-only:
//! no agent opens one — only the address field, a link the person clicked, or a link's menu does. Localhost dev-server
//! pages are a separate loopback-only kind handled by `dev_pages.rs`.

use super::*;
use crate::links::web_address;

/// The failure's text wraps at this width, which the narrowest panel has.
const SAID_W: f32 = 320.0;

/// What the person asked of the site; the page's host takes it after the next layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteAct {
    Go(String),
    Back,
    Forward,
    Reload,
    Stop,
}

#[derive(Debug, Default, Clone)]
pub struct SiteState {
    pub open: bool,
    /// Over the whole workspace instead of beside the conversation.
    pub large: bool,
    pub act: Option<SiteAct>,
    /// The address of what is shown, as the engine tells it.
    pub address: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub failed: Option<String>,
    /// Whether the part of Windows that shows pages is why it failed.
    pub engine: Engine,
    /// Addresses and windows it tried to open by itself.
    pub refused: usize,
    /// What is wrong with the typed address.
    pub hint: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
pub struct SiteIds {
    pub(crate) bar: Id,
    pub btn_all: Id,
    pub btn_back: Id,
    pub btn_forward: Id,
    pub btn_reload: Id,
    pub btn_large: Id,
    pub btn_browser: Id,
    pub(crate) field_row: Id,
    pub field: Id,
    pub(crate) note: Id,
    pub(crate) body: Id,
    /// The part the page covers.
    pub page: Id,
    /// Shown where the page is not: that it opens, or why it did not.
    pub(crate) said: Id,
    /// Gets the part of Windows that shows pages.
    pub btn_engine: Id,
    /// Covers the workspace while the site is large.
    pub(crate) overlay: Id,
}

/// The address `typed` means, or what to say about it. Hearth asks no search engine, so words are not an address.
pub fn typed_address(typed: &str) -> Result<String, &'static str> {
    const NOT_ONE: &str = "Type a web address, such as wikipedia.org";
    let typed = typed.trim();
    if let Some(full) = web_address(typed) {
        return Ok(full.to_string());
    }
    if typed.contains("://") {
        return Err("Only http and https addresses open here");
    }
    let host = typed.split(['/', '?', '#']).next().unwrap_or("");
    let name = host.split(':').next().unwrap_or("");
    let local = name.eq_ignore_ascii_case("localhost");
    let port_ok = host.split_once(':').is_none_or(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let named = local || (name.contains('.') && !name.starts_with('.') && !name.ends_with('.'));
    if !named || !port_ok || host.contains('@') {
        return Err(NOT_ONE);
    }
    let full = format!("{}://{typed}", if local { "http" } else { "https" });
    web_address(&full).map(str::to_string).ok_or(NOT_ONE)
}

impl SiteState {
    fn note(&self) -> String {
        if let Some(hint) = self.hint {
            return hint.to_string();
        }
        if !self.open {
            return String::new();
        }
        let mut parts = Vec::new();
        if self.failed.is_none() && self.address.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) {
            parts.push("Not encrypted: others on the network could read it".to_string());
        }
        match self.refused {
            0 => {}
            1 => parts.push("1 address it tried to open was blocked".into()),
            n => parts.push(format!("{n} addresses it tried to open were blocked")),
        }
        parts.join(" · ")
    }
}

struct NoClipboard;

impl hyperpane::widgets::Clipboard for NoClipboard {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _: &str) {}
}

/// An address begins with who the site is, so its field shows the beginning. A field shows where its caret is, and
/// new text leaves that at the end.
fn show_start(ui: &mut Ui, field: Id) {
    let at_start = matches!(&ui.nodes[field].kind, Kind::Field(f) if f.edit.caret == 0);
    if ui.focused == Some(field) || at_start {
        return;
    }
    let was = std::mem::replace(&mut ui.focused, Some(field));
    ui.key(hyperpane::widgets::Key::Home, hyperpane::widgets::Mods::NONE, &mut NoClipboard);
    ui.focused = was;
}

/// The address field with its text selected, ready to be typed over.
pub fn focus_address(ui: &mut Ui, ids: &Ids) {
    let field = ids.pages.site.field;
    crate::ui::apply_text_field_action(ui, field, "field_select_all", &mut NoClipboard);
    ui.focus(Some(field), true);
}

/// The buttons, the address field and the note; `build_body` makes the rest, after the tab's list.
pub(super) fn build_site(ui: &mut Ui, view: Id, p: &Palette, f: &crate::theme::Fonts) -> SiteIds {
    let bar = ui.row(view, Style::new().w(Len::Fill(1.0)).h(Len::Px(38.0)).pad(8.0, 0.0, 8.0, 0.0).gap(5.0).cross(Align::Center));
    let mut button = |text: &str, name: &str, pad: f32| {
        let style = Style::new().h(Len::Px(CONTROL_H)).pad(pad, 0.0, pad, 0.0).radius(RADII.control).fill(p.surface);
        let b = ui.button(bar, ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.body, p), style);
        ui.set_name(b, name);
        b
    };
    let btn_all = button("All pages", "Close this website and list all pages", 9.0);
    let btn_back = button("←", "Back", 8.0);
    let btn_forward = button("→", "Forward", 8.0);
    let btn_reload = button("Reload", "Load this website again", 9.0);
    let btn_large = button("Larger", "Show this website large, in the centre", 9.0);
    let btn_browser = button("In browser", "Open this website in your browser", 9.0);

    let field_row = ui.row(view, Style::new().w(Len::Fill(1.0)).pad(8.0, 2.0, 8.0, 7.0).cross(Align::Center));
    let field = ui.field(
        field_row,
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("Type a web address", p.muted),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(CONTROL_H)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface).border(1.0, p.line),
    );
    ui.set_name(field, "Web address");
    let note = ui.text(
        view,
        Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)).pad(18.0, 0.0, 12.0, 7.0),
    );
    ui.set_visible(bar, false);
    ui.set_visible(note, false);
    SiteIds { bar, btn_all, btn_back, btn_forward, btn_reload, btn_large, btn_browser, field_row, field, note, body: view, page: view, said: view, btn_engine: view, overlay: view }
}

pub(super) fn build_body(ui: &mut Ui, view: Id, ids: &mut SiteIds, p: &Palette, f: &crate::theme::Fonts) {
    ids.body = ui.column(view, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.column(ids.body, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    ids.page = ui.column(ids.body, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).main(Align::Center).cross(Align::Center).gap(14.0));
    ui.set_name(ids.page, "Website");
    ids.said = ui.column(ids.page, Style::new().w(Len::Px(SAID_W)).gap(5.0));
    let style = Style::new().h(Len::Px(CONTROL_H)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control).fill(p.accent);
    ids.btn_engine = ui.button(ids.page, btn("", f.sans_med, TEXT_UI, p.on_accent, p.accent), style);
    ui.set_visible(ids.btn_engine, false);
    ui.set_visible(ids.body, false);
}

impl RelayUiState {
    /// Something covers the workspace, which takes no keys or clicks then.
    pub fn page_covers(&self) -> bool {
        self.artifact_preview.covers() || self.site.large || (self.dev_pages.large && self.dev_pages.is_open())
    }

    /// Takes away what covers the workspace; a page of the Pages tab goes back there.
    pub fn uncover(&mut self, ui: &mut Ui, ids: &Ids) {
        if self.dev_pages.large && self.dev_pages.is_open() {
            if self.page_fits_beside(ui, ids) {
                self.place_dev_page(ui, ids, false);
            } else {
                self.deselect_dev_page(ui, ids);
            }
        } else if !self.site.large {
            self.close_artifact_preview(ui, ids);
        } else if self.page_fits_beside(ui, ids) {
            self.place_site(ui, ids, false);
        } else {
            self.close_site(ui, ids);
        }
    }

    /// Whether the website's page is on screen now.
    pub fn site_on_screen(&self) -> bool {
        self.site_in_view() && self.site.failed.is_none()
    }

    /// Its address and buttons are there, whether or not the website opened.
    pub fn site_in_view(&self) -> bool {
        let beside = self.view == ViewMode::Focus && self.show_aux_pane && self.pages.on;
        self.site.open && !self.lightbox_open && !self.artifact_preview.covers() && !self.dev_pages.is_open() && (self.site.large || beside)
    }

    /// Opens a website beside the conversation, or large when there is no room for both. An open page or dev tab gives way.
    pub fn open_site(&mut self, ui: &mut Ui, ids: &Ids, address: &str) {
        if self.lightbox_open {
            self.close_lightbox(ui, ids);
        }
        if self.artifact_preview.open {
            self.close_page(ui, ids);
            ui.set_visible(ids.workspace_body, true);
        }
        if self.dev_pages.is_open() {
            self.deselect_dev_page(ui, ids);
        }
        let large = self.site.large || !self.page_fits_beside(ui, ids);
        self.site = SiteState { open: true, act: Some(SiteAct::Go(address.into())), address: address.into(), loading: true, ..Default::default() };
        ui.set_field_text(ids.pages.site.field, address);
        self.place_site(ui, ids, large);
    }

    /// Opens what the address field says, or says why not.
    /// Loopback dev-server addresses (`localhost:3000`, `http://127.0.0.1:5173`, `[::1]:8080`) queue a human-owned
    /// dev page instead of opening `OnlinePage`.
    pub fn submit_site(&mut self, ui: &mut Ui, ids: &Ids) {
        let raw = ui.field_text(ids.pages.site.field);
        if let Some(url) = loopback_address(raw) {
            ui.focus(None, false);
            ui.set_field_text(ids.pages.site.field, "");
            self.site.hint = None;
            self.dev_pages.acts.push(super::dev_pages::DevPageAct::Open(url));
            self.sync_site(ui, ids);
            return;
        }
        match typed_address(raw) {
            Ok(address) => {
                ui.focus(None, false);
                self.open_site(ui, ids, &address);
            }
            Err(why) => {
                self.site.hint = Some(why);
                self.sync_site(ui, ids);
            }
        }
    }

    pub fn close_site(&mut self, ui: &mut Ui, ids: &Ids) {
        let large = self.site.large;
        self.site = SiteState::default();
        ui.set_field_text(ids.pages.site.field, "");
        if large {
            self.place_site(ui, ids, false);
        }
        self.sync_pages(ui, ids);
        ui.damage_all();
    }

    /// The tab's whole content moves, buttons and address with the page, so nothing loads again.
    fn place_site(&mut self, ui: &mut Ui, ids: &Ids, large: bool) {
        self.site.large = large;
        ui.set_visible(ids.workspace_body, !large);
        ui.set_visible(ids.pages.site.overlay, large);
        super::pages::hang(ui, ids.pages.view, if large { ids.pages.site.overlay } else { ids.aux_pane }, usize::MAX);
        if large {
            self.sync_pages(ui, ids);
        } else {
            self.show_pages_tab(ui, ids, self.pages.on || self.site.open);
        }
        ui.damage_all();
    }

    /// Asks something of the open site.
    pub fn site_act(&mut self, ui: &mut Ui, ids: &Ids, act: SiteAct) {
        self.site.act = Some(act);
        // The host acts after the next frame, which this brings.
        ui.mark_dirty(ids.pages.site.bar);
    }

    /// The part of Windows that shows pages is being got (`None`), or that ended. Whatever waits for it goes on.
    pub(crate) fn engine_said(&mut self, ui: &mut Ui, ids: &Ids, said: Option<Result<(), String>>) {
        let (next, there) = match said {
            None => (Engine::Getting, false),
            Some(Ok(())) => (Engine::Unasked, true),
            Some(Err(why)) => (Engine::NotGot(why), false),
        };
        let getting = next == Engine::Getting;
        let preview = &mut self.artifact_preview;
        if getting || preview.engine == Engine::Getting {
            preview.engine = next.clone();
            if there {
                preview.web_failed = None;
            }
            self.refresh_preview(ui, ids);
        }
        let waits = if getting { self.site.engine != Engine::Unasked } else { self.site.engine == Engine::Getting };
        if waits {
            self.site.engine = next;
            if there {
                (self.site.failed, self.site.loading) = (None, true);
                self.site_act(ui, ids, SiteAct::Go(self.site.address.clone()));
            }
            self.sync_site(ui, ids);
        }
    }

    pub(super) fn handle_site_click(&mut self, ui: &mut Ui, ids: &Ids, id: Id) -> bool {
        let t = &ids.pages.site;
        if id == t.btn_all {
            self.close_site(ui, ids);
            self.show_pages_tab(ui, ids, true);
        } else if id == t.btn_back {
            self.site_act(ui, ids, SiteAct::Back);
        } else if id == t.btn_forward {
            self.site_act(ui, ids, SiteAct::Forward);
        } else if id == t.btn_reload {
            self.site_act(ui, ids, if self.site.loading { SiteAct::Stop } else { SiteAct::Reload });
        } else if id == t.btn_large && self.site.large {
            self.uncover(ui, ids);
        } else if id == t.btn_large {
            self.place_site(ui, ids, true);
        } else {
            return false;
        }
        true
    }

    /// What the engine told: only words change, never the page's place.
    pub fn sync_site(&self, ui: &mut Ui, ids: &Ids) {
        let (t, s, p) = (&ids.pages.site, &self.site, &self.palette);
        let note = s.note();
        ui.set_text(t.note, &note);
        ui.set_visible(t.note, !note.is_empty() && !self.artifact_preview.in_tab() && !self.dev_pages.is_open());
        if !s.open {
            return;
        }
        // Not under the person's hands while they type another one.
        if ui.focused != Some(t.field) && ui.field_text(t.field) != s.address {
            ui.set_field_text(t.field, &s.address);
        }
        show_start(ui, t.field);
        let reload = if s.loading { "Stop" } else { "Reload" };
        ui.set_text(t.btn_reload, reload);
        ui.set_name(t.btn_reload, if s.loading { "Stop loading" } else { "Load this website again" });
        for (id, on, name) in [(t.btn_back, s.back, "Back"), (t.btn_forward, s.forward, "Forward")] {
            ui.set_color(id, if on { p.body } else { p.muted.alpha(110) });
            ui.set_name(id, &format!("{name}{}", if on { "" } else { ", nothing there" }));
        }
        ui.set_text(t.btn_large, if s.large { "Smaller · Esc" } else { "Larger" });
        ui.clear(t.said);
        let f = fonts();
        let (words, button) = s.engine.words().unzip();
        let button = button.flatten().filter(|_| s.failed.is_some());
        ui.set_visible(t.btn_engine, button.is_some());
        ui.set_text(t.btn_engine, button.unwrap_or_default());
        if let Some(why) = &s.failed {
            ui.text(t.said, Label::new("This page did not open", f.sans_med, TEXT_UI, p.ink), Style::new());
            super::anvil_page::prose(ui, t.said, &words.unwrap_or_else(|| sentence(why)), SAID_W, p);
        } else {
            // A menu that reaches over an open page hides it for as long: nothing is being opened then.
            let label = Label::new(if s.loading { "Opening the website…" } else { "" }, f.sans, TEXT_UI, p.muted).align(Align::Center);
            ui.text(t.said, label, Style::new().w(Len::Fill(1.0)));
        }
    }
}

/// If `raw` is a plain loopback address (`localhost:3000`, `http://127.0.0.1:5173`, `[::1]:8080`), returns its
/// normalized `http://...` URL so the site bar can route it to a human-owned dev tab.
fn loopback_address(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    hearth_core::dev_pages::LocalUrl::parse(&candidate, &[]).ok().map(|u| u.as_str().to_string())
}

fn sentence(words: &str) -> String {
    let mut chars = words.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str().trim_end_matches('.'))
}

#[cfg(test)]
mod tests {
    use super::tests_fixtures::*;
    use super::tests_jobs::picture;
    use crate::controller::panels::PAGES;
    use super::*;

    fn start() -> (Ui, Ids, RelayUiState) {
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.size = (1420.0, 860.0);
        ui.layout();
        state.show_pages_tab(&mut ui, &ids, true);
        ui.layout();
        (ui, ids, state)
    }

    fn type_address(ui: &mut Ui, ids: &Ids, state: &mut RelayUiState, text: &str) {
        ui.set_field_text(ids.pages.site.field, text);
        state.submit_site(ui, ids);
        ui.layout();
    }

    #[test]
    fn only_addresses_open_and_words_do_not() {
        for (typed, opens) in [
            ("wikipedia.org", "https://wikipedia.org"),
            ("  en.wikipedia.org/wiki/Hearth?a=1#b ", "https://en.wikipedia.org/wiki/Hearth?a=1#b"),
            ("http://example.com", "http://example.com"),
            ("HTTPS://Example.com/A", "HTTPS://Example.com/A"),
            ("example.com:8443/x", "https://example.com:8443/x"),
            ("localhost:3000", "http://localhost:3000"),
        ] {
            assert_eq!(typed_address(typed).as_deref(), Ok(opens), "{typed}");
        }
        for typed in ["", "hearth", "how to build a hearth", "a b.com", "javascript:alert(1)", "file:///C:/x.html", r"C:\x.html", "mailto:a@b.co", "ftp://a.co", "google.com@evil.co", ".com", "a.", "a.co:x"] {
            assert!(typed_address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn a_site_opens_beside_goes_large_and_comes_back() {
        let (mut ui, ids, mut state) = start();
        let t = ids.pages.site;
        assert!(ui.nodes[t.field_row].visible && !ui.nodes[t.bar].visible && !state.page_beside());
        picture(&mut ui, "site-none");
        type_address(&mut ui, &ids, &mut state, "wikipedia.org");
        assert_eq!(state.site.act, Some(SiteAct::Go("https://wikipedia.org".into())));
        assert!(state.page_beside() && state.site_on_screen() && !state.page_covers());
        assert!(ui.nodes[t.bar].visible && ui.nodes[t.body].visible && !ui.nodes[ids.pages.list].visible);
        ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.default);
        ui.mark_dirty(ids.aux_pane);
        state.site.loading = false;
        state.site.back = true;
        state.site.address = "https://en.wikipedia.org/wiki/Main_Page".into();
        state.sync_site(&mut ui, &ids);
        assert_eq!(ui.field_text(t.field), "https://en.wikipedia.org/wiki/Main_Page");
        assert!(matches!(&ui.nodes[t.field].kind, Kind::Field(f) if f.edit.caret == 0), "its beginning shows");
        assert_eq!(ui.focused, None);
        picture(&mut ui, "site-open");

        assert!(state.handle_pages_click(&mut ui, &ids, t.btn_large));
        ui.layout();
        assert!(state.page_covers() && state.site_on_screen() && !ui.nodes[ids.workspace_body].visible);
        assert!(ui.nodes[t.page].rect.w > 1300.0, "{:?}", ui.nodes[t.page].rect);
        picture(&mut ui, "site-large");
        state.uncover(&mut ui, &ids);
        ui.layout();
        assert!(state.page_beside() && ui.nodes[ids.workspace_body].visible && ui.nodes[ids.pages.view].parent == Some(ids.aux_pane));

        // Behind the other tab the site lives on, out of sight.
        state.show_pages_tab(&mut ui, &ids, false);
        assert!(state.site.open && !state.site_on_screen());
        state.show_pages_tab(&mut ui, &ids, true);
        assert!(state.handle_pages_click(&mut ui, &ids, t.btn_all));
        assert!(!state.site.open && ui.nodes[ids.pages.list].visible && ui.field_text(t.field).is_empty());
    }

    #[test]
    fn the_narrowest_panel_holds_every_button() {
        let (mut ui, ids, mut state) = start();
        type_address(&mut ui, &ids, &mut state, "wikipedia.org");
        ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.min);
        ui.mark_dirty(ids.aux_pane);
        ui.layout();
        let (last, around) = (ui.nodes[ids.pages.site.btn_browser].rect, ui.nodes[ids.aux_pane].rect);
        assert!(last.right() <= around.right() - 4.0 && last.w > 40.0, "{last:?} in {around:?}");
        picture(&mut ui, "site-narrow");
    }

    #[test]
    fn a_wrong_address_and_a_site_that_fails_say_why() {
        let (mut ui, ids, mut state) = start();
        let t = ids.pages.site;
        type_address(&mut ui, &ids, &mut state, "how to build a hearth");
        assert!(!state.site.open && ui.nodes[t.note].visible, "nothing is sent anywhere");
        assert!(ui.nodes[t.note].text().starts_with("Type a web address"));
        type_address(&mut ui, &ids, &mut state, "localhost:3000");
        assert!(!ui.nodes[t.note].text().contains("Type a web address"));
        assert!(!state.site.open, "loopback routes to dev pages");
        assert_eq!(state.dev_pages.acts.pop(), Some(super::dev_pages::DevPageAct::Open("http://localhost:3000/".into())));
        state.open_site(&mut ui, &ids, "http://192.168.1.10:3000");
        state.site.failed = Some("this address is on this PC or the home network, which websites may not reach from here".into());
        state.site.loading = false;
        state.sync_site(&mut ui, &ids);
        ui.layout();
        assert!(!state.site_on_screen(), "the words are not covered");
        let said: Vec<&str> = ui.nodes[t.said].children.iter().map(|&c| ui.nodes[c].text()).collect();
        assert_eq!(said[0], "This page did not open");
        assert!(!ui.nodes[t.btn_engine].visible, "no engine would help this address");
        picture(&mut ui, "site-failed");
        state.site.engine = Engine::Missing;
        state.sync_site(&mut ui, &ids);
        ui.layout();
        let said: Vec<&str> = ui.nodes[t.said].children.iter().map(|&c| ui.nodes[c].text()).collect();
        assert!(said[1].starts_with("To show pages, Hearth uses WebView2"), "{said:?}");
        assert!(ui.nodes[t.btn_engine].visible && ui.nodes[t.btn_engine].text() == "Get it from Microsoft");
        picture(&mut ui, "site-no-engine");
        state.engine_said(&mut ui, &ids, None);
        assert!(!ui.nodes[t.btn_engine].visible && state.site.engine == Engine::Getting, "one download is enough");
        state.engine_said(&mut ui, &ids, Some(Err("the download stopped".into())));
        assert_eq!(ui.nodes[t.btn_engine].text(), "Try again");
        state.engine_said(&mut ui, &ids, None);
        state.engine_said(&mut ui, &ids, Some(Ok(())));
        assert!(state.site.failed.is_none() && matches!(state.site.act, Some(SiteAct::Go(_))), "it opens by itself");
    }

    #[test]
    fn without_room_a_site_opens_large_and_esc_closes_it() {
        let (mut ui, ids, mut state) = start();
        ui.size = (1020.0, 640.0);
        ui.layout();
        type_address(&mut ui, &ids, &mut state, "example.com");
        assert!(state.page_covers() && !ui.nodes[ids.workspace_body].visible);
        state.uncover(&mut ui, &ids);
        assert!(!state.site.open && !state.page_covers() && ui.nodes[ids.workspace_body].visible);
    }

    #[test]
    fn a_page_and_a_site_give_way_to_each_other_and_a_page_s_link_is_shown_before_it_opens() {
        let dir = std::env::temp_dir().join(format!("hearth_site_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("report.html");
        std::fs::write(&page, "<p>hi").unwrap();
        let (mut ui, ids, mut state) = start();
        type_address(&mut ui, &ids, &mut state, "example.com");
        state.open_artifact_preview(&mut ui, &ids, &page);
        assert!(!state.site.open && state.artifact_preview.in_tab() && !ui.nodes[ids.pages.site.field_row].visible);

        assert!(!ui.nodes[ids.pages.link_row].visible);
        state.artifact_preview.web_link = Some("https://example.com/more".into());
        state.sync_web_note(&mut ui, &ids);
        assert!(ui.nodes[ids.pages.link_row].visible && !state.site.open, "shown, not opened");
        assert_eq!(ui.nodes[ids.pages.link_text].text(), "Link to https://example.com/more");
        ui.layout();
        picture(&mut ui, "site-link");
        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.btn_link));
        assert!(state.site.open && !state.artifact_preview.open);
        assert_eq!(state.site.act, Some(SiteAct::Go("https://example.com/more".into())));
        std::fs::remove_dir_all(&dir).ok();
    }
}
