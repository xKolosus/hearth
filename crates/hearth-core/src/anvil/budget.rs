//! What the machine lends to jobs, and whether one more job fits beside the ones already running.

use super::weight::Weight;

/// Cores left, unless the settings say otherwise, for the desktop, the editors and the AI sessions themselves.
pub const RESERVE_CORES: u32 = 2;
/// RAM left free, unless the settings say otherwise.
pub const RESERVE_RAM_MB: u32 = 2 * 1024;

/// The most jobs that run at once. Jobs use under half the cores they ask for, so counting those left the PC idle while
/// others waited; a few at a time, held back by memory and the disk, replays a week with shorter waits.
pub const MOST_JOBS: u32 = 3;

/// The share of the machine jobs may use: its totals less the reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Budget {
    pub cores: u32,
    pub ram_mb: u32,
}

impl Budget {
    /// The budget of a machine with these totals and the usual reserve.
    pub fn for_machine(total_cores: u32, total_ram_mb: u32) -> Self {
        Self::keeping(RESERVE_CORES, RESERVE_RAM_MB, total_cores, total_ram_mb)
    }

    /// The budget of a machine that keeps `cores` and `ram_mb` for the person. Never below one core and 512
    /// MB, so a tiny machine still runs one job at a time.
    pub fn keeping(cores: u32, ram_mb: u32, total_cores: u32, total_ram_mb: u32) -> Self {
        Self {
            cores: total_cores.saturating_sub(cores).max(1),
            ram_mb: total_ram_mb.saturating_sub(ram_mb).max(512),
        }
    }

    /// How many jobs may run at once: [`MOST_JOBS`], or fewer on a PC that lends fewer cores than that.
    pub fn jobs(&self) -> u32 {
        self.cores.clamp(1, MOST_JOBS)
    }

    /// A weight cut down to what this budget can ever give, so a job asking for more than the machine still runs
    /// (alone) instead of waiting forever.
    pub fn clamp(&self, w: Weight) -> Weight {
        Weight { cores: w.cores.min(self.cores), ram_mb: w.ram_mb.min(self.ram_mb), ..w }
    }

    /// Memory as people read it, in GB: "2", never "2.0", and "2.5". The word "GB" is the caller's.
    pub fn gb_text(mb: u32) -> String {
        let said = format!("{:.1}", f64::from(mb) / 1024.0);
        said.strip_suffix(".0").map_or_else(|| said.clone(), str::to_string)
    }
}

/// What the running jobs hold together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Load {
    pub cores: u32,
    pub ram_mb: u32,
    pub disk_heavy: u32,
    pub exclusive: bool,
    pub running: u32,
}

impl Load {
    pub fn of<'a>(weights: impl IntoIterator<Item = &'a Weight>) -> Self {
        let mut load = Load::default();
        for w in weights {
            load.add(w);
        }
        load
    }

    pub fn add(&mut self, w: &Weight) {
        self.cores += w.cores;
        self.ram_mb += w.ram_mb;
        self.disk_heavy += u32::from(w.is_disk_heavy());
        self.exclusive |= w.exclusive;
        self.running += 1;
    }

    /// Whether a job of weight `w` may start now beside this load. A job always starts on an idle machine; an
    /// exclusive one only then; never beside an exclusive one, never two disk-heavy ones, and never past the number of jobs or
    /// the memory of the budget.
    pub fn admits(&self, w: &Weight, budget: &Budget) -> bool {
        if self.running == 0 {
            return true;
        }
        self.has_place(w, budget) && !(w.is_disk_heavy() && self.disk_heavy > 0)
    }

    /// The same, whatever the disk does.
    pub fn has_place(&self, w: &Weight, budget: &Budget) -> bool {
        !self.exclusive && !w.exclusive && self.running < budget.jobs() && self.ram_mb + w.ram_mb <= budget.ram_mb
    }
}

#[cfg(test)]
mod tests {
    use super::super::weight::DiskLoad;
    use super::*;

    const PC: Budget = Budget { cores: 4, ram_mb: 14 * 1024 };

    #[test]
    fn this_pc_keeps_two_cores_and_two_gigabytes_spare() {
        assert_eq!(Budget::for_machine(6, 16 * 1024), PC);
        assert_eq!(Budget::for_machine(1, 1024), Budget { cores: 1, ram_mb: 512 });
    }

    #[test]
    fn whole_gigabytes_are_said_without_a_fraction() {
        assert_eq!([0, 2 * 1024, 2560, 2253, 13 * 1024 + 512].map(Budget::gb_text), ["0", "2", "2.5", "2.2", "13.5"]);
    }

    #[test]
    fn an_idle_machine_takes_any_job_even_an_oversized_one() {
        let huge = Weight::new(64, 64 * 1024, DiskLoad::Heavy);
        assert!(Load::default().admits(&huge, &PC));
        assert!(Load::default().admits(&Weight::exclusive(), &PC));
        assert_eq!(PC.clamp(huge), Weight::new(4, 14 * 1024, DiskLoad::Heavy));
    }

    #[test]
    fn light_jobs_share_the_machine_until_the_budget_is_spent() {
        let light = Weight::new(1, 1024, DiskLoad::Light);
        let mut load = Load::default();
        for _ in 0..3 {
            assert!(load.admits(&light, &PC));
            load.add(&light);
        }
        assert!(!load.admits(&light, &PC), "a fourth job waits");
        let all_cores = Weight::new(4, 1024, DiskLoad::Light);
        assert!(Load::of([&all_cores, &light]).admits(&all_cores, &PC), "the cores asked for are not added up");
        let small = Budget { cores: 1, ram_mb: 4096 };
        assert!(!Load::of([&light]).admits(&light, &small), "a PC that lends one core runs one job at a time");
        let fills = Weight::new(1, 13 * 1024, DiskLoad::Light);
        assert!(Load::of([&light]).admits(&fills, &PC), "exactly the budget fits");
        let fat = Weight::new(1, 13 * 1024 + 512, DiskLoad::Light);
        assert!(!Load::of([&light]).admits(&fat, &PC), "RAM over budget");
    }

    #[test]
    fn never_two_disk_heavy_jobs_at_once() {
        let scan = Weight::new(1, 512, DiskLoad::Heavy);
        let load = Load::of([&scan]);
        assert!(!load.admits(&scan, &PC));
        assert!(load.admits(&Weight::new(1, 512, DiskLoad::Light), &PC));
    }

    #[test]
    fn an_exclusive_job_runs_alone_both_ways() {
        let light = Weight::new(1, 256, DiskLoad::Light);
        assert!(!Load::of([&light]).admits(&Weight::exclusive(), &PC));
        assert!(!Load::of([&Weight::exclusive()]).admits(&light, &PC));
    }
}
