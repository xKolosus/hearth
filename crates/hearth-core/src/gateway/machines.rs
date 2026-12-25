//! The other PCs this one watches: `~/.hearth/machines.json` holds each one's name, addresses and certificate's
//! fingerprint. The token that proves this PC to it is in the encrypted store ([`crate::key_vault`]) and nowhere else.
//! [`super::other_pc`] talks to them.

use super::certificate;
use super::offer::PairOffer;
use super::other_pc::Pc;
use crate::db::HearthDb;
use crate::key_store::SecretKey;
use crate::key_vault::{self, Vault};
use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

const NO_STORE: &str = "The key to another PC is kept only in the encrypted store of Windows, and this program has none.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MachineEntry {
    pub name: String,
    #[serde(default)]
    pub addresses: Vec<SocketAddr>,
    /// SHA-256 of its certificate, in hex. `None` for one from before the connection was encrypted: it has to be
    /// connected again.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

fn file(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("machines.json")
}

/// Missing file: empty. A file that cannot be read or parsed is an error, never "empty": the next save would
/// overwrite what the user has. A token that an earlier version kept in it is removed now.
pub fn list_machines(paths: &HearthPaths) -> Result<Vec<MachineEntry>, String> {
    let (list, had_token) = read(paths)?;
    if had_token {
        let _lock = ListLock::take(paths)?;
        save(paths, &read(paths)?.0)?;
    }
    Ok(list)
}

/// The list, and whether the file holds a token.
fn read(paths: &HearthPaths) -> Result<(Vec<MachineEntry>, bool), String> {
    let text = match std::fs::read_to_string(file(paths)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), false)),
        Err(e) => return Err(format!("read {}: {e}", file(paths).display())),
    };
    // What serde says of a wrong value quotes it, and an old file holds tokens.
    let damaged = || format!("{} is damaged; fix or remove it", file(paths).display());
    let raw: Vec<Value> = serde_json::from_str(&text).map_err(|_| damaged())?;
    let had_token = raw.iter().any(|m| m.get("token").is_some());
    let list = raw.into_iter().map(|m| serde_json::from_value(m).map_err(|_| damaged())).collect::<Result<_, _>>()?;
    Ok((list, had_token))
}

/// A lock file around read-modify-write: created with `create_new`, removed on drop, and taken over when older
/// than 30 s (its owner died).
struct ListLock(PathBuf);

impl ListLock {
    fn take(paths: &HearthPaths) -> Result<ListLock, String> {
        std::fs::create_dir_all(&paths.hearth_state_dir).map_err(|e| e.to_string())?;
        let path = file(paths).with_extension("json.lock");
        for _ in 0..100 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(ListLock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(30));
                    if stale {
                        let _ = std::fs::remove_file(&path);
                    } else {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                Err(e) => return Err(format!("lock {}: {e}", path.display())),
            }
        }
        Err("machines.json is busy; try again".into())
    }
}

impl Drop for ListLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn save(paths: &HearthPaths, list: &[MachineEntry]) -> Result<(), String> {
    let path = file(paths);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = path.with_extension(format!("{}.{nanos}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(list).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Forgets it: the token first, so that none stays behind without its entry. That PC goes on listing this one until it is
/// removed there. It can take seconds when the store is busy.
pub fn remove_machine(paths: &HearthPaths, name: &str) -> Result<(), String> {
    remove_machine_in(paths, key_vault::vault(), name)
}

pub(super) fn remove_machine_in(paths: &HearthPaths, vault: Option<&Vault>, name: &str) -> Result<(), String> {
    let named = |m: &MachineEntry| m.name.eq_ignore_ascii_case(name);
    let gone = list_machines(paths)?.into_iter().find(named).ok_or_else(|| format!("no PC named {name}"))?;
    if let (Some(vault), Some(fingerprint)) = (vault, &gone.fingerprint) {
        vault.remove_other_pc(fingerprint).map_err(|e| format!("The key to {name} could not be removed: {e}"))?;
    }
    let _lock = ListLock::take(paths)?;
    let mut list = read(paths)?.0;
    list.retain(|m| *m != gone);
    save(paths, &list)
}

pub(super) fn token(vault: Option<&Vault>, fingerprint: &str) -> Result<Option<SecretKey>, String> {
    vault.map_or(Ok(None), |v| v.other_pc(fingerprint))
}

/// Removes this token, unless the PC was connected again meanwhile and has another.
pub(super) fn forget_token(vault: Option<&Vault>, fingerprint: &str, old: &SecretKey) {
    let Some(vault) = vault else { return };
    if vault.other_pc(fingerprint).is_ok_and(|kept| kept.is_some_and(|k| k.expose() == old.expose())) {
        let _ = vault.remove_other_pc(fingerprint);
    }
}

/// A server-supplied name: printable, no invisible or direction-changing characters, at most 40 characters; the
/// address when nothing usable is left.
pub(crate) fn sanitize_name(raw: &str, fallback: &str) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| !super::store::is_unsafe_char(*c)).take(40).collect::<String>().trim().to_string() };
    let n = clean(raw);
    if n.is_empty() { clean(fallback) } else { n }
}

/// Trades the code that another PC shows for a token, and keeps that PC. Returns its name here. It takes seconds when the
/// PC does not answer.
pub fn add_machine(paths: &HearthPaths, code: &str, my_name: &str) -> Result<String, String> {
    add_machine_in(paths, key_vault::vault(), code, my_name)
}

pub(super) fn add_machine_in(paths: &HearthPaths, vault: Option<&Vault>, code: &str, my_name: &str) -> Result<String, String> {
    // It may have been copied with line breaks.
    let code: String = code.split_whitespace().collect();
    let offer = PairOffer::read(&code)?;
    let fingerprint = offer.fingerprint.ok_or("This code does not say how to know the PC.")?;
    // A code works once: whatever could go wrong here is asked before it is spent.
    let vault = vault.ok_or(NO_STORE)?;
    list_machines(paths)?;
    if is_this_pc(paths, &fingerprint) {
        return Err("This code is from this PC. Show one on the other PC and paste it here.".into());
    }
    let pc = Pc::new(&fingerprint, offer.addresses.clone())?;
    let (status, v) = pc
        .post("/pair", &json!({"code": offer.code, "name": my_name}))
        .map_err(|_| "The other PC does not answer. Both must be on, and on the same network.")?;
    let token = v["token"].as_str().filter(|_| status == 200).ok_or("This code no longer works. Have the other PC show a new one.")?;
    let said = sanitize_name(v["machine"].as_str().unwrap_or_default(), "Other PC");

    vault.save_other_pc(&fingerprint, token).map_err(|e| format!("The key to {said} could not be kept: {e}"))?;
    let kept = || -> Result<String, String> {
        let _lock = ListLock::take(paths)?;
        let mut list = read(paths)?.0;
        // Also one of that name from before the connection was encrypted: this is the same PC, connected again.
        list.retain(|m| m.fingerprint.as_ref().map_or(!m.name.eq_ignore_ascii_case(&said), |f| *f != fingerprint));
        let is_free = |name: &String| !list.iter().any(|m| m.name.eq_ignore_ascii_case(name));
        let numbered = (2..).map(|n| format!("{said} {n}"));
        let name = std::iter::once(said.clone()).chain(numbered).find(is_free).unwrap_or_default();
        list.push(MachineEntry { name: name.clone(), addresses: offer.addresses, fingerprint: Some(fingerprint.clone()) });
        save(paths, &list)?;
        Ok(name)
    }();
    if kept.is_err() {
        let _ = vault.remove_other_pc(&fingerprint);
    }
    kept
}

fn is_this_pc(paths: &HearthPaths, fingerprint: &str) -> bool {
    // A look must not be what makes the store.
    let own = || certificate::known(&HearthDb::open(paths).ok()?.conn).ok()?;
    paths.hearth_state_dir.join("hearth.db").is_file() && own().is_some_and(|own| own == fingerprint)
}
