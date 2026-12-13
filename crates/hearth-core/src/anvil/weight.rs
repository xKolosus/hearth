//! What a job costs the machine while it runs, and the kinds of job Anvil knows.

use serde::{Deserialize, Serialize};

/// How hard a job leans on the disk. Two heavy ones at once slow each other down far more than they add up to (a
/// read-only scan beside a build turned 2 minutes into 20), so Anvil never runs two side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskLoad {
    Light,
    Heavy,
}

impl DiskLoad {
    pub const ALL: [DiskLoad; 2] = [DiskLoad::Light, DiskLoad::Heavy];

    /// The one text form, used by hearth.db and the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            DiskLoad::Light => "light",
            DiskLoad::Heavy => "heavy",
        }
    }

    pub fn parse(s: &str) -> Option<DiskLoad> {
        Self::ALL.into_iter().find(|d| d.as_str() == s)
    }
}

/// A job's footprint: what it holds of the budget while it runs. `exclusive` jobs (timed benches) run alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Weight {
    pub cores: u32,
    pub ram_mb: u32,
    pub disk: DiskLoad,
    pub exclusive: bool,
}

impl Weight {
    pub const fn new(cores: u32, ram_mb: u32, disk: DiskLoad) -> Self {
        Self { cores, ram_mb, disk, exclusive: false }
    }

    /// A job that must have the machine to itself, such as a timed bench.
    pub const fn exclusive() -> Self {
        Self { cores: 0, ram_mb: 0, disk: DiskLoad::Heavy, exclusive: true }
    }

    pub fn is_disk_heavy(&self) -> bool {
        self.disk == DiskLoad::Heavy
    }
}

/// What a job is. The kind gives the weight Anvil assumes before it has learned the command's real one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Build,
    Test,
    Bench,
    Scan,
    Other,
}

impl JobKind {
    pub const ALL: [JobKind; 5] = [JobKind::Build, JobKind::Test, JobKind::Bench, JobKind::Scan, JobKind::Other];

    /// The one text form, used by hearth.db, the CLI and the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            JobKind::Build => "build",
            JobKind::Test => "test",
            JobKind::Bench => "bench",
            JobKind::Scan => "scan",
            JobKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<JobKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The weight assumed for a job of this kind until its command has been measured. Sized for this PC's budget
    /// (4 cores, 13 GB once the reserve is kept): a build or test takes every job core, a scan or other job one.
    pub fn default_weight(self) -> Weight {
        match self {
            JobKind::Build => Weight::new(4, 6 * 1024, DiskLoad::Heavy),
            JobKind::Test => Weight::new(4, 4 * 1024, DiskLoad::Heavy),
            JobKind::Bench => Weight::exclusive(),
            JobKind::Scan => Weight::new(1, 512, DiskLoad::Heavy),
            JobKind::Other => Weight::new(1, 1024, DiskLoad::Light),
        }
    }

    /// Timed benches always run alone, whatever was asked or learned.
    pub fn forces_exclusive(self) -> bool {
        self == JobKind::Bench
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_disk_loads_round_trip_through_their_one_text_form() {
        for k in JobKind::ALL {
            assert_eq!(JobKind::parse(k.as_str()), Some(k));
        }
        for d in DiskLoad::ALL {
            assert_eq!(DiskLoad::parse(d.as_str()), Some(d));
        }
        assert_eq!(JobKind::parse("Build"), None);
        assert_eq!(DiskLoad::parse(""), None);
    }

    #[test]
    fn only_benches_default_to_running_alone() {
        for k in JobKind::ALL {
            assert_eq!(k.default_weight().exclusive, k == JobKind::Bench, "{k:?}");
            assert_eq!(k.forces_exclusive(), k == JobKind::Bench);
        }
    }
}
