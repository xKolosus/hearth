use crate::model::{BuildLock, Claim, ClaimOverlap, LedgerRun, Provider, QuotaBucket};
use crate::paths::HearthPaths;
use chrono::Utc;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

/// Persistent Hearth state stored under `~/.hearth/`:
/// - `runs.jsonl`: append-only ledger of runs triggered through Relay
/// - `claims.json`: active area claims across repos/providers
/// - `build-lock.json`: machine-wide build lock protecting 6 cores / 16 GB RAM
/// - `quota-cache.json`: cached quota buckets from `agy usage --json`
#[derive(Debug, Clone)]
pub struct Ledger {
    paths: HearthPaths,
}

impl Ledger {
    pub fn new(paths: HearthPaths) -> Self {
        Self { paths }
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
        let path = self.paths.runs_ledger_path();
        let Ok(file) = fs::File::open(path) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(run) = serde_json::from_str::<LedgerRun>(trimmed) {
                out.push(run);
            }
        }
        out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        out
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
        let mut claims = self.list_claims();
        let id = format!("clm-{}", Utc::now().timestamp_millis() % 1_000_000);
        let claim = Claim {
            id,
            repo: repo.trim().to_string(),
            area: normalize_area(area),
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

    pub fn remove_claim(&self, id_or_prefix: &str) -> Result<bool, String> {
        self.ensure_dir()?;
        let mut claims = self.list_claims();
        let before = claims.len();
        claims.retain(|c| c.id != id_or_prefix && !c.id.starts_with(id_or_prefix));
        let removed = claims.len() < before;
        if removed {
            write_json_atomic(&self.paths.claims_path(), &claims)?;
        }
        Ok(removed)
    }

    pub fn clear_repo_claims(&self, repo: &str) -> Result<usize, String> {
        self.ensure_dir()?;
        let mut claims = self.list_claims();
        let before = claims.len();
        claims.retain(|c| !c.repo.eq_ignore_ascii_case(repo));
        let removed = before - claims.len();
        if removed > 0 {
            write_json_atomic(&self.paths.claims_path(), &claims)?;
        }
        Ok(removed)
    }

    pub fn read_build_lock(&self) -> Option<BuildLock> {
        let path = self.paths.build_lock_path();
        let text = fs::read_to_string(&path).ok()?;
        let lock: BuildLock = serde_json::from_str(&text).ok()?;
        // Auto-expire locks whose holder PID is no longer alive (except manual pid 0 locks)
        if lock.pid > 0 && !is_pid_alive(lock.pid) {
            let _ = fs::remove_file(&path);
            return None;
        }
        Some(lock)
    }

    pub fn acquire_build_lock(
        &self,
        holder: &str,
        provider: Option<Provider>,
        repo: &str,
        command: &str,
        pid: u32,
    ) -> Result<BuildLock, BuildLock> {
        if let Some(existing) = self.read_build_lock() {
            return Err(existing);
        }
        let lock = BuildLock {
            holder: holder.to_string(),
            provider,
            repo: repo.to_string(),
            command: command.to_string(),
            pid,
            acquired_at: Utc::now(),
        };
        let _ = self.ensure_dir();
        let _ = write_json_atomic(&self.paths.build_lock_path(), &lock);
        Ok(lock)
    }

    pub fn release_build_lock(&self) -> Result<bool, String> {
        let path = self.paths.build_lock_path();
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn read_cached_quota(&self) -> Vec<QuotaBucket> {
        let path = self.paths.quota_cache_path();
        let Ok(text) = fs::read_to_string(path) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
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

fn write_json_atomic<T: serde::Serialize + ?Sized>(path: &Path, val: &T) -> Result<(), String> {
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
