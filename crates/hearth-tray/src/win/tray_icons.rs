//! The three tray icons, made from `icon_art` for the taskbar's colour and handed out by state (a clone shares the
//! handle).

use crate::icon_art::{badged, emblem};
use crate::tray_state::IconState;
use tray_icon::Icon;

pub struct TrayIcons {
    normal: Icon,
    working: Icon,
    needs_you: Icon,
}

impl TrayIcons {
    /// `wanted`: the notification area's icon size in pixels.
    pub fn new(wanted: u32, light_taskbar: bool) -> Result<TrayIcons, String> {
        let (size, base) = emblem(wanted, light_taskbar);
        let make = |state| Icon::from_rgba(badged(base, size, state), size, size).map_err(|e| format!("tray icon: {e}"));
        Ok(TrayIcons {
            normal: make(IconState::Normal)?,
            working: make(IconState::Working)?,
            needs_you: make(IconState::NeedsYou)?,
        })
    }

    pub fn get(&self, state: IconState) -> Icon {
        match state {
            IconState::Normal => self.normal.clone(),
            IconState::Working => self.working.clone(),
            IconState::NeedsYou => self.needs_you.clone(),
        }
    }
}
