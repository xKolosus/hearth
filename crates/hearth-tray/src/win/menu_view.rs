//! The real tray menu, mirrored from `menu_model`'s entries. Its rows are reused, never rebuilt: muda numbers every
//! item it creates, Windows carries only 16 bits of that number back on a click, and a tray that rebuilt its menu
//! on every change would run past 65,535 in a day or so and stop answering clicks. So a row's id names its
//! position, and the action comes from the entries shown now.

use crate::icon_art;
use crate::menu_model::{row_id, row_of, Dot, MenuAction, MenuEntry};
use crate::trace;
use muda::{ContextMenu, Icon, IconMenuItem, Menu, MenuId, PredefinedMenuItem};

pub struct MenuView {
    menu: Menu,
    /// Every row can carry a status dot, so every row is an icon item.
    rows: Vec<IconMenuItem>,
    /// The dot each row shows, so an icon is set only when it changes.
    row_dots: Vec<Option<Dot>>,
    /// Dot size in pixels (the small-icon size).
    dot_size: u32,
    separators: Vec<PredefinedMenuItem>,
    /// What each row does in the menu shown, by row.
    actions: Vec<Option<MenuAction>>,
    shown: Vec<MenuEntry>,
}

impl MenuView {
    pub fn new(dot_size: u32) -> MenuView {
        MenuView {
            menu: Menu::new(),
            rows: Vec::new(),
            row_dots: Vec::new(),
            dot_size,
            separators: Vec::new(),
            actions: Vec::new(),
            shown: Vec::new(),
        }
    }

    /// The menu for the tray icon: the same menu, so later changes show in it.
    pub fn context_menu(&self) -> Box<dyn ContextMenu> {
        Box::new(self.menu.clone())
    }

    /// Shows `entries`, if they differ from what is shown.
    pub fn apply(&mut self, entries: &[MenuEntry]) -> Result<(), String> {
        if entries == self.shown.as_slice() {
            trace::log(|| "menu: skipped, unchanged".into());
            return Ok(());
        }
        trace::log(|| format!("menu: applied, {} entries", entries.len()));
        while self.menu.remove_at(0).is_some() {}
        self.actions.clear();
        self.shown.clear();
        let (mut row, mut separator) = (0, 0);
        for entry in entries {
            match entry.label() {
                None => {
                    if separator == self.separators.len() {
                        self.separators.push(PredefinedMenuItem::separator());
                    }
                    self.menu.append(&self.separators[separator]).map_err(|e| e.to_string())?;
                    separator += 1;
                }
                Some(label) => {
                    if row == self.rows.len() {
                        self.rows.push(IconMenuItem::with_id(MenuId::new(row_id(row)), "", false, None, None));
                        self.row_dots.push(None);
                    }
                    let item = &self.rows[row];
                    item.set_text(label);
                    item.set_enabled(entry.action().is_some());
                    if self.row_dots[row] != entry.dot() {
                        item.set_icon(entry.dot().and_then(|d| dot_icon(self.dot_size, d)));
                        self.row_dots[row] = entry.dot();
                    }
                    self.menu.append(item).map_err(|e| e.to_string())?;
                    self.actions.push(entry.action().cloned());
                    row += 1;
                }
            }
        }
        self.shown = entries.to_vec();
        Ok(())
    }

    /// What clicking the item `id` does in the menu shown.
    pub fn action_for(&self, id: &MenuId) -> Option<&MenuAction> {
        self.actions.get(row_of(id.as_ref())?)?.as_ref()
    }
}

fn dot_icon(size: u32, dot: Dot) -> Option<Icon> {
    Icon::from_rgba(icon_art::dot(size, dot), size, size).ok()
}
