//! The Inspector's tabs: Session (its sections), Changes (`diff_panel` stands in it, or `files_tab` with all files), Phone (`phone_tab`) and Pages, the HTML pages of the session and websites (`site`),
//! shown beside the conversation. A page can go large in the centre and back; it is the same view that moves, so nothing loads again.

use super::inspector::AuxFileRow;
use super::*;
use crate::controller::panels::{CENTRE_MIN, PAGES, RAIL};

/// Pages listed; older ones are a line.
const MAX_PAGES: usize = 30;
/// Where the preview's body stands in its card: after the header and its line.
const BODY_AT: usize = 2;

pub struct PagesIds {
    pub tab_session: Id,
    pub tab_changes: Id,
    /// Where the changes stand, and what is said there while no session is chosen.
    pub changes: Id,
    changes_none: Id,
    /// Where all files of the session's folder stand, in place of its changes.
    pub files: Id,
    pub tab_pages: Id,
    /// What the Pages tab shows: the list, or the bar, the note and the page.
    pub(crate) view: Id,
    pub(crate) list: Id,
    open: Id,
    name: Id,
    note: Id,
    pub(crate) slot: Id,
    /// A link the person clicked in a page, before it opens.
    pub(crate) link_row: Id,
    pub(crate) link_text: Id,
    pub btn_link: Id,
    pub dev_pages: super::dev_pages::DevPagesIds,
    pub site: super::site::SiteIds,
    pub btn_all: Id,
    pub btn_large: Id,
    pub btn_page: Id,
    pub btn_browser: Id,
    pub btn_close: Id,
    pub(crate) rows: Vec<(Id, PathBuf)>,
}

#[derive(Default)]
pub struct PagesState {
    /// The Pages tab is the one shown.
    pub on: bool,
    /// The Changes tab is.
    pub changes: bool,
    /// It shows all files instead of the changed ones.
    pub files: bool,
    /// It does so by itself, because the session's folder has no git; nobody chose it.
    pub files_alone: bool,
    /// How many files the session changed, once known.
    pub changed: Option<usize>,
    session: Option<String>,
    count: usize,
    html_pages: Vec<AuxFileRow>,
    sig: Option<u64>,
}

/// The tabs' row, above everything else in the Inspector.
pub(super) fn build_tabs(ui: &mut Ui, side: Id, p: &Palette, f: &crate::theme::Fonts) -> ([Id; 3], Id) {
    let row = ui.row(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(38.0)).pad(4.0, 0.0, 4.0, 0.0).gap(2.0).cross(Align::Center));
    ui.set_name(row, "Inspector tabs");
    let mut tab = |name: &str| {
        let style = Style::new().h(Len::Px(28.0)).pad(7.0, 0.0, 7.0, 0.0).radius(RADII.control);
        ui.button(row, ghost_btn(name, f.sans_med, TEXT_UI, p.body, p), style)
    };
    let tabs = ([tab("Session"), tab("Changes"), tab("Pages")], tab("Phone"));
    ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    tabs
}

/// The Pages tab's content, under the tabs.
pub(super) fn build_pages(ui: &mut Ui, side: Id, tabs: [Id; 3], p: &Palette, f: &crate::theme::Fonts) -> PagesIds {
    let changes = ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(changes, "Changes of this session");
    let changes_none = ui.text(changes, Label::new("Choose a session to see what it changed.", f.sans, TEXT_SECONDARY, p.body), Style::new().pad(14.0, 14.0, 14.0, 8.0));
    ui.set_visible(changes, false);
    let files = ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(files, "Files panel");
    ui.set_visible(files, false);
    let view = ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_name(view, "Pages of this session");
    let dev_pages = super::dev_pages::build_dev_pages(ui, view, p, f);
    let mut site = super::site::build_site(ui, view, p, f);
    let list = ui.list(
        view,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(8.0, 8.0, crate::theme::SCROLL_CLEARANCE, 8.0).gap(4.0),
    );
    ui.set_name(list, "Pages");

    let open = ui.column(view, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let bar = ui.row(open, Style::new().w(Len::Fill(1.0)).h(Len::Px(38.0)).pad(8.0, 0.0, 8.0, 0.0).gap(5.0).cross(Align::Center));
    let mut button = |parent: Id, text: &str, name: &str| {
        let style = Style::new().h(Len::Px(CONTROL_H)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.control).fill(p.surface);
        let b = ui.button(parent, ghost_btn(text, f.sans_med, TEXT_SECONDARY, p.body, p), style);
        ui.set_name(b, name);
        b
    };
    // Words, not icons: they say what they do to anyone, and a screen reader reads the same.
    let btn_all = button(bar, "All pages", "Close this page and list all pages");
    let btn_page = button(bar, "Show page", "Show the page again instead of its source");
    let btn_large = button(bar, "Larger", "Show this page large, in the centre");
    let btn_browser = button(bar, "In browser", "Open this page in your browser");
    let btn_close = button(bar, "×", "Close this page");
    let name = ui.text(
        bar,
        Label::new("", f.sans_med, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)).pad(4.0, 0.0, 4.0, 0.0),
    );
    // Its place is second: after the way back, before what can be done with the page.
    let last = ui.index_in_parent(name).unwrap_or(4);
    ui.move_child(bar, last, 1);
    let note = ui.text(
        open,
        Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)).pad(12.0, 0.0, 12.0, 7.0),
    );
    ui.column(open, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let slot = ui.column(open, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let link_row = ui.row(slot, Style::new().w(Len::Fill(1.0)).h(Len::Px(38.0)).pad(12.0, 0.0, 8.0, 0.0).gap(8.0).cross(Align::Center).fill(p.bar));
    // The site's name comes first in an address: the end is what may be cut.
    let label = Label::new("", f.sans, TEXT_SECONDARY, p.ink).ellipsis(Ellipsis::End);
    let link_text = ui.text(link_row, label, Style::new().w(Len::Fill(1.0)));
    let style = Style::new().h(Len::Px(CONTROL_H)).pad(9.0, 0.0, 9.0, 0.0).radius(RADII.control).fill(p.surface);
    let btn_link = ui.button(link_row, ghost_btn("Open link", f.sans_med, TEXT_SECONDARY, p.body, p), style);
    super::site::build_body(ui, view, &mut site, p, f);
    ui.set_visible(link_row, false);
    ui.set_visible(view, false);
    ui.set_visible(open, false);
    ui.set_visible(note, false);
    ui.set_visible(btn_page, false);
    PagesIds { tab_session: tabs[0], tab_changes: tabs[1], changes, changes_none, files, tab_pages: tabs[2], view, list, open, name, note, slot, link_row, link_text, btn_link, dev_pages, site, btn_all, btn_large, btn_page, btn_browser, btn_close, rows: Vec::new() }
}

/// Hangs `id` under another parent, as its child number `at`.
pub(crate) fn hang(ui: &mut Ui, id: Id, parent: Id, at: usize) {
    if ui.nodes[id].parent == Some(parent) {
        return;
    }
    if let Some(old) = ui.nodes[id].parent {
        ui.nodes[old].children.retain(|c| *c != id);
        ui.mark_dirty(old);
    }
    ui.nodes[id].parent = Some(parent);
    let at = at.min(ui.nodes[parent].children.len());
    ui.nodes[parent].children.insert(at, id);
    ui.mark_dirty(parent);
    ui.mark_dirty(id);
}

pub(super) fn is_page(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

impl RelayUiState {
    /// A page, a website, a local dev page or the changes are open in the tab, so the Inspector takes a page's width.
    pub fn page_beside(&self) -> bool {
        self.pages.changes
            || self.pages.on
                && (self.artifact_preview.in_tab()
                    || (self.site.open && !self.site.large)
                    || (self.dev_pages.is_open() && !self.dev_pages.large))
    }

    /// Whether the engine should run the preview's page: also while its tab is behind the Session one, so coming back
    /// loads nothing, but not once another view is shown.
    pub fn page_wanted(&self) -> bool {
        self.artifact_preview.shows_page() && (!self.artifact_preview.in_tab() || self.view == ViewMode::Focus)
    }

    /// Whether that page is on screen now.
    pub fn page_on_screen(&self) -> bool {
        self.page_wanted()
            && !self.lightbox_open
            && (!self.artifact_preview.in_tab()
                || (self.aux_shows() && self.pages.on && !self.site.open && !self.dev_pages.is_open()))
    }

    /// The Changes tab can be seen now, with the changes in it.
    pub fn changes_seen(&self) -> bool {
        self.pages.changes && !self.pages.files && self.view == ViewMode::Focus && self.aux_shows()
    }

    /// The Changes tab can be seen now, with all files in it.
    pub fn files_seen(&self) -> bool {
        self.pages.changes && self.pages.files && self.view == ViewMode::Focus && self.aux_shows()
    }

    /// Puts all files in the Changes tab, or the changes back.
    pub fn show_files(&mut self, ui: &mut Ui, ids: &Ids, files: bool) {
        self.pages.files = files;
        self.pages.files_alone = false;
        self.sync_pages(ui, ids);
        ui.damage_all();
    }

    /// Shows the Changes tab, as it was left, and the Inspector when it is closed.
    pub fn show_changes_tab(&mut self, ui: &mut Ui, ids: &Ids) {
        self.show_pages_tab(ui, ids, false);
        self.pages.changes = true;
        self.sync_pages(ui, ids);
    }

    /// Whether a session's changes stand in the tab, and how many files they are.
    pub fn tell_changes(&mut self, ui: &mut Ui, ids: &Ids, some: bool, changed: Option<usize>) {
        ui.set_visible(ids.pages.changes_none, !some);
        if self.pages.changed != changed {
            self.pages.changed = changed;
            self.sync_pages(ui, ids);
        }
    }

    /// The window has room for a page beside the conversation.
    pub(crate) fn page_fits_beside(&self, ui: &Ui, ids: &Ids) -> bool {
        let side = if self.sidebar_hidden_manual { 0.0 } else { unzoom(ui.nodes[ids.side].rect.w) };
        self.view == ViewMode::Focus && unzoom(ui.size.0) - RAIL - 2.0 - side - CENTRE_MIN >= PAGES.min
    }

    /// Shows Pages or Session, and the Inspector when it is closed.
    pub fn show_pages_tab(&mut self, ui: &mut Ui, ids: &Ids, on: bool) {
        self.pages.on = on;
        self.pages.changes = false;
        self.phone_tab.on = false;
        if !self.show_aux_pane {
            self.toggle_aux_pane(ui, ids);
        }
        self.sync_pages(ui, ids);
        ui.damage_all();
    }

    /// The tab beside, for the arrow keys: it takes the keyboard too.
    pub fn step_tabs(&mut self, ui: &mut Ui, ids: &mut Ids, right: bool) {
        let tabs = ids.inspector_tabs();
        let now = if self.phone_tab.on { 3 } else if self.pages.on { 2 } else { usize::from(self.pages.changes) };
        let to = (now + if right { 1 } else { 3 }) % 4;
        match to {
            1 => self.show_changes_tab(ui, ids),
            3 => self.show_phone_tab(ui, ids),
            _ => self.show_pages_tab(ui, ids, to == 2),
        }
        ui.focus(Some(tabs[to]), true);
    }

    /// Puts the open preview beside the conversation (`true`) or large in the centre.
    pub fn place_page(&mut self, ui: &mut Ui, ids: &Ids, beside: bool) {
        self.artifact_preview.place = if beside { PreviewPlace::Tab } else { PreviewPlace::FromTab };
        ui.set_visible(ids.workspace_body, beside);
        if beside {
            self.show_pages_tab(ui, ids, true);
        }
        self.sync_pages(ui, ids);
        self.refresh_preview(ui, ids);
        ui.damage_all();
    }

    /// Closes the page of the tab and lists the pages again.
    pub fn close_page(&mut self, ui: &mut Ui, ids: &Ids) {
        self.artifact_preview.close();
        self.refresh_preview(ui, ids);
        self.sync_pages(ui, ids);
        ui.damage_all();
    }

    /// The tabs' look, which part of the tab shows, and the preview's body in the place it belongs to.
    pub(super) fn sync_pages(&self, ui: &mut Ui, ids: &Ids) {
        let (p, t, beside) = (&self.palette, &ids.pages, self.artifact_preview.in_tab());
        let dev_open = self.dev_pages.is_open();
        let count = self.pages.count + self.dev_pages.tabs.len();
        let pages = if count == 0 { "Pages".to_string() } else { format!("Pages {count}") };
        ui.set_text(t.tab_pages, &pages);
        // The count needs the width that the tab has only while it is open.
        let changes = match self.pages.changed.filter(|_| self.pages.changes) {
            Some(n) if n > 0 => format!("Changes {n}"),
            _ => "Changes".to_string(),
        };
        ui.set_text(t.tab_changes, &changes);
        let session = !self.pages.on && !self.pages.changes && !self.phone_tab.on;
        for (id, on, name) in [(t.tab_session, session, "Session"), (t.tab_changes, self.pages.changes, changes.as_str()), (t.tab_pages, self.pages.on, pages.as_str())] {
            ui.set_fill(id, on.then_some(p.selection));
            ui.set_color(id, if on { p.ink } else { p.body });
            ui.set_name(id, &format!("{name} tab{}", if on { ", selected" } else { "" }));
        }
        ui.set_visible(ids.aux_list, session);
        ui.set_visible(t.changes, self.pages.changes && !self.pages.files);
        ui.set_visible(t.files, self.pages.changes && self.pages.files);
        self.sync_phone(ui, ids);
        ui.set_visible(t.view, self.pages.on || self.site.large || (self.dev_pages.large && dev_open));
        ui.set_visible(t.list, !beside && !self.site.open && !dev_open);
        ui.set_visible(t.site.field_row, !beside && !dev_open);
        for id in [t.site.bar, t.site.body] {
            ui.set_visible(id, self.site.open);
        }
        ui.set_visible(t.open, beside);
        ui.set_text(t.name, &self.artifact_preview.title);
        ui.set_visible(t.btn_all, self.pages.count > 1 || !self.dev_pages.tabs.is_empty());
        let (a, parent, at) = (&ids.artifact_preview, if beside { t.slot } else { ids.artifact_preview.card }, if beside { 0 } else { BODY_AT });
        for (i, id) in [t.link_row, a.body_scroll, a.page_box].into_iter().enumerate() {
            hang(ui, id, parent, at + i);
        }
        ui.set_text(a.btn_close, if self.artifact_preview.place == PreviewPlace::FromTab { "Smaller · Esc" } else { "Close · Esc" });
        self.sync_web_note(ui, ids);
        self.sync_dev_pages(ui, ids);
        self.sync_site(ui, ids);
    }

    /// What the engine said about the page: only the words change, never the page or what is around it.
    pub fn sync_web_note(&self, ui: &mut Ui, ids: &Ids) {
        let s = &self.artifact_preview;
        ui.set_text(ids.pages.note, &s.web_note);
        ui.set_visible(ids.pages.note, s.in_tab() && !s.web_note.is_empty());
        let link = s.web_link.as_deref().filter(|_| s.shows_page());
        ui.set_visible(ids.pages.link_row, link.is_some());
        if let Some(link) = link {
            ui.set_text(ids.pages.link_text, &format!("Link to {link}"));
        }
        if s.open {
            ui.set_text(ids.artifact_preview.meta, &s.meta_text());
            ui.set_text(ids.artifact_preview.page_wait, if s.web_shown { "" } else { "Opening the page…" });
        }
    }

    /// Lists the session's pages; drawn again only when they changed. A page of another session closes; dev tabs stay.
    pub(super) fn render_pages(&mut self, ui: &mut Ui, ids: &mut Ids, files: &[AuxFileRow]) {
        if self.pages.session != self.selected_session_id {
            self.pages.session = self.selected_session_id.clone();
            if self.artifact_preview.in_tab() {
                self.close_page(ui, ids);
            }
            // Nobody asked to see that this one has none.
            if self.pages.on && !files.iter().any(|r| r.openable && is_page(&r.path)) && self.dev_pages.tabs.is_empty() {
                self.pages.on = false;
                self.sync_pages(ui, ids);
            }
        }
        let pages: Vec<AuxFileRow> = files.iter().filter(|r| r.openable && is_page(&r.path)).cloned().collect();
        let mut h = DefaultHasher::new();
        for r in &pages {
            (&r.path, &r.label, r.when).hash(&mut h);
        }
        let sig = Some(h.finish());
        if self.pages.sig == sig {
            return;
        }
        self.pages.sig = sig;
        self.pages.count = pages.len();
        self.pages.html_pages = pages;
        self.rebuild_pages_list(ui, ids);
        self.sync_pages(ui, ids);
    }

    /// Rebuilds the Pages tab list with open `"Local pages"` above the session's HTML artifact pages.
    pub(super) fn rebuild_pages_list(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let (p, f, now) = (self.palette, fonts(), Utc::now());
        let list = ids.pages.list;
        ui.clear(list);
        ids.pages.rows.clear();

        let dev_tabs = self.dev_pages.tabs.clone();
        super::dev_pages::append_local_pages_list(
            ui,
            ids,
            list,
            &dev_tabs,
            self.selected_session_id.as_deref(),
            p,
            &f,
        );

        let pages = &self.pages.html_pages;
        if !dev_tabs.is_empty() && !pages.is_empty() {
            ui.text(
                list,
                Label::new("SESSION PAGES", f.sans_semi, TEXT_HEADER, p.muted),
                Style::new().pad(6.0, 10.0, 6.0, 2.0),
            );
        }
        if pages.is_empty() && dev_tabs.is_empty() {
            let label = Label::new("Pages this session makes show here.", f.sans, TEXT_SECONDARY, p.body);
            ui.text(list, label, Style::new().pad(6.0, 8.0, 6.0, 8.0));
        }
        for r in pages.iter().take(MAX_PAGES) {
            let style = Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).pad(10.0, 0.0, 10.0, 0.0).gap(8.0).cross(Align::Center);
            let row = ui.row(list, style.radius(RADII.control).fill(p.surface).clickable());
            ui.set_name(row, &format!("Open page {} ({})", r.label, r.path.display()));
            let label = Label::new(&r.label, f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End);
            ui.text(row, label, Style::new().w(Len::Fill(1.0)));
            let age = ui.text(row, Label::new(&r.meta, f.tab, TEXT_SECONDARY, p.muted), Style::new());
            clocks::keep_ago(age, r.when, now);
            ids.pages.rows.push((row, r.path.clone()));
            ids.set_context_target(row, ContextMenuTarget::InspectorArtifact { path: r.path.clone(), line: None });
        }
        if pages.len() > MAX_PAGES {
            let more = format!("+{} older, in the Gallery", pages.len() - MAX_PAGES);
            ui.text(list, Label::new(&more, f.sans, TEXT_SECONDARY, p.muted), Style::new().pad(10.0, 4.0, 10.0, 4.0));
        }
    }

    /// Takes the tabs' and the Pages tab's clicks. True when it was one.
    pub fn handle_pages_click(&mut self, ui: &mut Ui, ids: &Ids, id: Id) -> bool {
        if self.handle_site_click(ui, ids, id) {
            return true;
        }
        let t = &ids.pages;
        if id == t.btn_link {
            if let Some(link) = self.artifact_preview.web_link.take() {
                self.open_site(ui, ids, &link);
            }
        } else if id == t.tab_session || id == t.tab_pages {
            self.show_pages_tab(ui, ids, id == t.tab_pages);
        } else if id == t.btn_all {
            self.close_page(ui, ids);
        } else if id == t.btn_close {
            self.close_page(ui, ids);
            self.show_pages_tab(ui, ids, false);
        } else if id == t.btn_large {
            self.place_page(ui, ids, false);
        } else if id == t.btn_page {
            self.artifact_preview.show_source = false;
            self.refresh_preview(ui, ids);
        } else if let Some((_, path)) = t.rows.iter().find(|(row, _)| *row == id).cloned() {
            self.open_artifact_preview(ui, ids, &path);
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::tests_fixtures::*;
    use super::tests_jobs::picture;
    use super::*;

    fn row(path: &Path, when: DateTime<Utc>) -> AuxFileRow {
        let label = path.file_name().unwrap().to_string_lossy().to_string();
        AuxFileRow { path: path.into(), badge: "HTML".into(), label, meta: "1m".into(), when: Some(when), openable: true }
    }

    fn start(name: &str) -> (PathBuf, PathBuf, Ui, Ids, RelayUiState) {
        let dir = std::env::temp_dir().join(format!("hearth_pages_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (page, notes) = (dir.join("report.html"), dir.join("notes.md"));
        std::fs::write(&page, "<p>hi").unwrap();
        std::fs::write(&notes, "# hi").unwrap();
        let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        ui.size = (1420.0, 860.0);
        ui.layout();
        let now = Utc::now();
        state.render_pages(&mut ui, &mut ids, &[row(&page, now), row(&notes, now)]);
        ui.layout();
        (dir, page, ui, ids, state)
    }

    #[test]
    fn a_conversation_without_pages_opens_on_its_session_tab() {
        let (dir, page, mut ui, mut ids, mut state) = start("none");
        state.show_pages_tab(&mut ui, &ids, true);
        state.selected_session_id = Some("another".into());
        state.render_pages(&mut ui, &mut ids, &[]);
        assert!(ui.nodes[ids.aux_list].visible && !ui.nodes[ids.pages.view].visible);
        // One that has some keeps the tab the person reads.
        state.show_pages_tab(&mut ui, &ids, true);
        state.selected_session_id = Some("third".into());
        state.render_pages(&mut ui, &mut ids, &[row(&page, Utc::now())]);
        assert!(ui.nodes[ids.pages.view].visible);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_without_git_has_no_changes_and_no_worktree() {
        let (dir, _, mut ui, mut ids, mut state) = start("git");
        let id = state.selected_session_id.clone().unwrap();
        state.snapshot.all_sessions.iter_mut().find(|s| s.id == id).unwrap().cwd = Some(dir.join("src"));
        let shown = |ui: &Ui, ids: &Ids| (ui.nodes[ids.btn_show_diff].visible, ui.nodes[ids.btn_new_worktree].visible);
        state.refresh_inspector(&mut ui, &mut ids);
        assert_eq!(shown(&ui, &ids), (false, false));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        state.refresh_inspector(&mut ui, &mut ids);
        assert_eq!(shown(&ui, &ids), (true, true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_page_opens_beside_the_conversation_goes_large_and_comes_back() {
        let (dir, page, mut ui, ids, mut state) = start("place");
        assert!(ui.nodes[ids.aux_list].visible && !ui.nodes[ids.pages.view].visible);
        assert_eq!(ui.nodes[ids.pages.tab_pages].text(), "Pages 1", "the notes are no page");
        assert_eq!(ui.name(ids.pages.tab_session), Some("Session tab, selected"));

        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.tab_pages));
        assert!(!ui.nodes[ids.aux_list].visible && ui.nodes[ids.pages.view].visible && !state.page_beside());
        assert_eq!(ui.name(ids.pages.tab_pages), Some("Pages 1 tab, selected"));
        picture(&mut ui, "pages-list");

        let first = ids.pages.rows[0].0;
        assert!(state.handle_pages_click(&mut ui, &ids, first));
        let body = ids.artifact_preview.page_box;
        assert!(state.page_beside() && state.page_on_screen() && ui.nodes[ids.workspace_body].visible);
        assert!(!ui.nodes[ids.artifact_preview.overlay].visible && !state.artifact_preview.covers());
        assert_eq!(ui.nodes[body].parent, Some(ids.pages.slot));
        ui.layout();
        let (inside, around) = (ui.nodes[ids.artifact_preview.page].rect, ui.nodes[ids.aux_pane].rect);
        assert!(inside.w > 200.0 && inside.h > 400.0 && inside.x >= around.x && inside.right() <= around.right(), "{inside:?} in {around:?}");

        let w = ui.nodes[ids.aux_pane].style.w;
        ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.default);
        ui.mark_dirty(ids.aux_pane);
        picture(&mut ui, "pages-open");
        ui.nodes[ids.aux_pane].style.w = w;
        ui.mark_dirty(ids.aux_pane);
        // Behind the other tab the page lives on; it is only out of sight.
        state.show_pages_tab(&mut ui, &ids, false);
        assert!(state.page_wanted() && !state.page_on_screen());
        state.show_pages_tab(&mut ui, &ids, true);

        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.btn_large));
        assert!(state.artifact_preview.covers() && state.page_on_screen() && !ui.nodes[ids.workspace_body].visible);
        assert_eq!(ui.nodes[ids.artifact_preview.btn_close].text(), "Smaller · Esc");
        picture(&mut ui, "pages-large");
        let card = ids.artifact_preview.card;
        assert_eq!(ui.nodes[card].children[BODY_AT..BODY_AT + 3], [ids.pages.link_row, ids.artifact_preview.body_scroll, body]);

        state.close_artifact_preview(&mut ui, &ids);
        assert!(state.page_beside() && ui.nodes[ids.workspace_body].visible, "back where it came from");
        assert_eq!(state.artifact_preview.path.as_deref(), Some(page.as_path()));
        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.btn_all));
        assert!(!state.artifact_preview.open && ui.nodes[ids.pages.list].visible && ui.nodes[body].parent == Some(card));

        state.open_artifact_preview(&mut ui, &ids, &page);
        assert!(!ui.nodes[ids.pages.btn_all].visible, "there is one page: nothing else to list");
        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.btn_close));
        assert!(!state.artifact_preview.open && ui.nodes[ids.aux_list].visible, "closed, and the Session tab is back");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn code_beside_the_conversation_stays_in_its_box_at_any_width() {
        let (dir, page, mut ui, ids, mut state) = start("wrap");
        let long = format!("<style>{}</style>\n", ".a { color: red; margin: 0 auto; } ".repeat(12)).repeat(40);
        std::fs::write(&page, long).unwrap();
        state.open_artifact_preview(&mut ui, &ids, &page);
        state.artifact_preview.show_source = true;
        state.refresh_preview(&mut ui, &ids);
        let list = ids.artifact_preview.body_scroll;
        let fits = |ui: &mut Ui| {
            ui.layout();
            let paragraphs: Vec<Id> = ui.nodes[list].children.iter().filter_map(|c| ui.nodes[*c].children.first().copied()).collect();
            let mut seen = 0;
            for id in paragraphs {
                let hyperpane::widgets::Kind::Paragraph(text) = &ui.nodes[id].kind else { continue };
                let has = ui.nodes[id].rect;
                let needs = crate::theme::para_height(text, crate::theme::unzoom(has.w));
                assert!(needs <= crate::theme::unzoom(has.h) + 1.0, "needs {needs}, has {has:?}");
                seen += 1;
            }
            assert!(seen > 1, "the notice and the code");
        };
        fits(&mut ui);
        ui.nodes[ids.aux_pane].style.w = Len::Px(PAGES.default - 90.0);
        ui.mark_dirty(ids.aux_pane);
        ui.layout();
        state.rewrap_preview(&mut ui, &ids);
        fits(&mut ui);
        picture(&mut ui, "pages-code");
        assert!(ui.nodes[ids.pages.btn_page].visible, "the notice names it");
        assert!(state.handle_pages_click(&mut ui, &ids, ids.pages.btn_page));
        assert!(!state.artifact_preview.show_source && !ui.nodes[ids.pages.btn_page].visible);
        state.artifact_preview.show_source = false;
        state.artifact_preview.web_failed = Some("x".into());
        state.artifact_preview.engine = Engine::Missing;
        state.refresh_preview(&mut ui, &ids);
        picture(&mut ui, "pages-engine");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_page_opens_in_the_centre_when_there_is_no_room_beside_and_other_files_always_do() {
        let (dir, page, mut ui, ids, mut state) = start("room");
        state.open_artifact_preview(&mut ui, &ids, &dir.join("notes.md"));
        assert!(state.artifact_preview.covers());
        state.close_artifact_preview(&mut ui, &ids);
        assert!(!state.artifact_preview.open);

        ui.size = (1020.0, 640.0);
        ui.layout();
        state.open_artifact_preview(&mut ui, &ids, &page);
        assert!(state.artifact_preview.covers() && !ui.nodes[ids.workspace_body].visible);
        assert_eq!(ui.nodes[ids.artifact_preview.btn_close].text(), "Close · Esc");
        state.close_artifact_preview(&mut ui, &ids);
        assert!(!state.artifact_preview.open, "it did not come from the tab");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_page_ends_with_its_session_and_with_the_view() {
        let (dir, page, mut ui, mut ids, mut state) = start("end");
        state.open_artifact_preview(&mut ui, &ids, &page);
        assert!(state.page_beside());
        state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
        assert!(!state.page_wanted(), "no engine for a page nobody can see");
        state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
        assert!(state.page_beside() && state.page_on_screen());

        state.selected_session_id = Some("another".into());
        state.render_pages(&mut ui, &mut ids, &[]);
        assert!(!state.artifact_preview.open && ids.pages.rows.is_empty());
        assert_eq!(ui.nodes[ids.pages.tab_pages].text(), "Pages");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_blocked_address_changes_the_note_and_nothing_else() {
        let (dir, page, mut ui, ids, mut state) = start("note");
        state.open_artifact_preview(&mut ui, &ids, &page);
        assert_eq!(ui.nodes[ids.artifact_preview.page_wait].text(), "Opening the page…");
        state.artifact_preview.web_note = "1 internet address blocked".into();
        state.sync_web_note(&mut ui, &ids);
        assert!(ui.nodes[ids.pages.note].visible);
        assert_eq!(ui.nodes[ids.artifact_preview.page_wait].text(), "Opening the page…", "it has not opened yet");
        assert!(!state.artifact_preview.meta_text().contains("·  ·"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
