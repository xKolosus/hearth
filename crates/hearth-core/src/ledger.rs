use crate::agy_box::{same_path, BoxedRun};
use crate::model::{BuildLock, Claim, ClaimOverlap, LedgerRun, Provider, QuotaBucket};
use crate::os::{lock_path_for, random_token, FileLock};
use crate::paths::HearthPaths;
use chrono::Utc;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Persistent Hearth state stored under `~/.hearth/`:
/// - `runs.jsonl`: append-only ledger of runs triggered through Relay
/// - `claims.json`: active area claims across repos/providers
/// - `build-lock.json`: machine-wide build lock protecting 6 cores / 16 GB RAM
/// - `quota-cache.json`: cached quota buckets from `agy usage --json`
///
/// Every read-modify-write of `claims.json` and `build-lock.json` holds a sidecar lock (`<file>.lock`), so two
/// writers at once never lose a change or both win the build lock. The files' formats are unchanged: other tools
/// read them.
#[derive(Debug, Clone)]
pub struct Ledger {
    paths: HearthPaths,
}

impl Ledger {
    pub fn new(paths: HearthPaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &HearthPaths {
        &self.paths
    }

    fn ensure_dir(&self) -> Result<(), String> {
        fs::create_dir_all(&self.paths.hearth_state_dir)
            .map_err(|e| format!("failed to create {}: {e}", self.paths.hearth_state_dir.display()))
    }

    pub fn append_run(&self, run: &LedgerRun) -> Result<(), String> {
        self.ensure_dir()?;
        let path = self.paths.runs_ledger_path();
        let line = serde_json::to_string(run).map_err(|e| e.to_string())?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        writeln!(f, "{line}").map_err(|e| format!("write {}: {e}", path.display()))
    }

    pub fn list_runs(&self) -> Vec<LedgerRun> {
        use std::io::{Read, Seek, SeekFrom};

        let path = self.paths.runs_ledger_path();
        let Ok(mut file) = fs::File::open(path) else {
            return Vec::new();
        };
        // Tail-read at most 512 KB (P6) so a long-lived runs.jsonl never slows down startup or scans.
        const MAX_TAIL_BYTES: u64 = 512 * 1024;
        const MAX_RUNS: usize = 200;
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let skip_first_partial = if len > MAX_TAIL_BYTES {
            let _ = file.seek(SeekFrom::Start(len - MAX_TAIL_BYTES));
            true
        } else {
            false
        };
        let mut raw = String::new();
        if file.read_to_string(&mut raw).is_err() {
            return Vec::new();
        }
        let mut lines = raw.lines();
        if skip_first_partial {
            let _ = lines.next();
        }
        let mut out = Vec::new();
        for line in lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(run) = serde_json::from_str::<LedgerRun>(trimmed) {
                out.push(run);
            }
        }
        out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        out.truncate(MAX_RUNS);
        out
    }

    /// The boxed run that worked in `worktree`, however long ago; [`Self::list_runs`] reads only the newest.
    pub fn boxed_run_in(&self, worktree: &Path) -> Option<BoxedRun> {
        let name = worktree.file_name()?.to_str()?;
        let text = fs::read_to_string(self.paths.runs_ledger_path()).ok()?;
        let boxed = |line: &str| serde_json::from_str::<LedgerRun>(line).ok()?.boxed;
        let mut naming = text.lines().rev().filter(|line| line.contains(name));
        naming.find_map(|line| boxed(line).filter(|b| same_path(&b.worktree, worktree)))
    }

    pub fn list_claims(&self) -> Vec<Claim> {
        let path = self.paths.claims_path();
        let Ok(text) = fs::read_to_string(path) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn add_claim(
        &self,
        repo: &str,
        area: &str,
        provider: Provider,
        session_id: Option<String>,
        purpose: &str,
    ) -> Result<(Claim, Vec<ClaimOverlap>), String> {
        self.ensure_dir()?;
        let _held = self.claims_lock()?;
        let mut claims = self.list_claims();
        let repo_clean = repo.trim();
        let area_clean = normalize_area(area);
        // Repeating the exact same claim for the same session returns the existing claim instead of duplicating.
        if let Some(sid) = session_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(existing) = claims.iter().find(|c| {
                c.session_id.as_deref() == Some(sid)
                    && c.repo.eq_ignore_ascii_case(repo_clean)
                    && normalize_area(&c.area).eq_ignore_ascii_case(&area_clean)
            }) {
                let overlaps = detect_overlaps(&claims);
                return Ok((existing.clone(), overlaps));
            }
        }
        let claim = Claim {
            id: new_claim_id(&claims),
            repo: repo_clean.to_string(),
            area: area_clean,
            provider,
            session_id,
            purpose: purpose.trim().to_string(),
            created_at: Utc::now(),
        };
        claims.push(claim.clone());
        let overlaps = detect_overlaps(&claims);
        write_json_atomic(&self.paths.claims_path(), &claims)?;
        Ok((claim, overlaps))
    }

    /// Removes the claim with exactly this id. Never a prefix: `clm-` would otherwise remove every claim.
    pub fn remove_claim(&self, id: &str) -> Result<bool, String> {
        self.ensure_dir()?;
        let _held = self.claims_lock()?;
        let mut claims = self.list_claims();
        let before = claims.len();
        claims.retain(|c| c.id != id.trim());
        let removed = claims.len() < before;
        if removed {
            write_json_atomic(&self.paths.claims_path(), &claims)?;
        }
        Ok(removed)
    }

    pub fn clear_repo_claims(&self, repo: &str) -> Result<usize, String> {
        self.ensure_dir()?;
        let _held = self.claims_lock()?;
        let mut claims = self.list_claims();
        let before = claims.len();
        claims.retain(|c| !c.repo.eq_ignore_ascii_case(repo));
        let removed = before - claims.len();
        if removed > 0 {
            write_json_atomic(&self.paths.claims_path(), &claims)?;
        }
        Ok(removed)
    }

    /// The build lock, if its holder still lives (a pid-0 lock is manual and always counts). A stale lock reads as
    /// free but is left on disk: a read never changes the file; the next acquire replaces it.
    pub fn read_build_lock(&self) -> Option<BuildLock> {
        read_lock_file(&self.paths.build_lock_path()).filter(is_held)
    }

    pub fn acquire_build_lock(
        &self,
        holder: &str,
        provider: Option<Provider>,
        repo: &str,
        command: &str,
        pid: u32,
    ) -> Result<BuildLock, BuildLock> {
        let lock = BuildLock {
            holder: holder.to_string(),
            provider,
            repo: repo.to_string(),
            command: command.to_string(),
            pid,
            acquired_at: Utc::now(),
        };
        let _ = self.ensure_dir();
        // Check and write under one lock, so two callers never both win.
        let _held = self.build_lock_lock().ok();
        if let Some(existing) = self.read_build_lock() {
            return Err(existing);
        }
        let _ = write_json_atomic(&self.paths.build_lock_path(), &lock);
        Ok(lock)
    }

    /// Removes the build lock whoever holds it: Cosmin's own CLI and the desktop.
    pub fn release_build_lock(&self) -> Result<bool, String> {
        let _ = self.ensure_dir();
        let _held = self.build_lock_lock()?;
        let path = self.paths.build_lock_path();
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Removes the build lock only while it is still `mine` (an agent's MCP server releases only what it took).
    pub fn release_build_lock_if(&self, mine: &BuildLock) -> Result<LockRelease, String> {
        let _ = self.ensure_dir();
        let _held = self.build_lock_lock()?;
        let path = self.paths.build_lock_path();
        match read_lock_file(&path) {
            None => Ok(LockRelease::AlreadyFree),
            Some(current) if same_lock(&current, mine) => {
                fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
                Ok(LockRelease::Released)
            }
            Some(current) => Ok(LockRelease::HeldByOther(current)),
        }
    }

    fn claims_lock(&self) -> Result<FileLock, String> {
        FileLock::exclusive(&lock_path_for(&self.paths.claims_path()))
    }

    fn build_lock_lock(&self) -> Result<FileLock, String> {
        FileLock::exclusive(&lock_path_for(&self.paths.build_lock_path()))
    }

    /// Every reading kept: agy's, and what the API-key providers last said (`provider_limits`).
    pub fn read_cached_quota(&self) -> Vec<QuotaBucket> {
        let agy = fs::read_to_string(self.paths.quota_cache_path()).ok();
        let mut all: Vec<QuotaBucket> = agy.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        all.extend(crate::provider_limits::read(&self.paths, Utc::now()));
        all
    }

    pub fn write_cached_quota(&self, buckets: &[QuotaBucket]) -> Result<(), String> {
        self.ensure_dir()?;
        write_json_atomic(&self.paths.quota_cache_path(), buckets)
    }
}

pub fn normalize_area(area: &str) -> String {
    let norm = area
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string();
    if norm.is_empty() {
        "*".to_string()
    } else {
        norm
    }
}

pub fn areas_overlap(a: &str, b: &str) -> bool {
    let a = normalize_area(a).to_ascii_lowercase();
    let b = normalize_area(b).to_ascii_lowercase();
    if a == "*" || b == "*" || a == b {
        return true;
    }
    a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

pub fn detect_overlaps(claims: &[Claim]) -> Vec<ClaimOverlap> {
    let mut overlaps = Vec::new();
    for i in 0..claims.len() {
        for j in (i + 1)..claims.len() {
            let a = &claims[i];
            let b = &claims[j];
            if !a.repo.eq_ignore_ascii_case(&b.repo) {
                continue;
            }
            // A session never conflicts with its own claims.
            if a.session_id.is_some() && a.session_id == b.session_id {
                continue;
            }
            if areas_overlap(&a.area, &b.area) {
                overlaps.push(ClaimOverlap {
                    repo: a.repo.clone(),
                    claim_a: a.id.clone(),
                    area_a: a.area.clone(),
                    provider_a: a.provider,
                    claim_b: b.id.clone(),
                    area_b: b.area.clone(),
                    provider_b: b.provider,
                });
            }
        }
    }
    overlaps
}

/// What [`Ledger::release_build_lock_if`] found.
#[derive(Debug, Clone)]
pub enum LockRelease {
    Released,
    AlreadyFree,
    /// Someone else's lock now (the caller's lapsed or was cleared and retaken): left alone.
    HeldByOther(BuildLock),
}

/// "clm-" and 8 random hex characters, made unique among the claims present.
fn new_claim_id(claims: &[Claim]) -> String {
    let random = random_token()
        .map(|t| t[..8].to_string())
        .unwrap_or_else(|_| format!("{:08x}", Utc::now().timestamp_subsec_nanos()));
    let base = format!("clm-{random}");
    let mut id = base.clone();
    let mut n = 1;
    while claims.iter().any(|c| c.id == id) {
        n += 1;
        id = format!("{base}-{n}");
    }
    id
}

fn read_lock_file(path: &Path) -> Option<BuildLock> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// A pid-0 lock is manual; any other lives as long as its holder.
fn is_held(lock: &BuildLock) -> bool {
    lock.pid == 0 || is_pid_alive(lock.pid)
}

fn same_lock(a: &BuildLock, b: &BuildLock) -> bool {
    a.holder == b.holder && a.pid == b.pid && a.repo == b.repo && a.command == b.command && a.acquired_at == b.acquired_at
}

pub(crate) fn write_json_atomic<T: serde::Serialize + ?Sized>(path: &Path, val: &T) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let data = serde_json::to_string_pretty(val).map_err(|e| e.to_string())?;
    fs::write(&tmp, data).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    if pid == 0 {
        return false;
    }
    // Zero-subprocess Win32 check: avoids spawning `tasklist.exe` on every poll.
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut core::ffi::c_void;
        fn GetExitCodeProcess(handle: *mut core::ffi::c_void, exit_code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
fn is_pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ledger(dir: &TempDir) -> Ledger {
        Ledger::new(HearthPaths {
            agy_brain_dir: dir.path().join("agy"),
            claude_projects_dir: dir.path().join("claude"),
            hearth_state_dir: dir.path().join("state"),
            code_roots: vec![],
        })
    }

    #[test]
    fn claims_made_at_once_are_all_kept_with_distinct_ids() {
        let dir = TempDir::new().unwrap();
        let threads: Vec<_> = (0..12)
            .map(|i| {
                let l = ledger(&dir);
                std::thread::spawn(move || {
                    l.add_claim("parrots", &format!("src/{i}"), Provider::Anthropic, None, "x").unwrap().0.id
                })
            })
            .collect();
        let mut ids: Vec<String> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let kept = ledger(&dir).list_claims();
        assert_eq!(kept.len(), 12, "no claim lost to a concurrent write");
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 12, "every id unique");
    }

    #[test]
    fn unclaim_matches_the_exact_id_never_a_prefix() {
        let dir = TempDir::new().unwrap();
        let l = ledger(&dir);
        let (a, _) = l.add_claim("parrots", "src/a", Provider::Google, None, "a").unwrap();
        l.add_claim("parrots", "src/b", Provider::Google, None, "b").unwrap();
        assert!(!l.remove_claim("clm-").unwrap(), "a prefix removes nothing");
        assert!(!l.remove_claim(&a.id[..a.id.len() - 1]).unwrap());
        assert_eq!(l.list_claims().len(), 2);
        assert!(l.remove_claim(&a.id).unwrap());
        assert_eq!(l.list_claims().len(), 1);
    }

    #[test]
    fn a_unique_id_is_made_even_when_the_random_one_is_taken() {
        let taken = |id: &str| Claim {
            id: id.into(),
            repo: "r".into(),
            area: "*".into(),
            provider: Provider::Google,
            session_id: None,
            purpose: String::new(),
            created_at: Utc::now(),
        };
        let id = new_claim_id(&[]);
        assert!(id.starts_with("clm-") && id.len() == 12, "{id}");
        assert_ne!(new_claim_id(&[taken(&id)]), id);
    }

    #[test]
    fn reading_a_stale_lock_reports_it_free_and_leaves_the_file() {
        let dir = TempDir::new().unwrap();
        let l = ledger(&dir);
        l.acquire_build_lock("crashed", None, "parrots", "cargo check", 4_000_001).unwrap();
        assert!(l.read_build_lock().is_none(), "its holder is gone");
        assert!(l.paths.build_lock_path().exists(), "a read never deletes");
        let fresh = l.acquire_build_lock("next", None, "relay", "cargo test", std::process::id()).unwrap();
        assert_eq!(l.read_build_lock().unwrap().holder, fresh.holder, "the next acquire replaces it");
    }

    #[test]
    fn a_conditional_release_removes_only_the_callers_own_lock() {
        let dir = TempDir::new().unwrap();
        let l = ledger(&dir);
        let mine = l.acquire_build_lock("me", None, "hearth", "cargo test", 0).unwrap();
        l.release_build_lock().unwrap();
        let theirs = l.acquire_build_lock("them", None, "parrots", "cargo build", 0).unwrap();
        assert!(matches!(l.release_build_lock_if(&mine).unwrap(), LockRelease::HeldByOther(h) if h.holder == "them"));
        assert_eq!(l.read_build_lock().unwrap().holder, "them", "left alone");
        assert!(matches!(l.release_build_lock_if(&theirs).unwrap(), LockRelease::Released));
        assert!(matches!(l.release_build_lock_if(&theirs).unwrap(), LockRelease::AlreadyFree));
    }

    #[test]
    fn two_acquires_at_once_never_both_win() {
        let dir = TempDir::new().unwrap();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let l = ledger(&dir);
                std::thread::spawn(move || l.acquire_build_lock(&format!("w{i}"), None, "r", "c", 0).is_ok())
            })
            .collect();
        let wins = threads.into_iter().filter_map(|t| t.join().ok()).filter(|won| *won).count();
        assert_eq!(wins, 1);
    }

    #[test]
    fn repeating_a_claim_for_the_same_session_returns_the_existing_one_and_never_self_overlaps() {
        let dir = TempDir::new().unwrap();
        let l = ledger(&dir);
        let (c1, ov1) = l
            .add_claim("hearth", "crates/hearth-mcp", Provider::Google, Some("ses-1".into()), "audit")
            .unwrap();
        assert!(ov1.is_empty());
        let (c2, ov2) = l
            .add_claim("hearth", "crates/hearth-mcp/", Provider::Google, Some("ses-1".into()), "retry")
            .unwrap();
        assert_eq!(c1.id, c2.id, "idempotent for same session/repo/area");
        assert!(ov2.is_empty());
        assert_eq!(l.list_claims().len(), 1);

        // Narrower sub-area for the same session also does not self-conflict.
        let (_, ov3) = l
            .add_claim("hearth", "crates/hearth-mcp/src", Provider::Google, Some("ses-1".into()), "sub")
            .unwrap();
        assert!(ov3.is_empty());
        assert_eq!(l.list_claims().len(), 2);

        // Another session on the same area still warns.
        let (_, ov4) = l
            .add_claim("hearth", "crates/hearth-mcp/src", Provider::Anthropic, Some("ses-2".into()), "other")
            .unwrap();
        assert!(!ov4.is_empty());
    }
}
