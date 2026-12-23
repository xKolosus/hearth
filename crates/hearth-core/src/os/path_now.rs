//! The folders of the PATH as it is set now. A program keeps the PATH it started with, so one installed since then is
//! only found here.

use std::path::PathBuf;

#[cfg(windows)]
pub(super) const CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
#[cfg(windows)]
pub(super) const LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;

/// The person's folders, then the machine's. Empty where the system does not keep them apart from the process.
#[cfg(windows)]
pub fn path_now() -> Vec<PathBuf> {
    let user = registry_text(CURRENT_USER, "Environment", "Path");
    let machine = registry_text(LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment", "Path");
    let all = [user, machine].into_iter().flatten().collect::<Vec<_>>();
    all.iter().flat_map(std::env::split_paths).filter(|p| p.is_absolute()).collect()
}

#[cfg(not(windows))]
pub fn path_now() -> Vec<PathBuf> {
    Vec::new()
}

/// A text value, with its `%variables%` filled in.
#[cfg(windows)]
pub(super) fn registry_text(root: isize, key: &str, value: &str) -> Option<String> {
    const TEXT_ONLY: u32 = 2;
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(root: isize, key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut u16, bytes: *mut u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(key), wide(value));
    // A PATH is at most 32,767 characters.
    let mut text = vec![0u16; 32 * 1024];
    let mut bytes = (text.len() * 2) as u32;
    // SAFETY: both names end in 0, and `bytes` is the size of `text`, which Windows never writes past.
    let failed = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), TEXT_ONLY, std::ptr::null_mut(), text.as_mut_ptr(), &mut bytes) };
    if failed != 0 {
        return None;
    }
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..end]))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn it_has_windows_own_folder() {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let system = system.to_string_lossy().to_lowercase();
        assert!(path_now().iter().any(|p| p.to_string_lossy().trim_end_matches('\\').to_lowercase() == system));
        assert_eq!(registry_text(0x8000_0001_u32 as i32 as isize, "Environment", "Hearth no such value"), None);
    }
}
