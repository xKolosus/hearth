//! What can be set: every option of Settings by its key, read from the config and written back to it. The page is
//! built from these, a change is saved through them, and "back to the usual" is the same read on a fresh config.

use super::{EFFORT_LEVELS, POLL_INTERVAL_SECS};
use hearth_core::config::ProviderConfig;
use hearth_core::{DefaultView, HearthConfig, Provider, TerminalPreference};

/// A section on the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    #[allow(dead_code)]
    Notifications,
    Assistants,
    Keys,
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
    OpenOn,
    SidePanel,
    Of(Provider, Part),
    KeysFolder,
    ReadLimits,
    KeepFree,
    ProjectFolders,
    LongMeans,
    NightStarts,
    NightEnds,
    CheckWebsites,
    Terminal,
    WezTerm,
    PcName,
    LookEvery,
}

impl Key {
    /// Whether "Reset Every Setting" leaves it: it says where the person's own things are.
    pub fn is_theirs(self) -> bool {
        matches!(self, Key::KeysFolder | Key::ProjectFolders | Key::PcName)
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

pub const KEEP_FREE: [u32; 7] = [0, 5, 10, 15, 20, 30, 50];
pub const LONG_MINUTES: [u32; 6] = [5, 10, 20, 30, 60, 120];
/// Half hours in a day.
pub const HALF_HOURS: usize = 48;

pub fn half_hour(i: usize) -> String {
    format!("{:02}:{:02}", i / 2, i % 2 * 30)
}

/// The night's two ends, each as the half hour it falls in.
fn night(cfg: &HearthConfig) -> [usize; 2] {
    let ends = |window: &str| -> Option<[usize; 2]> {
        let (from, to) = window.split_once('-')?;
        let at = |t: &str| -> Option<usize> {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m) = (h.parse::<usize>().ok()?, m.parse::<usize>().ok()?);
            (h < 24 && m < 60).then_some(h * 2 + m / 30)
        };
        Some([at(from)?, at(to)?])
    };
    ends(&cfg.anvil_night_window).or_else(|| ends(hearth_core::anvil::DEFAULT_NIGHT_WINDOW)).unwrap_or([44, 16])
}

/// The nearest of `steps`, for a number set by hand in the file.
fn nearest(steps: &[u32], n: u32) -> usize {
    (0..steps.len()).min_by_key(|&i| steps[i].abs_diff(n)).unwrap_or(0)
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
        Key::OpenOn => Val::Pick(cfg.default_view.as_index()),
        Key::SidePanel => Val::On(cfg.show_aux_pane_by_default),
        Key::Of(provider, part) => {
            let of = cfg.provider(provider);
            match part {
                Part::On => Val::On(of.enabled),
                Part::Model => Val::Text(of.default_model.clone()),
                Part::Effort => Val::Pick(EFFORT_LEVELS.iter().position(|e| e.eq_ignore_ascii_case(&of.default_effort)).unwrap_or(2)),
                Part::Ask => Val::Pick(usize::from(of.skip_permissions_headless)),
                Part::Program => Val::Text(of.binary_path.clone()),
            }
        }
        Key::KeysFolder => Val::Text(cfg.keys_dir.clone().unwrap_or_default()),
        Key::ReadLimits => Val::On(cfg.auto_refresh_quota_on_startup),
        Key::KeepFree => Val::Pick(nearest(&KEEP_FREE, cfg.routes.default_floor_percent)),
        Key::ProjectFolders => Val::Text(cfg.code_roots.join("; ")),
        Key::LongMeans => Val::Pick(nearest(&LONG_MINUTES, cfg.anvil_long_exclusive_minutes)),
        Key::NightStarts => Val::Pick(night(cfg)[0]),
        Key::NightEnds => Val::Pick(night(cfg)[1]),
        Key::CheckWebsites => Val::On(cfg.check_websites),
        Key::Terminal => Val::Pick(cfg.terminal.as_index()),
        Key::WezTerm => Val::Text(cfg.wezterm_path.clone()),
        Key::PcName => Val::Text(cfg.machine.name.clone().unwrap_or_default()),
        Key::LookEvery => Val::Pick(POLL_INTERVAL_SECS.iter().position(|&s| s == cfg.poll_interval_secs).unwrap_or(1)),
    }
}

pub fn write(key: Key, cfg: &mut HearthConfig, val: Val) {
    let some = |t: String| (!t.is_empty()).then_some(t);
    match key {
        Key::Zoom => cfg.ui_zoom = crate::theme::ZOOM_LEVELS.get(val.pick()).copied().unwrap_or(1.0),
        Key::OpenOn => cfg.default_view = DefaultView::from_index(val.pick()),
        Key::SidePanel => cfg.show_aux_pane_by_default = val.on(),
        Key::Of(provider, part) => {
            let of = slot(cfg, provider);
            match part {
                Part::On => of.enabled = val.on(),
                Part::Model => of.default_model = val.text(),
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
        Key::ProjectFolders => cfg.code_roots = val.text().split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect(),
        Key::LongMeans => cfg.anvil_long_exclusive_minutes = LONG_MINUTES.get(val.pick()).copied().unwrap_or(20),
        Key::NightStarts | Key::NightEnds => {
            let mut ends = night(cfg);
            ends[usize::from(key == Key::NightEnds)] = val.pick();
            // A night that ends as it starts would be no night, or all day.
            if ends[0] != ends[1] {
                cfg.anvil_night_window = format!("{}-{}", half_hour(ends[0]), half_hour(ends[1]));
            }
        }
        Key::CheckWebsites => cfg.check_websites = val.on(),
        Key::Terminal => cfg.terminal = TerminalPreference::from_index(val.pick()),
        Key::WezTerm => cfg.wezterm_path = val.text(),
        Key::PcName => cfg.machine.name = some(val.text()),
        Key::LookEvery => cfg.poll_interval_secs = POLL_INTERVAL_SECS.get(val.pick()).copied().unwrap_or(3),
    }
}

/// What it is until somebody changes it.
pub fn usual(key: Key) -> Val {
    read(key, &HearthConfig::default())
}
