//! Where Hearth's window opens: where it was left, or the first time in the middle of the screen. On a screen too small
//! for it, it opens filling the screen.

use hearth_core::paths::HearthPaths;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The size a first window has, at 100%.
const FIRST: (f32, f32) = (1420.0, 860.0);
/// How much of the title bar has to be on a screen, so the window can be taken by it.
const HOLD: i32 = 120;

static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Left, top, right, bottom, in screen pixels.
type Box4 = [i32; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// Where the window is when it does not fill the screen.
    at: Box4,
    pub maximized: bool,
}

/// A screen without its taskbar.
#[derive(Clone, Copy, Debug)]
struct Screen {
    work: Box4,
    scale: f32,
}

pub struct Opening {
    pub place: Place,
    /// The window's first size in Hyperpane's units.
    pub size: (f32, f32),
}

/// Where to open now. Called before the window is made.
pub fn opening(paths: &HearthPaths) -> Opening {
    let file = FILE.get_or_init(|| paths.hearth_state_dir.join("window.json"));
    let saved = std::fs::read_to_string(file).ok().and_then(|t| read(&t));
    decide(saved, &sys::screens())
}

fn decide(saved: Option<Place>, screens: &[Screen]) -> Opening {
    let Some(first) = screens.first() else {
        return Opening { place: Place { at: [0; 4], maximized: false }, size: FIRST };
    };
    let kept = saved.and_then(|p| screens.iter().find(|s| holds(s.work, p.at)).map(|s| (p, s)));
    let (place, screen) = match kept {
        Some((p, s)) => (Place { at: inside(p.at, s.work), ..p }, s),
        None => (Place { maximized: saved.is_some_and(|p| p.maximized) || !fits(first), at: middle(first) }, first),
    };
    let shown = if place.maximized { screen.work } else { place.at };
    let size = |a: usize| (shown[a + 2] - shown[a]) as f32 / screen.scale;
    Opening { place, size: (size(0), size(1)) }
}

fn fits(s: &Screen) -> bool {
    let room = |a: usize| (s.work[a + 2] - s.work[a]) as f32 / s.scale;
    room(0) >= FIRST.0 && room(1) >= FIRST.1
}

/// The first size in the middle of `s`, with some room round it on a small screen.
fn middle(s: &Screen) -> Box4 {
    let along = |a: usize, wanted: f32| {
        let room = s.work[a + 2] - s.work[a];
        let len = ((wanted * s.scale) as i32).min(room * 9 / 10);
        let from = s.work[a] + (room - len) / 2;
        (from, from + len)
    };
    let ((l, r), (t, b)) = (along(0, FIRST.0), along(1, FIRST.1));
    [l, t, r, b]
}

/// Whether enough of the title bar of a window at `at` is on this screen.
fn holds(work: Box4, at: Box4) -> bool {
    at[2].min(work[2]) - at[0].max(work[0]) >= HOLD && at[1] >= work[1] - HOLD / 4 && at[1] < work[3] - HOLD / 4
}

/// `at` moved, and made smaller if it must, to be on `work` whole.
fn inside(at: Box4, work: Box4) -> Box4 {
    let along = |a: usize| {
        let len = (at[a + 2] - at[a]).min(work[a + 2] - work[a]);
        let from = at[a].clamp(work[a], work[a + 2] - len);
        (from, from + len)
    };
    let ((l, r), (t, b)) = (along(0), along(1));
    [l, t, r, b]
}

fn read(text: &str) -> Option<Place> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let side = |i: usize| i32::try_from(v["at"].get(i)?.as_i64()?).ok().filter(|n| n.abs() < 100_000);
    let at = [side(0)?, side(1)?, side(2)?, side(3)?];
    (at[2] - at[0] >= 200 && at[3] - at[1] >= 200).then_some(Place { at, maximized: v["maximized"].as_bool().unwrap_or(false) })
}

fn written(place: Place) -> String {
    serde_json::json!({ "at": place.at, "maximized": place.maximized }).to_string()
}

pub use sys::{put, save};

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::null_mut;

    type EachMonitor = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Box4, isize) -> i32;

    #[repr(C)]
    struct MonitorInfo {
        size: u32,
        whole: Box4,
        work: Box4,
        flags: u32,
    }

    #[repr(C)]
    struct Placement {
        length: u32,
        flags: u32,
        show: u32,
        min: [i32; 2],
        max: [i32; 2],
        normal: Box4,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(context: isize) -> i32;
        fn EnumDisplayMonitors(hdc: *mut c_void, clip: *const Box4, each: EachMonitor, data: isize) -> i32;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Box4) -> i32;
        fn GetWindowPlacement(hwnd: *mut c_void, place: *mut Placement) -> i32;
        fn IsZoomed(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn SetWindowPos(hwnd: *mut c_void, after: *mut c_void, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    }
    #[link(name = "shcore")]
    extern "system" {
        fn GetDpiForMonitor(monitor: *mut c_void, kind: i32, x: *mut u32, y: *mut u32) -> i32;
    }

    /// The main screen first.
    pub(super) fn screens() -> Vec<Screen> {
        const PER_MONITOR_V2: isize = -4;
        unsafe extern "system" fn each(monitor: *mut c_void, _: *mut c_void, _: *mut Box4, out: isize) -> i32 {
            const PRIMARY: u32 = 1;
            let out = &mut *(out as *mut Vec<Screen>);
            let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, whole: [0; 4], work: [0; 4], flags: 0 };
            let (mut x, mut y) = (96, 96);
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                GetDpiForMonitor(monitor, 0, &mut x, &mut y);
                let screen = Screen { work: info.work, scale: x as f32 / 96.0 };
                let at = if info.flags & PRIMARY != 0 { 0 } else { out.len() };
                out.insert(at, screen);
            }
            1
        }
        let mut out: Vec<Screen> = Vec::new();
        // SAFETY: the list outlives the call, which runs `each` on this thread before it returns. Hyperpane asks for the
        // same awareness; without it Windows would tell sizes in other pixels.
        unsafe {
            SetProcessDpiAwarenessContext(PER_MONITOR_V2);
            EnumDisplayMonitors(null_mut(), std::ptr::null(), each, &mut out as *mut Vec<Screen> as isize);
        }
        out
    }

    /// Moves the window there, before it is shown.
    pub fn put(hwnd: *mut c_void, place: Place) {
        const NO_ORDER_OR_FOCUS: u32 = 0x0004 | 0x0010;
        let [l, t, r, b] = place.at;
        if r <= l {
            return;
        }
        // SAFETY: this process's own window. Twice: on a screen with another scale, the first move changes the size.
        unsafe {
            SetWindowPos(hwnd, null_mut(), l, t, r - l, b - t, NO_ORDER_OR_FOCUS);
            SetWindowPos(hwnd, null_mut(), l, t, r - l, b - t, NO_ORDER_OR_FOCUS);
        }
    }

    /// Remembers where the window is; called as it goes away.
    pub fn save(hwnd: *mut c_void) {
        let Some(file) = FILE.get() else { return };
        let mut at = [0; 4];
        // SAFETY: this process's own window, and structures of the size Windows expects.
        let place = unsafe {
            let maximized = IsZoomed(hwnd) != 0;
            let known = if maximized || IsIconic(hwnd) != 0 {
                let mut p = Placement { length: std::mem::size_of::<Placement>() as u32, flags: 0, show: 0, min: [0; 2], max: [0; 2], normal: [0; 4] };
                let ok = GetWindowPlacement(hwnd, &mut p) != 0;
                at = p.normal;
                ok
            } else {
                GetWindowRect(hwnd, &mut at) != 0
            };
            if !known {
                return;
            }
            Place { at, maximized }
        };
        let _ = std::fs::write(file, written(place));
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    pub(super) fn screens() -> Vec<Screen> {
        Vec::new()
    }
    pub fn put(_hwnd: *mut std::ffi::c_void, _place: Place) {}
    pub fn save(_hwnd: *mut std::ffi::c_void) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIG: Screen = Screen { work: [0, 0, 2560, 1400], scale: 1.0 };
    const LEFT: Screen = Screen { work: [-1920, 0, 0, 1040], scale: 1.0 };

    #[test]
    fn the_first_window_is_in_the_middle_or_fills_a_small_screen() {
        let o = decide(None, &[BIG]);
        assert_eq!((o.place, o.size), (Place { at: [570, 270, 1990, 1130], maximized: false }, FIRST));
        // Windows Sandbox, and a full HD laptop at 125%.
        for small in [Screen { work: [0, 0, 1512, 730], scale: 1.0 }, Screen { work: [0, 0, 1920, 1020], scale: 1.25 }] {
            let o = decide(None, &[small]);
            assert!(o.place.maximized);
            assert_eq!(o.size, (small.work[2] as f32 / small.scale, small.work[3] as f32 / small.scale));
            let [l, t, r, b] = o.place.at;
            assert!(l > 0 && t > 0 && r < small.work[2] && b < small.work[3], "made smaller, it is whole on the screen");
        }
    }

    #[test]
    fn it_comes_back_where_it_was_if_that_can_be_reached() {
        let there = Place { at: [-1800, 100, -400, 900], maximized: true };
        assert_eq!(decide(Some(there), &[BIG, LEFT]).place, there);
        let gone = decide(Some(there), &[BIG]).place;
        assert_eq!(gone, Place { at: [570, 270, 1990, 1130], maximized: true }, "that screen is not there any more");
        let over = Place { at: [2000, 900, 3400, 1700], maximized: false };
        assert_eq!(decide(Some(over), &[BIG]).place.at, [1160, 600, 2560, 1400], "moved in whole");
    }

    #[test]
    fn a_place_is_read_as_it_was_written_and_nonsense_is_left_out() {
        let p = Place { at: [-5, 7, 1400, 900], maximized: true };
        assert_eq!(read(&written(p)), Some(p));
        for bad in ["", "{}", r#"{"at":[0,0,10,10]}"#, r#"{"at":[0,0,"x",900]}"#, r#"{"at":[0,0,99999999999,900]}"#] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
