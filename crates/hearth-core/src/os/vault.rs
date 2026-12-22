//! The operating system's encrypted store for secrets. On Windows it is Credential Manager, which encrypts each entry
//! for the signed-in user. Another system gets the same five functions (macOS: Keychain, Linux: Secret Service);
//! until then it has no store, and [`AVAILABLE`] says so.

/// What the store is called in a sentence ("Encrypted by Windows").
#[cfg(windows)]
pub const NAME: &str = "Windows";
#[cfg(not(windows))]
pub const NAME: &str = "your system";

pub const AVAILABLE: bool = cfg!(windows);

#[cfg(not(windows))]
mod store {
    const NONE: &str = "this system has no encrypted store Hearth can use yet";

    pub fn put(_name: &str, _secret: &str) -> Result<(), String> {
        Err(NONE.to_string())
    }
    pub fn get(_name: &str) -> Result<Option<String>, String> {
        Err(NONE.to_string())
    }
    pub fn delete(_name: &str) -> Result<bool, String> {
        Err(NONE.to_string())
    }
    pub fn names(_prefix: &str) -> Result<Vec<String>, String> {
        Err(NONE.to_string())
    }
}

#[cfg(windows)]
mod store {
    use core::ffi::c_void;
    use std::ptr::null_mut;

    const GENERIC: u32 = 1;
    /// Stays on this PC: it does not travel with a roaming profile.
    const THIS_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;
    /// `CRED_MAX_CREDENTIAL_BLOB_SIZE`.
    const MAX_BYTES: usize = 5 * 512;

    /// `CREDENTIALW`.
    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target: *mut u16,
        comment: *mut u16,
        written: [u32; 2],
        blob_len: u32,
        blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        alias: *mut u16,
        user: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
        fn CredReadW(target: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredEnumerateW(filter: *const u16, flags: u32, count: *mut u32, out: *mut *mut *mut Credential) -> i32;
        fn CredFree(buffer: *const c_void);
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// `None` when the entry is not there.
    fn problem(what: &str) -> Option<String> {
        let e = std::io::Error::last_os_error();
        (e.raw_os_error() != Some(ERROR_NOT_FOUND)).then(|| format!("Windows could not {what} the key: {e}"))
    }

    pub fn put(name: &str, secret: &str) -> Result<(), String> {
        if secret.len() > MAX_BYTES {
            return Err("the key is too long for Windows' store".to_string());
        }
        let (mut target, mut comment, mut user) = (wide(name), wide("API key saved by Hearth"), wide("Hearth"));
        let credential = Credential {
            flags: 0,
            kind: GENERIC,
            target: target.as_mut_ptr(),
            comment: comment.as_mut_ptr(),
            written: [0; 2],
            blob_len: secret.len() as u32,
            blob: secret.as_ptr().cast_mut(),
            persist: THIS_MACHINE,
            attribute_count: 0,
            attributes: null_mut(),
            alias: null_mut(),
            user: user.as_mut_ptr(),
        };
        // SAFETY: every pointer is to a buffer that outlives the call, the texts end in 0, and Windows only reads them.
        if unsafe { CredWriteW(&credential, 0) } != 0 {
            return Ok(());
        }
        Err(problem("save").unwrap_or_else(|| "Windows did not save the key".to_string()))
    }

    pub fn get(name: &str) -> Result<Option<String>, String> {
        let target = wide(name);
        let mut found: *mut Credential = null_mut();
        // SAFETY: `target` ends in 0 and `found` is written on success only.
        if unsafe { CredReadW(target.as_ptr(), GENERIC, 0, &mut found) } == 0 {
            return problem("read").map_or(Ok(None), Err);
        }
        // SAFETY: a successful read gives one entry, whose blob is `blob_len` bytes. It is wiped before it is freed, once.
        let text = unsafe {
            let (blob, len) = ((*found).blob, (*found).blob_len as usize);
            let bytes = if blob.is_null() { &[][..] } else { std::slice::from_raw_parts(blob, len) };
            let text = std::str::from_utf8(bytes).map(str::to_string);
            if !blob.is_null() {
                std::ptr::write_bytes(blob, 0, len);
                std::hint::black_box(blob);
            }
            CredFree(found.cast());
            text
        };
        text.map(Some).map_err(|_| format!("the entry {name} in Windows' store is no key of Hearth's"))
    }

    /// Whether there was one.
    pub fn delete(name: &str) -> Result<bool, String> {
        let target = wide(name);
        // SAFETY: `target` ends in 0.
        if unsafe { CredDeleteW(target.as_ptr(), GENERIC, 0) } != 0 {
            return Ok(true);
        }
        problem("remove").map_or(Ok(false), Err)
    }

    /// The entries whose name starts with `prefix`.
    pub fn names(prefix: &str) -> Result<Vec<String>, String> {
        let filter = wide(&format!("{prefix}*"));
        let (mut count, mut list) = (0u32, null_mut::<*mut Credential>());
        // SAFETY: `filter` ends in 0; the count and the list are written on success only.
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) } == 0 {
            return problem("list").map_or(Ok(Vec::new()), Err);
        }
        // SAFETY: `list` holds `count` entries, each with a name that ends in 0. The secrets that came along are wiped,
        // and all of it is freed, once.
        let names = unsafe {
            let entries = std::slice::from_raw_parts(list, count as usize);
            let names = entries.iter().map(|&e| {
                if !(*e).blob.is_null() {
                    std::ptr::write_bytes((*e).blob, 0, (*e).blob_len as usize);
                }
                let (name, mut len) = ((*e).target.cast_const(), 0);
                if name.is_null() {
                    return String::new();
                }
                while *name.add(len) != 0 {
                    len += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(name, len))
            });
            let names: Vec<String> = names.collect();
            CredFree(list.cast());
            names
        };
        Ok(names.into_iter().filter(|n| n.starts_with(prefix)).collect())
    }
}

pub use store::{delete, get, names, put};

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_kept_replaced_listed_and_removed() {
        let prefix = format!("Hearth-test-os-{}/", std::process::id());
        let (a, b) = (format!("{prefix}one"), format!("{prefix}two"));
        assert_eq!(get(&a), Ok(None));
        assert_eq!(delete(&a), Ok(false));
        assert_eq!(names(&prefix), Ok(Vec::new()));
        put(&a, "made-up-1").unwrap();
        put(&a, "made-up-\u{e9}").unwrap();
        put(&b, "made-up-2").unwrap();
        let (kept, mut listed) = (get(&a), names(&prefix).unwrap());
        let removed = (delete(&a), delete(&b));
        listed.sort();
        assert_eq!(kept.unwrap().as_deref(), Some("made-up-\u{e9}"));
        assert_eq!(listed, [a.clone(), b]);
        assert_eq!(removed, (Ok(true), Ok(true)));
        assert_eq!(get(&a), Ok(None));
        assert!(put(&a, &"x".repeat(3000)).unwrap_err().contains("too long"));
    }
}
