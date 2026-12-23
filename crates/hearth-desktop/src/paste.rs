//! What Ctrl+V in the message box takes besides text: files copied in Explorer, and a picture, which is saved as a PNG
//! in Hearth's own folder so the agent can open it by its path.

use std::path::{Path, PathBuf};

pub(crate) enum Pasted {
    Files(Vec<PathBuf>),
    Picture(Picture),
}

pub(crate) enum Picture {
    Png(Vec<u8>),
    /// A Windows bitmap without its file header, as the clipboard holds it.
    Dib(Vec<u8>),
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const MAX_SIDE: u32 = 20_000;

/// Waits a moment for the clipboard: another program (a clipboard history, a remote desktop) holds it right after each
/// change, and a paste or copy at that time does nothing at all. `false` when it is still held after a tenth of a second.
#[cfg(windows)]
pub(crate) fn wait_until_free() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: *mut core::ffi::c_void) -> i32;
        fn CloseClipboard() -> i32;
    }
    for _ in 0..20 {
        // SAFETY: opened for no window and closed at once; nothing in it is read or changed.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            unsafe { CloseClipboard() };
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[cfg(not(windows))]
pub(crate) fn wait_until_free() -> bool {
    true
}

/// The clipboard's files or picture; `None` when it holds text, which the message box pastes itself, or nothing usable.
#[cfg(windows)]
pub(crate) fn read_clipboard() -> Option<Pasted> {
    use core::ffi::c_void;
    const CF_DIB: u32 = 8;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn CloseClipboard() -> i32;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(mem: *mut c_void) -> *mut u16;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalSize(mem: *mut c_void) -> usize;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(drop: *mut c_void, index: u32, out: *mut u16, len: u32) -> u32;
    }

    // SAFETY: the clipboard stays open while its handles are read, each is locked for the copy and never written, and
    // every buffer is as long as the call is told.
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 || OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let bytes = |format: u32| -> Option<Vec<u8>> {
            let mem = GetClipboardData(format);
            if mem.is_null() {
                return None;
            }
            let data = GlobalLock(mem);
            if data.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(data.cast::<u8>(), GlobalSize(mem)).to_vec();
            GlobalUnlock(mem);
            Some(copy)
        };
        let files = || -> Option<Vec<PathBuf>> {
            let drop = GetClipboardData(CF_HDROP);
            if drop.is_null() {
                return None;
            }
            let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let paths = (0..count).map(|i| {
                let mut name = vec![0u16; DragQueryFileW(drop, i, std::ptr::null_mut(), 0) as usize + 1];
                let len = DragQueryFileW(drop, i, name.as_mut_ptr(), name.len() as u32) as usize;
                PathBuf::from(String::from_utf16_lossy(&name[..len]))
            });
            Some(paths.collect()).filter(|p: &Vec<PathBuf>| !p.is_empty())
        };
        let png: Vec<u16> = "PNG\0".encode_utf16().collect();
        let found = files().map(Pasted::Files).or_else(|| {
            let png = bytes(RegisterClipboardFormatW(png.as_ptr())).filter(|b| b.starts_with(PNG_SIGNATURE));
            png.map(Picture::Png).or_else(|| bytes(CF_DIB).map(Picture::Dib)).map(Pasted::Picture)
        });
        CloseClipboard();
        found
    }
}

#[cfg(not(windows))]
pub(crate) fn read_clipboard() -> Option<Pasted> {
    None
}

/// Saves a pasted picture into `dir` under the time it was pasted.
pub(crate) fn save(picture: &Picture, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(format!("paste-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f")));
    match picture {
        Picture::Png(bytes) => std::fs::write(&path, bytes).map_err(|e| format!("write {}: {e}", path.display()))?,
        Picture::Dib(bytes) => {
            let (w, h, rgba) = dib_to_rgba(bytes)?;
            crate::platform_os::write_png(&path, w, h, &rgba)?;
        }
    }
    Ok(path)
}

/// The pixels of a 24 or 32 bit bitmap, which is what Windows gives for a screenshot or a copied picture.
fn dib_to_rgba(dib: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let word = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let read = || {
        let depth = dib.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))?;
        Some((word(0)? as usize, word(4)? as i32, word(8)? as i32, depth, word(16)?, word(32)? as usize))
    };
    let (header, w, h, depth, compression, colors) = read().ok_or("the picture is cut short")?;
    let (width, height) = (w.unsigned_abs(), h.unsigned_abs());
    if header < 40 || w <= 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err("the picture has no usable size".into());
    }
    // BI_RGB, or BI_BITFIELDS with the usual order of colours.
    let usual = compression == 0 || (compression == 3 && word(40) == Some(0x00ff_0000) && word(48) == Some(0x0000_00ff));
    if !usual || !matches!(depth, 24 | 32) {
        return Err(format!("a {depth} bit picture of this kind is not supported"));
    }
    let masks = if compression == 3 && header == 40 { 12 } else { 0 };
    let start = colors.checked_mul(4).and_then(|c| c.checked_add(header + masks)).ok_or("the picture is cut short")?;
    let (px, wide, tall) = (depth as usize / 8, width as usize, height as usize);
    let stride = (wide * px).div_ceil(4) * 4;
    let bits = dib.get(start..).filter(|b| b.len() >= stride * tall).ok_or("the picture is cut short")?;
    let mut rgba = Vec::with_capacity(wide * tall * 4);
    for y in 0..tall {
        // Rows run from the bottom up unless the height is negative.
        let row = if h > 0 { tall - 1 - y } else { y };
        for p in bits[row * stride..row * stride + wide * px].chunks_exact(px) {
            // The fourth byte is often left at zero, so it says nothing about transparency.
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Ok((width, height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dib(w: i32, h: i32, depth: u16, compression: u32, extra: &[u8], bits: &[u8]) -> Vec<u8> {
        let mut out = 40u32.to_le_bytes().to_vec();
        out.extend(w.to_le_bytes());
        out.extend(h.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(depth.to_le_bytes());
        out.extend(compression.to_le_bytes());
        out.extend([0u8; 20]);
        out.extend(extra);
        out.extend(bits);
        out
    }

    #[test]
    fn a_bitmap_from_the_clipboard_keeps_its_colours_and_its_right_way_up() {
        // 24 bit, one pixel a row and one byte of padding: red below, blue on top.
        let bits = [0, 0, 255, 0, 255, 0, 0, 0];
        let (w, h, rgba) = dib_to_rgba(&dib(1, 2, 24, 0, &[], &bits)).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(rgba, [0, 0, 255, 255, 255, 0, 0, 255]);
        let (_, _, top_down) = dib_to_rgba(&dib(1, -2, 24, 0, &[], &bits)).unwrap();
        assert_eq!(top_down, [255, 0, 0, 255, 0, 0, 255, 255]);
        // 32 bit with its colour masks after the header, and nothing in the fourth byte.
        let masks: Vec<u8> = [0x00ff_0000u32, 0xff00, 0xff].iter().flat_map(|m| m.to_le_bytes()).collect();
        let (_, _, one) = dib_to_rgba(&dib(1, 1, 32, 3, &masks, &[1, 2, 3, 0])).unwrap();
        assert_eq!(one, [3, 2, 1, 255]);
    }

    #[test]
    fn a_broken_bitmap_is_refused_and_never_read_past_its_end() {
        assert!(dib_to_rgba(&[]).is_err());
        assert!(dib_to_rgba(&dib(100, 100, 32, 0, &[], &[0; 16])).is_err());
        assert!(dib_to_rgba(&dib(i32::MIN, 1, 32, 0, &[], &[0; 16])).is_err());
        assert!(dib_to_rgba(&dib(1, i32::MIN, 32, 0, &[], &[0; 16])).is_err());
        assert!(dib_to_rgba(&dib(1, 1, 8, 0, &[], &[0; 16])).is_err());
    }
}
