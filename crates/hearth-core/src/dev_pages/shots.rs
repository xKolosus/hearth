//! Pictures of pages: read from the browser's base64 and kept in Hearth's own folder, the newest few of them.

use super::protocol::{ErrorCode, Fail, TabId};
use std::path::{Path, PathBuf};

/// The largest picture that is kept.
const MAX_BYTES: usize = 16 * 1024 * 1024;
const KEEP: usize = 50;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn broken(say: impl Into<String>) -> Fail {
    Fail::new(ErrorCode::Engine, say)
}

/// Standard base64, with or without the padding at its end.
pub(super) fn decode_base64(text: &str) -> Result<Vec<u8>, Fail> {
    if text.len() / 4 * 3 > MAX_BYTES + 3 {
        return Err(broken("The picture is larger than 16 MB."));
    }
    let unreadable = || broken("The browser's picture cannot be read.");
    let mut out = Vec::with_capacity(text.len() / 4 * 3 + 3);
    let (mut bits, mut held, mut padding) = (0u32, 0, 0);
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        let six = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            _ => return Err(unreadable()),
        };
        if padding > 0 {
            return Err(unreadable());
        }
        bits = (bits << 6) | u32::from(six);
        held += 1;
        if held == 4 {
            out.extend_from_slice(&bits.to_be_bytes()[1..]);
            (bits, held) = (0, 0);
        }
    }
    match (held, padding) {
        (0, 0) => {}
        (2, 0 | 2) => out.push((bits >> 4) as u8),
        (3, 0 | 1) => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => return Err(unreadable()),
    }
    Ok(out)
}

/// Keeps `png` as a file of its own and removes the oldest beyond [`KEEP`]. `at_ms` is the time by the clock.
pub(super) fn save(state_dir: &Path, tab: &TabId, at_ms: u64, png: &[u8]) -> Result<PathBuf, Fail> {
    if !png.starts_with(PNG) {
        return Err(broken("The browser gave something that is not a picture."));
    }
    if png.len() > MAX_BYTES {
        return Err(broken("The picture is larger than 16 MB."));
    }
    let dir = state_dir.join("dev-pages").join("shots");
    let unwritten = |e: std::io::Error| broken(format!("The picture could not be written: {e}"));
    std::fs::create_dir_all(&dir).map_err(unwritten)?;
    // A link in its place would lead the pictures, and what is removed, somewhere else.
    let inside = dir.canonicalize().map_err(unwritten)?.starts_with(state_dir.canonicalize().map_err(unwritten)?);
    if !inside {
        return Err(broken("Hearth's folder for pictures leads somewhere else, so nothing was written."));
    }
    let name: String = tab.0.chars().filter(char::is_ascii_alphanumeric).take(20).collect();
    let path = (at_ms..).map(|ms| dir.join(format!("{ms:013}-{name}.png"))).find(|p| !p.exists()).unwrap_or_else(|| dir.join("last.png"));
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, png).and_then(|()| std::fs::rename(&tmp, &path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(unwritten(e));
    }
    prune(&dir, &path);
    Ok(path)
}

/// Their names begin with the time, so the first by name are the oldest. `new` stays even when the clock was set back.
fn prune(dir: &Path, new: &Path) {
    let Ok(files) = std::fs::read_dir(dir) else { return };
    let is_ours = |p: &PathBuf| {
        let named_by_time = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
        named_by_time && p.extension().is_some_and(|e| e == "png") && p != new
    };
    let mut others: Vec<PathBuf> = files.flatten().map(|f| f.path()).filter(is_ours).collect();
    others.sort();
    let too_many = (others.len() + 1).saturating_sub(KEEP);
    for old in &others[..too_many] {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The magic bytes and one byte more.
    const TINY: &str = "iVBORw0KGgox";

    fn tab() -> TabId {
        TabId("t1".into())
    }

    #[test]
    fn base64_reads_as_the_standard_says() {
        for (text, bytes) in [("", ""), ("Zg==", "f"), ("Zm8=", "fo"), ("Zm9v", "foo"), ("Zm9vYg==", "foob"), ("Zm9vYmE=", "fooba"), ("Zm9vYmFy", "foobar"), ("Zg", "f"), ("Zm8", "fo"), ("Zm9v\r\nYmFy", "foobar")] {
            assert_eq!(decode_base64(text).unwrap(), bytes.as_bytes(), "{text}");
        }
        assert_eq!(decode_base64("+/+/").unwrap(), [0xfb, 0xff, 0xbf]);
        for text in ["Z", "Zg=", "Zg===", "Zm9v=", "=Zg=", "Zg==Zg==", "Zm9-", "Zm9_", "Zmé="] {
            assert!(decode_base64(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_picture_is_kept_inside_hearths_folder_whatever_the_tab_is_called() {
        let tmp = tempfile::tempdir().unwrap();
        let png = decode_base64(TINY).unwrap();
        let path = save(tmp.path(), &tab(), 5, &png).unwrap();
        assert_eq!(path, tmp.path().join("dev-pages").join("shots").join("0000000000005-t1.png"));
        assert_eq!(std::fs::read(&path).unwrap(), png);
        let odd = save(tmp.path(), &TabId("../../x".into()), 6, &png).unwrap();
        assert_eq!(odd.parent(), path.parent());
        let again = save(tmp.path(), &tab(), 5, &png).unwrap();
        assert_ne!(again, path, "a second one in the same moment does not take its place");
        assert!(std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().all(|f| f.path().extension().unwrap() == "png"));
    }

    #[test]
    fn what_is_no_picture_or_too_large_is_not_written() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(save(tmp.path(), &tab(), 1, b"<html>").is_err());
        let mut large = PNG.to_vec();
        large.resize(MAX_BYTES + 1, 0);
        assert!(save(tmp.path(), &tab(), 1, &large).is_err());
        assert!(!tmp.path().join("dev-pages").exists());
        assert!(decode_base64(&"A".repeat(MAX_BYTES / 3 * 4 + 64)).is_err());
    }

    #[test]
    fn the_newest_fifty_stay_and_other_files_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let png = decode_base64(TINY).unwrap();
        let first = save(tmp.path(), &tab(), 100, &png).unwrap();
        let note = first.with_file_name("notes.txt");
        std::fs::write(&note, "mine").unwrap();
        for ms in 101..160 {
            save(tmp.path(), &tab(), ms, &png).unwrap();
        }
        let set_back = save(tmp.path(), &tab(), 1, &png).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(first.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".png"))
            .collect();
        left.sort();
        assert_eq!(left.len(), KEEP);
        assert!(set_back.exists() && !first.exists() && note.exists());
        assert_eq!(left.last().unwrap(), "0000000000159-t1.png");
    }
}
