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
/// Runs measured before a job is held to what it used, though it asked for more.
pub const MIN_SAMPLES_TO_TRIM: u32 = 3;
/// Headroom on what a job that asked for more is held to: it may know something the last runs did not show.
pub const TRIM_HEADROOM: f64 = 1.3;
/// Programs that run whatever file they are given: with no other word in the key, it stands for many different jobs.
const RUNNERS: [&str; 9] = ["bash", "sh", "cmd", "powershell", "pwsh", "python", "python3", "py", "node"];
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

    /// `asked`, held to what this command really uses once enough runs were measured. Agents ask for several times the
    /// cores and the memory their jobs use, and what is asked for and not used keeps other jobs waiting. It never gets
    /// more than it asked for; a job that runs alone stays so, and so does the disk, which was asked for with a reason.
    pub fn trim(&self, asked: Weight) -> Weight {
        if asked.exclusive || self.samples < MIN_SAMPLES_TO_TRIM || self.is_of_many_jobs() {
            return asked;
        }
        let used = |avg: f64, unit: f64| (avg * unit).ceil().max(1.0) as u32;
        Weight {
            cores: asked.cores.min(used(self.avg_cores, 1.0)),
            ram_mb: asked.ram_mb.min(used(self.avg_ram_mb, TRIM_HEADROOM)),
            ..asked
        }
    }

    /// Whether the key names only a program that runs anything, as in `hearth:bash` or `hearth:bash -c`.
    fn is_of_many_jobs(&self) -> bool {
        let mut words = self.cmd_key.split_once(':').map_or("", |(_, command)| command).split(' ');
        words.next().is_some_and(|program| RUNNERS.contains(&program)) && words.next().is_none_or(|w| w.starts_with('-'))
    }

    pub fn expected_secs(&self) -> u32 {
        self.avg_secs.round().max(0.0) as u32
    }
}

/// The key a command's measurements are kept under: the repo, the program's name and its first words, without
/// paths or `key=value` settings, so `cargo test -p hp-3d` in one checkout matches the next run. A program that runs a
/// file (`bash check.sh`) has that file's name in its key: each script is a job of its own.
pub fn cmd_key(repo: &str, command: &str) -> String {
    let (program, rest) = split_program(command);
    let program = program_name(program);
    let script = RUNNERS.contains(&program.as_str()).then(|| rest.split_whitespace().find(|t| is_script(t))).flatten();
    let program = script.map_or(program.clone(), |s| format!("{program} {}", program_name(s)));
    let rest: Vec<&str> = rest
        .split_whitespace()
        .take_while(|t| *t != "--")
        .filter(|t| Some(*t) != script)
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

/// The program and what follows it. Its path may hold spaces (`C:/Program Files/Git/bin/bash.exe a.sh`): then it ends
/// with its `.exe`.
fn split_program(command: &str) -> (&str, &str) {
    let command = command.trim_start();
    let first = command.find(char::is_whitespace).unwrap_or(command.len());
    let is_exe = |s: &str| s.trim_end_matches('"').to_ascii_lowercase().ends_with(".exe");
    let end = if command[..first].contains(['/', '\\', ':']) && !is_exe(&command[..first]) {
        let ends = command.char_indices().filter(|(_, c)| c.is_whitespace()).map(|(i, _)| i).chain([command.len()]);
        ends.into_iter().find(|&i| is_exe(&command[..i])).unwrap_or(first)
    } else {
        first
    };
    (&command[..end], &command[end..])
}

fn is_script(token: &str) -> bool {
    let token = token.trim_matches('"').to_ascii_lowercase();
    [".sh", ".ps1", ".py", ".js", ".mjs", ".cmd", ".bat"].iter().any(|end| token.ends_with(end))
}

fn program_name(token: &str) -> String {
    let token = token.trim_matches('"');
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token).to_ascii_lowercase();
    base.strip_suffix(".exe").map(str::to_string).unwrap_or(base)
}

/// The weight a job runs with: the caller's if given ([`LearnedWeight::trim`]med to what the command uses), else the learned one once trusted, else the kind's default.
/// A bench runs alone whatever the source says.
pub fn resolve_weight(explicit: Option<Weight>, learned: Option<&LearnedWeight>, kind: JobKind) -> Weight {
    let mut w = explicit
        .map(|asked| learned.map_or(asked, |l| l.trim(asked)))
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
    fn each_script_is_a_job_of_its_own_also_when_its_runner_lies_under_program_files() {
        let bash = "C:/Program Files/Git/bin/bash.exe";
        assert_eq!(cmd_key("p", &format!("{bash} D:/x/check.sh -l fast")), "p:bash check.sh -l fast");
        assert_ne!(cmd_key("p", &format!("{bash} D:/x/a.sh")), cmd_key("p", &format!("{bash} D:/x/b.sh")));
        assert_eq!(cmd_key("p", "\"C:\\Program Files\\Git\\bin\\bash.exe\" x\\a.sh"), "p:bash a.sh");
        assert_eq!(cmd_key("p", "python tools/run.py 3"), "p:python run.py 3");
        assert_eq!(cmd_key("p", "bash a.sh 5"), "p:bash a.sh 5");
        // With no script to tell them apart it stays a key of many jobs, which trims nothing.
        assert_eq!(cmd_key("p", &format!("{bash} -c")), "p:bash -c");
        assert_eq!(cmd_key("p", "D:/my tools/go fast"), "p:my fast");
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
    fn a_job_that_asks_for_far_more_than_it_uses_is_held_to_what_it_uses() {
        let measured = |key: &str, runs: u32| {
            let mut l = LearnedWeight::first(key, usage(1.2, 1000.0, 900.0, 60.0), t());
            (1..runs).for_each(|_| l.observe(usage(1.2, 1000.0, 900.0, 60.0), t()));
            l
        };
        let asked = Weight::new(4, 6000, DiskLoad::Light);
        let of = |asked, l: &LearnedWeight| resolve_weight(Some(asked), Some(l), JobKind::Test);
        assert_eq!(of(asked, &measured("p:cargo test", 3)), Weight::new(2, 1300, DiskLoad::Light));
        assert_eq!(of(asked, &measured("p:cargo test", 2)), asked, "two runs are too few to overrule who asks");
        let little = Weight::new(1, 500, DiskLoad::Heavy);
        assert_eq!(of(little, &measured("p:cargo test", 9)), little, "never more than it asked for");
        assert_eq!(of(Weight::exclusive(), &measured("p:cargo test", 9)), Weight::exclusive());
        // `bash a.sh` and `bash b.sh` share a key, so its figures say nothing of this job.
        assert_eq!(of(asked, &measured("p:bash", 9)), asked);
        assert_eq!(of(asked, &measured("p:bash all.sh 30", 3)).cores, 2);
        assert_eq!(of(asked, &measured("p:bash -c", 9)), asked);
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
