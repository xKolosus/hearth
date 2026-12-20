//! The machine's cores and memory, read straight from the kernel (no process started, no crate).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineTotals {
    pub cores: u32,
    pub ram_mb: u32,
}

/// Logical cores and physical RAM. Falls back to 4 cores and 8 GB if the system will not say.
pub fn machine_totals() -> MachineTotals {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get() as u32);
    let ram_mb = memory_mb().map_or(8 * 1024, |(_, total)| total);
    MachineTotals { cores, ram_mb }
}

/// Physical RAM free right now, if the system says.
pub fn free_ram_mb() -> Option<u32> {
    memory_mb().map(|(free, _)| free)
}

/// The computer's name as the system reports it (no process started), if any.
pub fn computer_name() -> Option<String> {
    let from_env = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok();
    from_env
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The operating system family ("windows", "linux", "macos") and, when the kernel says, its version.
pub fn os_info() -> (&'static str, Option<String>) {
    (std::env::consts::OS, os_version())
}

#[cfg(windows)]
fn os_version() -> Option<String> {
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut v = OsVersionInfo { size: std::mem::size_of::<OsVersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    // SAFETY: the struct is laid out as OSVERSIONINFOW and its size field is set, as the call requires.
    if unsafe { RtlGetVersion(&mut v) } != 0 {
        return None;
    }
    Some(format!("{}.{}.{}", v.major, v.minor, v.build))
}

#[cfg(not(windows))]
fn os_version() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    let line = text.lines().find(|l| l.starts_with("PRETTY_NAME="))?;
    Some(line.trim_start_matches("PRETTY_NAME=").trim_matches('"').to_string())
}

#[cfg(windows)]
fn memory_mb() -> Option<(u32, u32)> {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut m = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    // SAFETY: the struct is laid out as MEMORYSTATUSEX and its length field is set, as the call requires.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return None;
    }
    const MB: u64 = 1024 * 1024;
    Some(((m.avail_phys / MB) as u32, (m.total_phys / MB) as u32))
}

#[cfg(not(windows))]
fn memory_mb() -> Option<(u32, u32)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| -> Option<u32> {
        let line = text.lines().find(|l| l.starts_with(name))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some((kb / 1024) as u32)
    };
    Some((field("MemAvailable:")?, field("MemTotal:")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_machine_reports_cores_and_plausible_memory() {
        let t = machine_totals();
        assert!(t.cores >= 1);
        assert!(t.ram_mb >= 256);
        if let Some(free) = free_ram_mb() {
            assert!(free <= t.ram_mb);
        }
    }
}
