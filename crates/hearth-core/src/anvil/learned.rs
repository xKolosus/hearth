//! Weights learned from real runs: an exponential moving average of each command's peak RAM, CPU, disk traffic and
//! length, keyed by repo and command.

use super::weight::{DiskLoad, JobKind, Weight};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Weight of the newest run in the average.
pub const EMA_ALPHA: f64 = 0.3;
/// Runs measured before the learned weight replaces the kind's default.
pub const MIN_SAMPLES: u32 = 2;
/// Disk traffic per run above which a command counts as disk-heavy.
pub const HEAVY_DISK_MB: f64 = 512.0;
/// Headroom on learned RAM: peaks vary from run to run.
pub const RAM_HEADROOM: f64 = 1.15;
/// Tokens of the command kept in its key.
const KEY_TOKENS: usize = 6;

/// One run's measurement.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub peak_cores: f64,
    pub peak_ram_mb: f64,
    pub disk_mb: f64,
    pub secs: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearnedWeight {
    pub cmd_key: String,
    pub avg_cores: f64,
    pub avg_ram_mb: f64,
    pub avg_disk_mb: f64,
    pub avg_secs: f64,
    pub samples: u32,
    pub updated_at: DateTime<Utc>,
}

impl LearnedWeight {
    pub fn first(cmd_key: &str, u: Usage, now: DateTime<Utc>) -> Self {
        Self {
            cmd_key: cmd_key.to_string(),
            avg_cores: u.peak_cores,
            avg_ram_mb: u.peak_ram_mb,
            avg_disk_mb: u.disk_mb,
            avg_secs: u.secs,
            samples: 1,
            updated_at: now,
        }
    }

    /// Folds one more run into the averages.
    pub fn observe(&mut self, u: Usage, now: DateTime<Utc>) {
        let ema = |avg: f64, x: f64| avg + EMA_ALPHA * (x - avg);
        self.avg_cores = ema(self.avg_cores, u.peak_cores);
        self.avg_ram_mb = ema(self.avg_ram_mb, u.peak_ram_mb);
        self.avg_disk_mb = ema(self.avg_disk_mb, u.disk_mb);
        self.avg_secs = ema(self.avg_secs, u.secs);
        self.samples = self.samples.saturating_add(1);
        self.updated_at = now;
    }

    pub fn is_trusted(&self) -> bool {
        self.samples >= MIN_SAMPLES
    }

    /// The weight these averages call for: whole cores rounded up, RAM with headroom, disk class by traffic.
    pub fn weight(&self) -> Weight {
        let disk = if self.avg_disk_mb > HEAVY_DISK_MB { DiskLoad::Heavy } else { DiskLoad::Light };
        Weight::new(
            self.avg_cores.ceil().max(1.0) as u32,
            (self.avg_ram_mb * RAM_HEADROOM).ceil().max(1.0) as u32,
            disk,
        )
    }

    pub fn expected_secs(&self) -> u32 {
        self.avg_secs.round().max(0.0) as u32
    }
}

/// The key a command's measurements are kept under: the repo, the program's name and its first words, without
/// paths or `key=value` settings, so `cargo test -p hp-3d` in one checkout matches the next run.
pub fn cmd_key(repo: &str, command: &str) -> String {
    let mut tokens = command.split_whitespace();
    let program = tokens.next().map(program_name).unwrap_or_default();
    let rest: Vec<&str> = tokens
        .take_while(|t| *t != "--")
        .filter(|t| !t.contains(['/', '\\', '=']))
        .take(KEY_TOKENS - 1)
        .collect();
    let mut key = format!("{}:{}", repo.trim().to_ascii_lowercase(), program);
    for t in rest {
        key.push(' ');
        key.push_str(t);
    }
    key
}

fn program_name(token: &str) -> String {
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token).to_ascii_lowercase();
    base.strip_suffix(".exe").map(str::to_string).unwrap_or(base)
}

/// The weight a job runs with: the caller's if given, else the learned one once trusted, else the kind's default.
/// A bench runs alone whatever the source says.
pub fn resolve_weight(explicit: Option<Weight>, learned: Option<&LearnedWeight>, kind: JobKind) -> Weight {
    let mut w = explicit
        .or_else(|| learned.filter(|l| l.is_trusted()).map(LearnedWeight::weight))
        .unwrap_or_else(|| kind.default_weight());
    if kind.forces_exclusive() {
        w.exclusive = true;
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 13, 18, 0, 0).unwrap()
    }

    fn usage(cores: f64, ram: f64, disk: f64, secs: f64) -> Usage {
        Usage { peak_cores: cores, peak_ram_mb: ram, disk_mb: disk, secs }
    }

    #[test]
    fn the_key_ignores_paths_settings_and_the_exe_suffix() {
        assert_eq!(cmd_key("Hyperpane", "cargo test -p hp-3d"), "hyperpane:cargo test -p hp-3d");
        assert_eq!(
            cmd_key("hyperpane", r"D:\tools\cargo\bin\cargo.exe test -p hp-3d --target-dir=D:\t"),
            "hyperpane:cargo test -p hp-3d"
        );
        assert_eq!(cmd_key("p", "cargo test -- --nocapture slow"), "p:cargo test");
        assert_eq!(cmd_key("p", "a b c d e f g h"), "p:a b c d e f");
        assert_eq!(cmd_key("p", ""), "p:");
    }

    #[test]
    fn the_average_moves_a_third_of_the_way_toward_each_new_run() {
        let mut l = LearnedWeight::first("k", usage(2.0, 1000.0, 100.0, 60.0), t());
        l.observe(usage(4.0, 2000.0, 1100.0, 160.0), t());
        assert_eq!(l.samples, 2);
        assert!((l.avg_cores - 2.6).abs() < 1e-9);
        assert!((l.avg_ram_mb - 1300.0).abs() < 1e-9);
        assert!((l.avg_disk_mb - 400.0).abs() < 1e-9);
        assert!((l.avg_secs - 90.0).abs() < 1e-9);
        assert_eq!(l.expected_secs(), 90);
        assert_eq!(l.weight(), Weight::new(3, 1495, DiskLoad::Light));
        l.observe(usage(3.0, 1300.0, 2000.0, 90.0), t());
        assert_eq!(l.weight().disk, DiskLoad::Heavy);
    }

    #[test]
    fn learned_weights_count_only_once_trusted_and_never_unpin_a_bench() {
        let one = LearnedWeight::first("k", usage(1.0, 300.0, 0.0, 5.0), t());
        assert_eq!(resolve_weight(None, Some(&one), JobKind::Build), JobKind::Build.default_weight());
        let mut two = one.clone();
        two.observe(usage(1.0, 300.0, 0.0, 5.0), t());
        assert_eq!(resolve_weight(None, Some(&two), JobKind::Build), Weight::new(1, 345, DiskLoad::Light));
        let asked = Weight::new(2, 2048, DiskLoad::Heavy);
        assert_eq!(resolve_weight(Some(asked), Some(&two), JobKind::Build), asked);
        assert!(resolve_weight(Some(asked), Some(&two), JobKind::Bench).exclusive);
        assert!(resolve_weight(None, Some(&two), JobKind::Bench).exclusive);
    }
}
