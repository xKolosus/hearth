//! The client side: `~/.hearth/machines.json` holds each paired machine's name, address and device token.
//! The token is never printed.

use crate::paths::HearthPaths;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MachineEntry {
    pub name: String,
    /// `host:port`.
    pub addr: String,
    pub token: String,
}

impl std::fmt::Debug for MachineEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineEntry").field("name", &self.name).field("addr", &self.addr).field("token", &"<hidden>").finish()
    }
}

fn file(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("machines.json")
}

/// Missing file: empty. A file that cannot be read or parsed is an error, never "empty": the next save would
/// overwrite the user's tokens.
pub fn list_machines(paths: &HearthPaths) -> Result<Vec<MachineEntry>, String> {
    match std::fs::read_to_string(file(paths)) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{} is damaged ({e}); fix or remove it", file(paths).display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("read {}: {e}", file(paths).display())),
    }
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

pub fn remove_machine(paths: &HearthPaths, name: &str) -> Result<(), String> {
    let _lock = ListLock::take(paths)?;
    let mut list = list_machines(paths)?;
    let before = list.len();
    list.retain(|m| !m.name.eq_ignore_ascii_case(name));
    if list.len() == before {
        return Err(format!("no machine named {name}"));
    }
    save(paths, &list)
}

fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(secs))).http_status_as_error(false).build().new_agent()
}

/// `host:port` (a leading `http://` and a trailing `/` are tolerated).
fn parse_addr(raw: &str) -> Result<String, String> {
    let a = raw.trim().strip_prefix("http://").unwrap_or(raw.trim()).trim_end_matches('/');
    if a.is_empty() || !a.contains(':') || a.contains(['/', '?', '@', ' ']) {
        return Err("give the address as host:port, as `hearth pair` printed it".into());
    }
    Ok(a.to_string())
}

/// A server-supplied name: printable, no invisible or direction-changing characters, at most 40 characters; the
/// address when nothing usable is left.
pub(crate) fn sanitize_name(raw: &str, fallback: &str) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| !super::store::is_unsafe_char(*c)).take(40).collect::<String>().trim().to_string() };
    let n = clean(raw);
    if n.is_empty() { clean(fallback) } else { n }
}

/// Trades the code for a device token (sent in the request body) and saves the machine. Returns the saved name
/// (never the token).
pub fn add_machine(paths: &HearthPaths, addr: &str, code: &str, my_name: &str) -> Result<String, String> {
    let addr = parse_addr(addr)?;
    let url = format!("http://{addr}/pair");
    let mut resp = agent(10)
        .post(&url)
        .send_json(serde_json::json!({"code": code.trim(), "name": my_name}))
        .map_err(|e| format!("cannot reach {addr}: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("{addr} did not answer like a Hearth gateway"))?;
    if status != 200 {
        let why = v.get("error").and_then(|e| e.as_str()).unwrap_or("refused");
        return Err(format!("pairing refused ({status}): {why}"));
    }
    let token = v.get("token").and_then(|t| t.as_str()).ok_or("no token in the answer")?.to_string();
    let name = sanitize_name(v.get("machine").and_then(|m| m.as_str()).unwrap_or(""), &addr);
    let _lock = ListLock::take(paths)?;
    let mut list = list_machines(paths)?;
    if list.iter().any(|m| m.name.eq_ignore_ascii_case(&name) && m.addr != addr) {
        return Err(format!("a different machine at another address is already saved as {name}; `hearth machines rm {name}` first"));
    }
    list.retain(|m| !m.name.eq_ignore_ascii_case(&name));
    list.push(MachineEntry { name: name.clone(), addr, token });
    save(paths, &list)?;
    Ok(name)
}

/// `GET /env` on a paired machine: the descriptor and how long the round trip took.
pub fn probe(m: &MachineEntry) -> Result<(Value, Duration), String> {
    let t = Instant::now();
    let mut resp = agent(3)
        .get(&format!("http://{}/env", m.addr))
        .header("Authorization", &format!("Bearer {}", m.token))
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let took = t.elapsed();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    Ok((serde_json::from_str(&text).map_err(|e| e.to_string())?, took))
}
