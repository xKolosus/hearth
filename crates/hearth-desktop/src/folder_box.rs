//! The small box that asks which folder to work in: its path typed or pasted, or found with Windows' own dialog.

use crate::theme::{btn, fonts, para_height, Palette, RADII, TEXT_SECONDARY, TEXT_TITLE, TEXT_UI};
use crate::ui::answer_button;
use hyperpane::widgets::{Align, Ellipsis, Field, Id, Label, Len, Paragraph, Style, Ui, UiEvent};
use std::path::{Path, PathBuf};

const WIDTH: f32 = 520.0;

#[derive(Debug, PartialEq, Eq)]
pub enum FolderAnswer {
    /// Not the box's event.
    Ignored,
    Handled,
    Browse,
    /// This folder, and whether the message that is written waits for it.
    Use(PathBuf, bool),
}

struct Parts {
    root: Id,
    field: Id,
    said: Id,
    go: Id,
    browse: Id,
    cancel: Id,
}

#[derive(Default)]
pub struct FolderBox {
    parts: Option<Parts>,
    pub then_send: bool,
}

const HINT: &str = "Its path, as in D:\\code\\my-project";

/// A path as people write or paste it: with quotes around it, `/`, or `~` for their own folder.
fn read_path(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').trim();
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => home?.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(if cfg!(windows) { text.replace('/', "\\") } else { text.to_string() }),
    };
    path.is_absolute().then(|| path.components().collect())
}

impl FolderBox {
    pub fn open(&mut self, ui: &mut Ui, now: Option<&Path>, then_send: bool, p: &Palette) {
        self.close(ui);
        let f = fonts();
        self.then_send = then_send;
        let root = ui.overlay(crate::theme::modal_overlay(), Style::new().w(Len::Px(WIDTH)).pad_all(18.0).gap(12.0).fill(p.surface).border(1.0, p.line).radius(RADII.card));
        ui.set_name(root, "Folder to work in");
        ui.text(root, Label::new("Which folder?", f.sans_semi, TEXT_TITLE, p.ink), Style::new());
        let field = ui.field(
            root,
            Field::new("", f.sans, TEXT_UI, p.ink).placeholder(HINT, p.muted),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.bg).border(1.0, p.line),
        );
        ui.set_name(field, "The folder's path");
        ui.set_field_text(field, &now.map(|n| n.display().to_string()).unwrap_or_default());
        let text = if then_send { "Your message goes once you have chosen it." } else { "Any folder will do, with Git or without." };
        let line = Paragraph::new(text, f.sans, TEXT_SECONDARY, p.muted);
        let tall = para_height(&line, WIDTH - 36.0).ceil() + 2.0;
        let said = ui.text(root, Label::new(text, f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)).h(Len::Px(tall)));
        let row = ui.row(root, Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
        let small = Style::new().h(Len::Px(28.0)).pad(12.0, 0.0, 12.0, 0.0).radius(RADII.control);
        let browse = ui.button(row, btn("Browse\u{2026}", f.sans_med, TEXT_UI, p.ink, p.surface_hover), small.border(1.0, p.line));
        ui.column(row, Style::new().w(Len::Fill(1.0)));
        let cancel = answer_button(ui, row, "Cancel", false, p);
        let go = answer_button(ui, row, "Use folder", true, p);
        self.parts = Some(Parts { root, field, said, go, browse, cancel });
        ui.open(root);
        ui.focus(Some(field), true);
    }

    pub fn close(&mut self, ui: &mut Ui) {
        if let Some(parts) = self.parts.take() {

            ui.remove_overlay(parts.root);
        }
    }

    pub fn handle(&mut self, ui: &mut Ui, ev: UiEvent, home: Option<&Path>, p: &Palette) -> FolderAnswer {
        let Some(parts) = &self.parts else { return FolderAnswer::Ignored };
        let (field, said) = (parts.field, parts.said);
        match ev {
            UiEvent::Closed(id) if id == parts.root => self.close(ui),
            UiEvent::Clicked(id) if id == parts.cancel => self.close(ui),
            UiEvent::Clicked(id) if id == parts.browse => {
                self.close(ui);
                return FolderAnswer::Browse;
            }
            UiEvent::Clicked(id) | UiEvent::Submit(id) if id == parts.go || id == field => {
                let path = read_path(ui.field_text(field), home);
                match path {
                    Some(path) if path.is_dir() => {
                        self.close(ui);
                        return FolderAnswer::Use(path, self.then_send);
                    }
                    path => {
                        ui.set_text(said, &path.map_or("Write the whole path, from the drive on.".to_string(), |path| format!("There is no folder {}.", path.display())));
                        ui.set_color(said, p.amber);
                    }
                }
            }
            UiEvent::Changed(id) if id == field => {}
            _ => return FolderAnswer::Ignored,
        }
        FolderAnswer::Handled
    }

    #[cfg(test)]
    pub fn write(&self, ui: &mut Ui, text: &str) -> Option<UiEvent> {
        let field = self.parts.as_ref()?.field;
        ui.set_field_text(field, text);
        Some(UiEvent::Submit(field))
    }

    #[cfg(test)]
    pub fn said(&self, ui: &Ui) -> Option<String> {
        Some(ui.nodes[self.parts.as_ref()?.said].text().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_as_people_paste_it() {
        let home = Path::new("C:\\Users\\Ada");
        let read = |t: &str| read_path(t, Some(home)).map(|p| p.display().to_string());
        assert_eq!(read(" \"D:\\code\\tide\\\" ").as_deref(), Some("D:\\code\\tide"));
        assert_eq!(read("D:/code/tide").as_deref(), Some("D:\\code\\tide"));
        assert_eq!(read("~/tide").as_deref(), Some("C:\\Users\\Ada\\tide"));
        assert_eq!((read("tide"), read(""), read("~ada/x")), (None, None, None));
    }
}
