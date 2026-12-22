//! The current user's registry (HKCU), as much of it as an installer needs. Values keep their type and bytes, so an
//! undo puts back exactly what was there.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
const REG_DWORD: u32 = 4;

/// `HKEY_CURRENT_USER`.
const HKCU: *mut c_void = 0x8000_0001u32 as i32 as isize as *mut c_void;
const KEY_READ: u32 = 0x2_0019;
const KEY_WRITE: u32 = 0x2_0006;
const NOT_FOUND: i32 = 2;
const MORE_DATA: i32 = 234;

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(key: *mut c_void, sub: *const u16, options: u32, access: u32, out: *mut *mut c_void) -> i32;
    fn RegCreateKeyExW(
        key: *mut c_void,
        sub: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        access: u32,
        security: *const c_void,
        out: *mut *mut c_void,
        disposition: *mut u32,
    ) -> i32;
    fn RegQueryValueExW(key: *mut c_void, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegSetValueExW(key: *mut c_void, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
    fn RegDeleteValueW(key: *mut c_void, name: *const u16) -> i32;
    fn RegDeleteKeyW(key: *mut c_void, sub: *const u16) -> i32;
    fn RegDeleteTreeW(key: *mut c_void, sub: *const u16) -> i32;
    fn RegCloseKey(key: *mut c_void) -> i32;
}

/// A value as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    pub fn text(s: &str) -> Value {
        Value::text_as(REG_SZ, s)
    }

    /// Text of type `kind`: a PATH with `%NAMES%` in it stays `REG_EXPAND_SZ`.
    pub fn text_as(kind: u32, s: &str) -> Value {
        Value { kind, data: wide(s).iter().flat_map(|c| c.to_le_bytes()).collect() }
    }

    pub fn number(n: u32) -> Value {
        Value { kind: REG_DWORD, data: n.to_le_bytes().to_vec() }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, REG_SZ | REG_EXPAND_SZ)
    }

    /// The text, up to its NUL; `None` for another type.
    pub fn as_text(&self) -> Option<String> {
        let units = self.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0);
        self.is_text().then(|| String::from_utf16_lossy(&units.collect::<Vec<_>>()))
    }
}

/// An open key, closed when dropped.
struct Key(*mut c_void);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a handle this process opened, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(code: i32, doing: &str, key: &str) -> Result<(), String> {
    match code {
        0 => Ok(()),
        _ => Err(format!("Could not {doing} {key} in the registry: {}", std::io::Error::from_raw_os_error(code))),
    }
}

fn open(key: &str, access: u32) -> Result<Option<Key>, String> {
    let mut out = null_mut();
    // SAFETY: a NUL-terminated name; the handle is closed by `Key`.
    match unsafe { RegOpenKeyExW(HKCU, wide(key).as_ptr(), 0, access, &mut out) } {
        NOT_FOUND => Ok(None),
        code => check(code, "open", key).map(|()| Some(Key(out))),
    }
}

pub fn key_exists(key: &str) -> bool {
    matches!(open(key, KEY_READ), Ok(Some(_)))
}

/// The value `name` of `key`, or `None` when either is not there.
pub fn get(key: &str, name: &str) -> Result<Option<Value>, String> {
    let Some(k) = open(key, KEY_READ)? else { return Ok(None) };
    let name = wide(name);
    let mut data = vec![0u8; 1024];
    loop {
        let (mut kind, mut len) = (0, data.len() as u32);
        // SAFETY: `len` is the buffer's size; the registry writes at most that much.
        match unsafe { RegQueryValueExW(k.0, name.as_ptr(), null_mut(), &mut kind, data.as_mut_ptr(), &mut len) } {
            NOT_FOUND => return Ok(None),
            MORE_DATA => data.resize((len as usize).max(data.len() * 2), 0),
            code => {
                check(code, "read", key)?;
                data.truncate(len as usize);
                return Ok(Some(Value { kind, data }));
            }
        }
    }
}

/// [`get`], for a text value.
pub fn get_text(key: &str, name: &str) -> Option<String> {
    get(key, name).ok().flatten().and_then(|v| v.as_text())
}

/// Writes a value, making the key if needed.
pub fn set(key: &str, name: &str, value: &Value) -> Result<(), String> {
    let mut out = null_mut();
    // SAFETY: NUL-terminated names and a buffer with its own length; the handle is closed by `Key`.
    unsafe {
        let code = RegCreateKeyExW(HKCU, wide(key).as_ptr(), 0, null(), 0, KEY_WRITE, null(), &mut out, null_mut());
        check(code, "make", key)?;
        let k = Key(out);
        let code = RegSetValueExW(k.0, wide(name).as_ptr(), 0, value.kind, value.data.as_ptr(), value.data.len() as u32);
        check(code, "write", key)
    }
}

/// Deletes a value; one that is not there is fine.
pub fn delete_value(key: &str, name: &str) -> Result<(), String> {
    let Some(k) = open(key, KEY_WRITE)? else { return Ok(()) };
    // SAFETY: as above.
    match unsafe { RegDeleteValueW(k.0, wide(name).as_ptr()) } {
        NOT_FOUND => Ok(()),
        code => check(code, "delete from", key),
    }
}

/// Deletes a key that holds no other keys, with its values.
pub fn delete_key(key: &str) -> Result<(), String> {
    // SAFETY: a NUL-terminated name.
    match unsafe { RegDeleteKeyW(HKCU, wide(key).as_ptr()) } {
        NOT_FOUND => Ok(()),
        code => check(code, "delete", key),
    }
}

/// Deletes a key and everything under it. Only ever given a key of Hearth's own.
pub fn delete_tree(key: &str) -> Result<(), String> {
    // SAFETY: a NUL-terminated name.
    match unsafe { RegDeleteTreeW(HKCU, wide(key).as_ptr()) } {
        NOT_FOUND => Ok(()),
        code => check(code, "delete", key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_with_their_type() {
        let key = format!(r"Software\HearthSetupTest-{}-registry", std::process::id());
        assert_eq!(get(&key, "Path"), Ok(None));
        let long = "x;".repeat(3000);
        for value in [Value::text_as(REG_EXPAND_SZ, r"%A%\b"), Value::text(&long), Value::number(7)] {
            set(&key, "Path", &value).unwrap();
            assert_eq!(get(&key, "Path"), Ok(Some(value)));
        }
        assert_eq!(get_text(&key, "Path"), None, "a number is not text");
        delete_value(&key, "Path").unwrap();
        delete_value(&key, "Path").unwrap();
        assert_eq!(get(&key, "Path"), Ok(None));
        assert!(key_exists(&key));
        delete_tree(&key).unwrap();
        assert!(!key_exists(&key));
    }
}
