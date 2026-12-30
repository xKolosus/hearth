//! What can be set: every option of Settings by its key, read from the config and written back to it. The page is
//! built from these, a change is saved through them, and "back to the usual" is the same read on a fresh config.

use super::EFFORT_LEVELS;
use hearth_core::config::{ProviderConfig, MOST_WARM_SESSIONS};
use hearth_core::{split_effort, HearthConfig, Provider, TerminalPreference};

/// A section on the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Notifications,
    Assistants,
    Keys,
    Roles,
    Limits,
    Projects,
    Builds,
    Browser,
    Phones,
    Tools,
    About,
}

/// What an assistant has of its own to set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    On,
    Model,
    Effort,
    Ask,
    Program,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Zoom,
    TextSize,
    SidePanel,
    /// Windows' own entry, not in Hearth's file.
    StartUp,
    NewWith,
    EnterSends,
    ArchiveAfter,
    KeepAwake,
    /// How many Claude Code programs wait for the next message: the row is their number.
    WarmSessions,
    TellNeeds,
    TellFailed,
    TellFinished,
    Sound,
    Quiet,
    QuietStarts,
    QuietEnds,
    KeepCores,
    KeepMemory,
    Of(Provider, Part),
    KeysFolder,
    ReadLimits,
    KeepFree,
    /// A plan's own share, in place of the one for all.
    KeepFreeOf(Provider),
    ShowAs,
    ProjectFolders,
    CopiesFolder,
    BranchStart,
    /// In Anvil's own file.
    ShortFirst,
    LongMeans,
    NightStarts,
    NightEnds,
    CheckWebsites,
    Editor,
    Terminal,
    WezTerm,
    AndroidSdk,
    AndroidEmulators,
    /// Off until the person turns it on: `hearth phone` refuses a real phone.
    PhoneUsbAgents,
    PcName,
    CheckUpdates,
    LookEvery,
}

impl Key {
    /// Whether "Reset Every Setting" leaves it: it says where the person's own things are, or is not Hearth's to reset.
    pub fn is_theirs(self) -> bool {
        matches!(self, Key::KeysFolder | Key::ProjectFolders | Key::CopiesFolder | Key::AndroidSdk | Key::AndroidEmulators | Key::PcName | Key::StartUp)
    }
}

/// A setting's value as its control holds it.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    On(bool),
    /// The row of a list, or the side of a two-way switch.
    Pick(usize),
    Text(String),
}

impl Val {
    fn on(&self) -> bool {
        matches!(self, Val::On(true))
    }
    fn pick(&self) -> usize {
        if let Val::Pick(i) = self { *i } else { 0 }
    }
    fn text(self) -> String {
        if let Val::Text(t) = self { t.trim().to_string() } else { String::new() }
    }
}

/// Days a session stays in the lists.
pub const ARCHIVE_DAYS: [u32; 5] = [3, 7, 14, 30, 90];
/// The plans with a limit of their own to keep.
pub const PLANS: [Provider; 2] = [Provider::Anthropic, Provider::Google];
pub const KEEP_FREE: [u32; 7] = [0, 5, 10, 15, 20, 30, 50];
pub const LONG_MINUTES: [u32; 6] = [5, 10, 20, 30, 60, 120];
/// Seconds between two looks while the service is off: the window never looks more often than every 5.
pub const POLL_INTERVAL_SECS: [u32; 2] = [5, 10];
/// Half hours in a day.
pub const HALF_HOURS: usize = 48;

pub fn half_hour(i: usize) -> String {
    format!("{:02}:{:02}", i / 2, i % 2 * 30)
}

/// Cores and gigabytes that can be kept from jobs, as far as this PC has more than that.
const KEEP_CORES: [u32; 9] = [0, 1, 2, 3, 4, 6, 8, 12, 16];
const KEEP_GB: [u32; 9] = [1, 2, 3, 4, 6, 8, 12, 16, 32];

/// What there is to keep on this PC: cores, and gigabytes. At least one core and a gigabyte stay for the jobs.
pub fn keepable() -> [&'static [u32]; 2] {
    let pc = hearth_core::os::machine_totals();
    [some_of(&KEEP_CORES, pc.cores), some_of(&KEEP_GB, pc.ram_mb / 1024)]
}

fn some_of(steps: &[u32], all: u32) -> &[u32] {
    &steps[..steps.iter().filter(|&&n| n < all).count().max(1)]
}

/// Assistants a new session can always start with; none of them is the one used last.
pub const NEW_WITH: [Option<Provider>; 4] = [None, Some(Provider::Anthropic), Some(Provider::Google), Some(Provider::OpenCode)];

fn night(cfg: &HearthConfig) -> [usize; 2] {
    half_hours(&cfg.anvil_night_window, hearth_core::anvil::DEFAULT_NIGHT_WINDOW)
}

fn quiet(cfg: &HearthConfig) -> [usize; 2] {
    half_hours(&cfg.notices.quiet_hours, hearth_core::anvil::DEFAULT_NIGHT_WINDOW)
}

/// `window` with one end moved; `None` if it would end as it starts: that is no time at all, or all day.
fn moved(mut ends: [usize; 2], end: bool, to: usize) -> Option<String> {
    ends[usize::from(end)] = to;
    (ends[0] != ends[1]).then(|| format!("{}-{}", half_hour(ends[0]), half_hour(ends[1])))
}

/// The two ends of "22:00-08:00", each as the half hour it falls in.
fn half_hours(window: &str, or: &str) -> [usize; 2] {
    let ends = |window: &str| -> Option<[usize; 2]> {
        let (from, to) = window.split_once('-')?;
        let at = |t: &str| -> Option<usize> {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m) = (h.parse::<usize>().ok()?, m.parse::<usize>().ok()?);
            (h < 24 && m < 60).then_some(h * 2 + m / 30)
        };
        Some([at(from)?, at(to)?])
    };
    ends(window).or_else(|| ends(or)).unwrap_or([44, 16])
}

/// The nearest of `steps`, for a number set by hand in the file.
fn nearest(steps: &[u32], n: u32) -> usize {
    (0..steps.len()).min_by_key(|&i| steps[i].abs_diff(n)).unwrap_or(0)
}

/// The name in the file of a plan's own share.
fn plan(provider: Provider) -> &'static str {
    hearth_core::route::Route::of(provider).name()
}

/// What was typed, as it is kept; an error says why it cannot be.
pub fn checked(key: Key, val: Val) -> Result<Val, String> {
    match (key, val) {
        (Key::BranchStart, Val::Text(said)) => hearth_core::git::branch_prefix(&said).map(Val::Text),
        (Key::CopiesFolder, Val::Text(said)) => hearth_core::git::copies_folder(&said).map(Val::Text),
        (Key::AndroidSdk, Val::Text(said)) => hearth_core::phone_dev::sdk_folder(&said).map(Val::Text),
        (Key::AndroidEmulators, Val::Text(said)) => hearth_core::phone_dev::emulators_folder(&said).map(Val::Text),
        (_, val) => Ok(val),
    }
}

/// The effort new sessions of `provider` start with. An Antigravity model names its own level.
fn effort_of(cfg: &HearthConfig, provider: Provider) -> &str {
    let of = cfg.provider(provider);
    let named = split_effort(&of.default_model).filter(|_| provider == Provider::Google);
    named.map_or(of.default_effort.as_str(), |(_, level)| level)
}

fn slot(cfg: &mut HearthConfig, provider: Provider) -> &mut ProviderConfig {
    match provider {
        Provider::Google => &mut cfg.google,
        Provider::OpenCode => &mut cfg.opencode,
        _ => &mut cfg.anthropic,
    }
}

pub fn read(key: Key, cfg: &HearthConfig) -> Val {
    match key {
        Key::Zoom => Val::Pick(crate::theme::zoom_index(cfg.ui_zoom)),
        Key::TextSize => Val::Pick(crate::theme::PROSE_SIZES.iter().position(|s| *s >= crate::theme::clamp_prose(cfg.ui_text)).unwrap_or(1)),
        Key::SidePanel => Val::On(cfg.show_aux_pane_by_default),
        // Not in this file, see `RelayUiState::setting`.
        Key::StartUp | Key::ShortFirst => Val::On(false),
        Key::ArchiveAfter => Val::Pick(nearest(&ARCHIVE_DAYS, cfg.archive_after_days)),
        Key::NewWith => Val::Pick(NEW_WITH.iter().position(|p| *p == cfg.new_session_with).unwrap_or(0)),
        Key::EnterSends => Val::Pick(usize::from(cfg.ctrl_enter_sends)),
        Key::KeepAwake => Val::On(cfg.keep_awake),
        Key::WarmSessions => Val::Pick(cfg.warm_sessions_cap()),
        Key::TellNeeds => Val::On(cfg.notices.needs_you),
        Key::TellFailed => Val::On(cfg.notices.failed),
        Key::TellFinished => Val::On(cfg.notices.finished),
        Key::Sound => Val::On(cfg.notices.sound),
        Key::Quiet => Val::On(cfg.notices.quiet),
        Key::QuietStarts => Val::Pick(quiet(cfg)[0]),
        Key::QuietEnds => Val::Pick(quiet(cfg)[1]),
        Key::KeepCores => Val::Pick(nearest(keepable()[0], cfg.anvil_keep_cores)),
        Key::KeepMemory => Val::Pick(nearest(keepable()[1], cfg.anvil_keep_ram_mb / 1024)),
        Key::Of(provider, part) => {
            let of = cfg.provider(provider);
            match part {
                Part::On => Val::On(of.enabled),
                Part::Model => Val::Text(of.default_model.clone()),
                Part::Effort => Val::Pick(EFFORT_LEVELS.iter().position(|e| e.eq_ignore_ascii_case(effort_of(cfg, provider))).unwrap_or(2)),
                Part::Ask => Val::Pick(usize::from(of.skip_permissions_headless)),
                Part::Program => Val::Text(of.binary_path.clone()),
            }
        }
        Key::KeysFolder => Val::Text(cfg.keys_dir.clone().unwrap_or_default()),
        Key::ReadLimits => Val::On(cfg.auto_refresh_quota_on_startup),
        Key::KeepFree => Val::Pick(nearest(&KEEP_FREE, cfg.routes.default_floor_percent)),
        // The first is "as the others".
        Key::KeepFreeOf(provider) => Val::Pick(cfg.routes.floors.get(plan(provider)).map_or(0, |n| nearest(&KEEP_FREE, *n) + 1)),
        Key::ShowAs => Val::Pick(usize::from(cfg.show_used)),
        Key::CopiesFolder => Val::Text(cfg.copies_folder.clone()),
        Key::AndroidSdk => Val::Text(cfg.android_sdk.clone()),
        Key::AndroidEmulators => Val::Text(cfg.android_emulators.clone()),
        Key::PhoneUsbAgents => Val::On(cfg.phone_usb_for_agents),
        Key::BranchStart => Val::Text(cfg.branch_prefix.clone()),
        // The first is "found by itself".
        Key::Editor => Val::Pick(crate::open_with::EDITORS.iter().position(|(name, _)| *name == cfg.code_editor).map_or(0, |i| i + 1)),
        Key::ProjectFolders => Val::Text(cfg.code_roots.join("; ")),
        Key::LongMeans => Val::Pick(nearest(&LONG_MINUTES, cfg.anvil_long_exclusive_minutes)),
        Key::NightStarts => Val::Pick(night(cfg)[0]),
        Key::NightEnds => Val::Pick(night(cfg)[1]),
        Key::CheckWebsites => Val::On(cfg.check_websites),
        Key::Terminal => Val::Pick(cfg.terminal.as_index()),
        Key::WezTerm => Val::Text(cfg.wezterm_path.clone()),
        Key::PcName => Val::Text(cfg.machine.name.clone().unwrap_or_default()),
        Key::CheckUpdates => Val::On(cfg.check_updates),
        Key::LookEvery => Val::Pick(nearest(&POLL_INTERVAL_SECS, u32::try_from(cfg.poll_interval_secs).unwrap_or(u32::MAX))),
    }
}

pub fn write(key: Key, cfg: &mut HearthConfig, val: Val) {
    let some = |t: String| (!t.is_empty()).then_some(t);
    match key {
        Key::Zoom => cfg.ui_zoom = crate::theme::ZOOM_LEVELS.get(val.pick()).copied().unwrap_or(1.0),
        Key::TextSize => cfg.ui_text = crate::theme::PROSE_SIZES.get(val.pick()).copied().unwrap_or(crate::theme::TEXT_PROSE),
        Key::SidePanel => cfg.show_aux_pane_by_default = val.on(),
        Key::StartUp | Key::ShortFirst => {}
        Key::ArchiveAfter => cfg.archive_after_days = ARCHIVE_DAYS.get(val.pick()).copied().unwrap_or(7),
        Key::NewWith => cfg.new_session_with = NEW_WITH.get(val.pick()).copied().flatten(),
        Key::EnterSends => cfg.ctrl_enter_sends = val.pick() == 1,
        Key::KeepAwake => cfg.keep_awake = val.on(),
        Key::WarmSessions => cfg.warm_sessions = u8::try_from(val.pick()).unwrap_or(MOST_WARM_SESSIONS).min(MOST_WARM_SESSIONS),
        Key::TellNeeds => cfg.notices.needs_you = val.on(),
        Key::TellFailed => cfg.notices.failed = val.on(),
        Key::TellFinished => cfg.notices.finished = val.on(),
        Key::Sound => cfg.notices.sound = val.on(),
        Key::Quiet => cfg.notices.quiet = val.on(),
        Key::QuietStarts | Key::QuietEnds => {
            if let Some(hours) = moved(quiet(cfg), key == Key::QuietEnds, val.pick()) {
                cfg.notices.quiet_hours = hours;
            }
        }
        Key::KeepCores => cfg.anvil_keep_cores = keepable()[0].get(val.pick()).copied().unwrap_or(2),
        Key::KeepMemory => cfg.anvil_keep_ram_mb = keepable()[1].get(val.pick()).copied().unwrap_or(2) * 1024,
        Key::Of(provider, part) => {
            let of = slot(cfg, provider);
            match part {
                Part::On => of.enabled = val.on(),
                Part::Model => {
                    of.default_model = val.text();
                    if let Some((_, level)) = split_effort(&of.default_model).filter(|_| provider == Provider::Google) {
                        of.default_effort = level.to_string();
                    }
                }
                Part::Effort => of.default_effort = EFFORT_LEVELS.get(val.pick()).copied().unwrap_or("high").to_string(),
                Part::Ask => of.skip_permissions_headless = val.pick() == 1,
                // Blank: the program's usual name, found by itself.
                Part::Program => {
                    let said = val.text();
                    of.binary_path = if said.is_empty() { HearthConfig::default().provider(provider).binary_path.clone() } else { said };
                }
            }
        }
        Key::KeysFolder => cfg.keys_dir = some(val.text()),
        Key::ReadLimits => cfg.auto_refresh_quota_on_startup = val.on(),
        Key::KeepFree => cfg.routes.default_floor_percent = KEEP_FREE.get(val.pick()).copied().unwrap_or(15),
        Key::KeepFreeOf(provider) => {
            // Under any spelling of its name.
            let route = hearth_core::route::Route::of(provider);
            cfg.routes.floors.retain(|name, _| hearth_core::route::Route::parse(name) != Some(route));
            if let Some(share) = val.pick().checked_sub(1).and_then(|i| KEEP_FREE.get(i)) {
                cfg.routes.floors.insert(plan(provider).to_string(), *share);
            }
        }
        Key::ShowAs => cfg.show_used = val.pick() == 1,
        Key::CopiesFolder => cfg.copies_folder = val.text(),
        Key::AndroidSdk => cfg.android_sdk = val.text(),
        Key::AndroidEmulators => cfg.android_emulators = val.text(),
        Key::PhoneUsbAgents => cfg.phone_usb_for_agents = val.on(),
        Key::BranchStart => cfg.set_branch_prefix(val.text()),
        Key::Editor => {
            let name = val.pick().checked_sub(1).and_then(|i| crate::open_with::EDITORS.get(i)).map(|(name, _)| *name);
            cfg.code_editor = name.unwrap_or_default().to_string();
        }
        Key::ProjectFolders => cfg.code_roots = val.text().split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        Key::LongMeans => cfg.anvil_long_exclusive_minutes = LONG_MINUTES.get(val.pick()).copied().unwrap_or(20),
        Key::NightStarts | Key::NightEnds => {
            if let Some(hours) = moved(night(cfg), key == Key::NightEnds, val.pick()) {
                cfg.anvil_night_window = hours;
            }
        }
        Key::CheckWebsites => cfg.check_websites = val.on(),
        Key::Terminal => cfg.terminal = TerminalPreference::from_index(val.pick()),
        Key::WezTerm => cfg.wezterm_path = val.text(),
        Key::PcName => cfg.machine.name = some(val.text()),
        Key::CheckUpdates => cfg.check_updates = val.on(),
        Key::LookEvery => cfg.poll_interval_secs = POLL_INTERVAL_SECS.get(val.pick()).copied().unwrap_or(5).into(),
    }
}

/// What it is until somebody changes it.
pub fn usual(key: Key) -> Val {
    read(key, &HearthConfig::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_new_option_reads_back_what_was_written() {
        use Key::*;
        let mut cfg = HearthConfig::default();
        for (key, val) in [
            (NewWith, Val::Pick(1)),
            (EnterSends, Val::Pick(1)),
            (KeepAwake, Val::On(true)),
            (WarmSessions, Val::Pick(2)),
            (CheckUpdates, Val::On(true)),
            (TellNeeds, Val::On(false)),
            (TellFailed, Val::On(false)),
            (TellFinished, Val::On(false)),
            (Sound, Val::On(false)),
            (Quiet, Val::On(true)),
            (QuietStarts, Val::Pick(46)),
            (QuietEnds, Val::Pick(15)),
            (KeepCores, Val::Pick(0)),
            (KeepMemory, Val::Pick(0)),
            (TextSize, Val::Pick(3)),
            (ArchiveAfter, Val::Pick(3)),
            (KeepFreeOf(Provider::Google), Val::Pick(6)),
            (KeepFreeOf(Provider::Anthropic), Val::Pick(1)),
            (ShowAs, Val::Pick(1)),
            (CopiesFolder, Val::Text("D:\\copies".into())),
            (AndroidSdk, Val::Text("D:\\sdk".into())),
            (AndroidEmulators, Val::Text("D:\\phones".into())),
            (PhoneUsbAgents, Val::On(true)),
            (BranchStart, Val::Text("cosmin/".into())),
            (Editor, Val::Pick(3)),
        ] {
            assert_ne!(read(key, &cfg), val, "{key:?} is something else until then");
            write(key, &mut cfg, val.clone());
            assert_eq!(read(key, &cfg), val, "{key:?}");
        }
        use hearth_core::route::Route;
        assert_eq!((cfg.ui_text, cfg.archive_after_days, cfg.code_editor.as_str()), (19.0, 30, "Zed"));
        assert_eq!([Route::Agy, Route::ClaudePlan, Route::Groq].map(|r| cfg.routes.floor_percent(r)), [30, 0, 15]);
        assert!(cfg.routes.validate().is_ok());
        write(KeepFreeOf(Provider::Google), &mut cfg, Val::Pick(0));
        assert_eq!(cfg.routes.floor_percent(Route::Agy), 15, "as the others again");
        assert_eq!(cfg.notices.quiet_hours, "23:00-07:30");
        assert_eq!((cfg.anvil_keep_cores, cfg.anvil_keep_ram_mb), (0, 1024));
        assert_eq!(cfg.anvil_night_window, HearthConfig::default().anvil_night_window, "the night of the jobs is its own");
        // Quiet from half past seven to half past seven would be all day: not taken.
        write(QuietStarts, &mut cfg, Val::Pick(15));
        assert_eq!(cfg.notices.quiet_hours, "23:00-07:30");
    }

    #[test]
    fn no_more_than_two_claudes_are_kept_ready() {
        let mut cfg = HearthConfig { warm_sessions: 9, ..HearthConfig::default() };
        assert_eq!(read(Key::WarmSessions, &cfg), Val::Pick(2), "a number set by hand shows as what it does");
        for (row, kept) in [(0, 0), (1, 1), (2, 2), (9, 2), (999, 2)] {
            write(Key::WarmSessions, &mut cfg, Val::Pick(row));
            assert_eq!((cfg.warm_sessions, cfg.warm_sessions_cap()), (kept, usize::from(kept)));
        }
    }

    #[test]
    fn what_can_be_kept_leaves_the_jobs_something() {
        assert_eq!(some_of(&KEEP_CORES, 6), [0, 1, 2, 3, 4]);
        assert_eq!(some_of(&KEEP_GB, 16), [1, 2, 3, 4, 6, 8, 12]);
        assert_eq!(some_of(&KEEP_CORES, 1), [0]);
        assert_eq!(some_of(&KEEP_GB, 1), [1], "a list is never empty");
    }
}
