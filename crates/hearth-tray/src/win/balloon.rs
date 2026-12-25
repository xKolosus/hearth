//! Notices as notification-area balloons (shown as toasts on Windows 10): tray-icon has no notices of its own, so
//! this sends `Shell_NotifyIconW` NIF_INFO for the tray's icon, by hand as the rest of `win::ffi`.

use crate::notices::Balloon;
use std::ffi::c_void;
use std::mem::size_of;

/// tray-icon numbers its icons per process from 1 (its counter.rs) and does not expose the number; this process
/// makes exactly one icon, so its id is 1. With the window handle, that names the icon to the shell.
const TRAY_ICON_UID: u32 = 1;

const NIM_MODIFY: u32 = 0x0000_0001;
const NIF_INFO: u32 = 0x0000_0010;
const NIIF_INFO: u32 = 0x0000_0001;
const NIIF_NOSOUND: u32 = 0x0000_0010;
/// Held back while the user is in quiet hours or presenting.
const NIIF_RESPECT_QUIET_TIME: u32 = 0x0000_0080;

/// Win32 `NOTIFYICONDATAW` (the Vista+ layout: 976 bytes on 64-bit Windows). The shell reads it; Rust only writes.
#[repr(C)]
#[allow(dead_code)]
struct NotifyIconData {
    cb_size: u32,
    hwnd: *mut c_void,
    uid: u32,
    flags: u32,
    callback_message: u32,
    icon: *mut c_void,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid_item: [u32; 4],
    balloon_icon: *mut c_void,
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconData) -> i32;
}

/// Shows `balloon` from the tray icon whose hidden window is `hwnd`. False if the shell refused it.
pub fn show(hwnd: *mut c_void, balloon: &Balloon, sound: bool) -> bool {
    // SAFETY: all-zero is a valid NOTIFYICONDATAW (null handles, empty strings).
    let mut nid: NotifyIconData = unsafe { std::mem::zeroed() };
    nid.cb_size = size_of::<NotifyIconData>() as u32;
    nid.hwnd = hwnd;
    nid.uid = TRAY_ICON_UID;
    nid.flags = NIF_INFO;
    fill(&mut nid.info_title, &balloon.title);
    fill(&mut nid.info, &balloon.body);
    nid.info_flags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME | if sound { 0 } else { NIIF_NOSOUND };
    // SAFETY: a fully initialised struct of the size it says, read during the call only.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) != 0 }
}

/// Copies `text` into a fixed UTF-16 buffer, clipped to leave the terminating zero and never splitting a character.
fn fill(buf: &mut [u16], text: &str) {
    let room = buf.len().saturating_sub(1);
    let mut used = 0;
    for ch in text.chars() {
        let mut units = [0u16; 2];
        let encoded = ch.encode_utf16(&mut units);
        if used + encoded.len() > room {
            break;
        }
        buf[used..used + encoded.len()].copy_from_slice(encoded);
        used += encoded.len();
    }
    for unit in &mut buf[used..] {
        *unit = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_struct_has_the_shells_layout() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(size_of::<NotifyIconData>(), 976);
    }

    #[test]
    fn text_is_clipped_to_its_buffer_with_a_terminating_zero() {
        let mut buf = [7u16; 6];
        fill(&mut buf, "abcdefgh");
        assert_eq!(buf, [97, 98, 99, 100, 101, 0]);
        fill(&mut buf, "ab😀😀");
        assert_eq!(String::from_utf16(&buf[..4]).unwrap(), "ab😀");
        assert_eq!(&buf[4..], &[0u16, 0], "the second emoji does not fit whole");
        fill(&mut buf, "");
        assert_eq!(buf, [0; 6]);
    }
}
