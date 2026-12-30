//! OS integration & offscreen storyboard capture adapters for Hearth Desktop
//! (Win32 clipboard, safe local Explorer reveal, offscreen PNG screenshot rendering,
//! and zero-subprocess initial diagnostics).

use crate::format::is_safe_local_path;
use crate::ui::{build_with_config, ViewMode};
use hearth_core::{
    build_snapshot, probe_diagnostics, HearthConfig, HearthDb, HearthPaths, Ledger,
    ProviderHealth, SystemDiagnostics,
};
use std::path::Path;
use std::process::Command;

pub(crate) fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Pure Win32 clipboard API (zero subprocesses, zero console window flash).
        const CF_UNICODETEXT: u32 = 13;
        const GMEM_MOVEABLE: u32 = 0x0002;

        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd_new_owner: *mut core::ffi::c_void) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(format: u32, hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalAlloc(flags: u32, bytes: usize) -> *mut core::ffi::c_void;
            fn GlobalLock(hmem: *mut core::ffi::c_void) -> *mut u16;
            fn GlobalUnlock(hmem: *mut core::ffi::c_void) -> i32;
            fn GlobalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        }

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            if !crate::paste::wait_until_free() || OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("another program is using the clipboard".into());
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if hmem.is_null() {
                CloseClipboard();
                return Err("GlobalAlloc failed".into());
            }
            let dst = GlobalLock(hmem);
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("GlobalLock failed".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("SetClipboardData failed".into());
            }
            CloseClipboard();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Clipboard copy is only wired for Windows".into())
    }
}

pub(crate) fn read_from_clipboard() -> Option<String> {
    #[cfg(windows)]
    {
        const CF_UNICODETEXT: u32 = 13;

        #[link(name = "user32")]
        extern "system" {
            fn OpenClipboard(hwnd_new_owner: *mut core::ffi::c_void) -> i32;
            fn GetClipboardData(format: u32) -> *mut core::ffi::c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalLock(hmem: *mut core::ffi::c_void) -> *mut u16;
            fn GlobalUnlock(hmem: *mut core::ffi::c_void) -> i32;
            fn GlobalSize(hmem: *mut core::ffi::c_void) -> usize;
        }

        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                CloseClipboard();
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                CloseClipboard();
                return None;
            }
            let max_units = GlobalSize(handle) / std::mem::size_of::<u16>();
            let mut len = 0;
            while len < max_units && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let out = String::from_utf16_lossy(slice);
            GlobalUnlock(handle);
            CloseClipboard();
            Some(out)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) struct WinClipboard;

impl hyperpane::widgets::Clipboard for WinClipboard {
    fn get(&mut self) -> Option<String> {
        read_from_clipboard()
    }

    fn set(&mut self, text: &str) {
        let _ = copy_to_clipboard(text);
    }
}


pub(crate) fn open_file_in_explorer(path: &Path) -> Result<(), String> {
    // S1: never hand UNC / remote network paths from transcripts to explorer.exe.
    if !is_safe_local_path(path) {
        return Err("Refused to open non-local or UNC path.".into());
    }
    #[cfg(windows)]
    {
        let arg = format!("/select,{}", path.display());
        Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|e| format!("explorer.exe failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Open File is only wired for Windows".into())
    }
}

/// Opens a web address in the default browser. `url` comes from a conversation: anything else is refused.
pub(crate) fn open_in_browser(url: &str) -> Result<(), String> {
    let url = crate::links::web_address(url).ok_or("Refused to open what is not a web address.")?;
    #[cfg(windows)]
    {
        // Not Explorer, which opens a folder for some addresses, and no shell, which would read `&` and `%`.
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("The browser did not open: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Open Link is only wired for Windows".into())
    }
}

pub(crate) fn open_folder_in_explorer(dir: &Path) -> Result<(), String> {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("explorer.exe failed: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("Open Folder is only wired for Windows".into())
    }
}


/// True when `hearth-tray` currently holds its exclusive `tray.lock` in `state_dir`.
/// Opens without creating the file so it touches nothing on a fresh install, and releases immediately if unlocked.
pub(crate) fn is_tray_running(state_dir: &Path) -> bool {
    let path = state_dir.join("tray.lock");
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) else {
        return false;
    };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

pub(crate) fn spawn_hearth_tray_silently(state_dir: &Path) {
    #[cfg(windows)]
    {
        use std::process::Stdio;
        if is_tray_running(state_dir) {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let Some(dir) = exe.parent() else {
            return;
        };
        let tray = dir.join("hearth-tray.exe");
        if !tray.is_file() {
            return;
        }
        let mut cmd = Command::new(&tray);
        hearth_core::hide_console_window(&mut cmd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = state_dir;
    }
}

pub(crate) fn quick_initial_diagnostics(cfg: &HearthConfig, paths: &HearthPaths) -> SystemDiagnostics {
    let config_path = HearthConfig::config_path(paths);
    SystemDiagnostics {
        google: ProviderHealth {
            provider_name: "Google (Antigravity)".to_string(),
            data_dir_exists: paths.agy_brain_dir.is_dir(),
            data_dir: paths.agy_brain_dir.clone(),
            ..ProviderHealth::default()
        },
        anthropic: ProviderHealth {
            provider_name: "Anthropic (Claude Code)".to_string(),
            data_dir_exists: paths.claude_projects_dir.is_dir(),
            data_dir: paths.claude_projects_dir.clone(),
            ..ProviderHealth::default()
        },
        opencode: ProviderHealth {
            provider_name: "OpenCode".to_string(),
            ..ProviderHealth::default()
        },
        key_statuses: Vec::new(),
        lore_status: Default::default(),
        wezterm_found: cfg.wezterm().is_some(),
        hearth_mcp_bin: None,
        config_exists: config_path.is_file(),
        config_path,
    }
}

pub(crate) fn write_png(dest: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("png header {}: {e}", dest.display()))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png write {}: {e}", dest.display()))
}


/// The composer's run picker as the live app shows it for the selected session (the model list its provider last gave).
fn show_run_picker(
    ui: &mut hyperpane::Ui,
    ids: &crate::ui::Ids,
    state: &mut crate::ui::RelayUiState,
    config: &HearthConfig,
    paths: &HearthPaths,
) {
    use crate::run_choices::{PickerTarget, RunChoices};
    let selected = state.selected_session().cloned();
    let provider = state.active_composer_provider();
    let target = PickerTarget::for_composer(selected.as_ref(), provider);
    let listed = hearth_core::saved_models(&paths.hearth_state_dir, target.provider());
    let session_model =
        selected.as_ref().and_then(|s| crate::controller::session_model_for(s, &listed));
    let db = HearthDb::open_read_only(paths).ok();
    let choice = RunChoices::default().shown_for(db.as_ref(), config, &target, session_model, &listed);
    let defaults = RunChoices::defaults(config, target.provider());
    let mut picker = crate::run_picker::RunPicker::new(ids.run_picker_slot, state.palette);
    picker.show(ui, &mut state.pickers, target, choice, &defaults, &listed);
}

pub(crate) fn render_screenshots(
    out_dir: &Path,
    paths: &HearthPaths,
    config: &HearthConfig,
    scale: f32,
) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let mut snap = build_snapshot(paths);
    if snap.quota.is_empty() {
        hearth_core::provider_limits::refresh_all(paths);
        snap.quota = Ledger::new(paths.clone()).read_cached_quota();
    }
    // Which sessions are open in an agent's own app: serve adds this to the live app's snapshots.
    let live = hearth_core::claude::live::scan_live(&paths.claude_sessions_dir());
    for s in snap.all_sessions.iter_mut() {
        s.live = live.iter().find(|l| hearth_core::claude::live::same_session(&l.session_id, &s.id)).map(|l| l.state());
    }
    // The queue, the lock and the unread mail come from the running service, as in the live app.
    let status = hearth_core::serve::Client::connect(paths).ok().and_then(|mut c| match c.call(hearth_core::serve::Request::Status) {
        Ok(hearth_core::serve::Response::Status { status }) => Some(status),
        _ => None,
    });
    // An invented home folder has no service: its queue is a file (docs/images/make/demo_home.py).
    let status = status.or_else(|| {
        let text = std::fs::read_to_string(paths.hearth_state_dir.join("demo-queue.json")).ok()?;
        serde_json::from_str(&text).map_err(|e| eprintln!("demo-queue.json: {e}")).ok()
    });
    if let Some(st) = &status {
        crate::serve_follow::overlay_anvil_status(&mut snap, st);
    }
    let diag = probe_diagnostics(config, paths);
    let (mut ui, mut ids, mut state) = build_with_config(snap, config.clone(), diag, true);
    state.anvil_status = status;
    crate::controller::open_again::load_unread(paths, &mut state);
    state.refresh_sidebar_threads(&mut ui, &mut ids);
    if scale > 1.0 {
        // Pictures for a page: a scroll bar in them looks like one of the page's own.
        ui.theme.scrollbar = ui.theme.scrollbar.alpha(0);
    }
    state.refresh_kpis(&mut ui, &ids);
    state.show_aux_pane = true;
    state.team.delegations =
        HearthDb::open(paths).ok().and_then(|d| d.open_delegations().ok()).unwrap_or_default();
    let since = chrono::Utc::now() - chrono::Duration::days(7);
    state.set_sent_mail(HearthDb::open(paths).ok().and_then(|d| d.person_messages(since).ok()).unwrap_or_default());
    state.chat.db = HearthDb::open(paths).ok();
    let shot = |ui: &mut hyperpane::Ui, (w, h): (u32, u32), file_name: &str| {
        let px = |n: u32| (n as f32 * scale).round() as u32;
        let (_ms, pixmap) = hyperpane::skia::render_offscreen(ui, px(w), px(h), scale);
        write_png(&out_dir.join(file_name), pixmap.width(), pixmap.height(), pixmap.data())
    };
    let views = [
        (ViewMode::Focus, "hearth-focus.png"),
        (ViewMode::Gallery, "hearth-gallery.png"),
        (ViewMode::Anvil, "hearth-anvil.png"),
        (ViewMode::Claims, "hearth-claims.png"),
        (ViewMode::Charts, "hearth-charts.png"),
        (ViewMode::Chat, "hearth-chat.png"),
        (ViewMode::Settings, "hearth-settings.png"),
    ];
    for (mode, file_name) in views {
        state.switch_view(&mut ui, &mut ids, mode);
        if mode == ViewMode::Focus {
            state.preload_history_sync(&mut ui, &mut ids);
            // The live app fills the composer's model and effort pickers after its first frame; do it here too so
            // the screenshot shows them.
            show_run_picker(&mut ui, &ids, &mut state, config, paths);
            // The conversation is built before its width is known, and again once it is, as after a live first frame.
            ui.size = (1420.0, 860.0);
            ui.layout();
            state.sync_feed_width_if_resized(&mut ui, &mut ids);
        }
        if mode == ViewMode::Chat {
            ui.layout();
            state.sync_feed_width_if_resized(&mut ui, &mut ids);
        }
        state.preload_thumbnails_sync(&mut ui, &ids);
        for _ in 0..200 {
            if !state.sidebar_waits() {
                break;
            }
            state.drain_sidebar(&mut ui, &mut ids);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ui.size = (1420.0, 860.0);
        ui.layout();
        state.sync_anvil_width(&mut ui, &mut ids);
        shot(&mut ui, (1420, 860), file_name)?;
    }

    // The last view drawn is Settings: its providers, further down.
    ui.scroll_into_view(ids.platforms.add);
    // The smallest window, the running list, and a new session with every provider to choose.
    shot(&mut ui, (1420, 860), "hearth-settings-providers.png")?;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.size = (1020.0, 640.0);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    shot(&mut ui, (1020, 640), "hearth-small.png")?;
    state.switch_view(&mut ui, &mut ids, ViewMode::Chat);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    shot(&mut ui, (1020, 640), "hearth-chat-small.png")?;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.size = (1420.0, 860.0);
    ui.layout();
    state.sync_feed_width_if_resized(&mut ui, &mut ids);
    state.toggle_titlebar_popover(&mut ui, &mut ids, crate::ui::TitlebarPopKind::Running);
    shot(&mut ui, (1420, 860), "hearth-running.png")?;
    state.close_titlebar_popover(&mut ui, &mut ids);
    state.toggle_titlebar_popover(&mut ui, &mut ids, crate::ui::TitlebarPopKind::Mail);
    shot(&mut ui, (1420, 860), "hearth-mail.png")?;
    state.close_titlebar_popover(&mut ui, &mut ids);
    let selected = state.selected_session_id.take();
    state.composing_new_session = true;
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    ui.clear(ids.run_picker_slot);
    show_run_picker(&mut ui, &ids, &mut state, config, paths);
    shot(&mut ui, (1420, 860), "hearth-new.png")?;
    state.composing_new_session = false;
    state.selected_session_id = selected;
    ui.clear(ids.run_picker_slot);
    show_run_picker(&mut ui, &ids, &mut state, config, paths);

    // The titlebar's plans popover, open over Focus: at 100% (1420 × 860) and at 150% (the same window in 100%
    // units, 2130 × 1290 pixels), each laid out and placed as the live app does.
    state.switch_view(&mut ui, &mut ids, ViewMode::Focus);
    // The new session let go of the conversation: read it again, as the live app does.
    state.preload_history_sync(&mut ui, &mut ids);
    let mut pass = crate::zoom::ZoomPass::default();
    for (z, file_name) in [(1.0_f32, "hearth-plans-100.png"), (1.5, "hearth-plans-150.png")] {
        crate::theme::set_zoom(z);
        crate::zoom::apply_text_scale(&mut ui, 1.0);
        let (w, h) = ((1420.0 * z).round() as u32, (860.0 * z).round() as u32);
        ui.size = (w as f32, h as f32);
        pass.sync(&mut ui);
        ui.layout();
        state.refresh_inspector(&mut ui, &mut ids);
        state.toggle_titlebar_popover(&mut ui, &mut ids, crate::ui::TitlebarPopKind::Plans);
        pass.sync(&mut ui);
        ui.layout();
        shot(&mut ui, (w, h), file_name)?;
        state.close_titlebar_popover(&mut ui, &mut ids);
    }
    crate::theme::set_zoom(1.0);
    crate::zoom::apply_text_scale(&mut ui, 1.0);
    pass.sync(&mut ui);
    Ok(())
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
pub(crate) fn set_window_title(hwnd: *mut core::ffi::c_void, title: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowTextW(hwnd: *mut core::ffi::c_void, text: *const u16) -> i32;
    }
    let title = wide(title);
    // SAFETY: this process's own window and a NUL-terminated title.
    unsafe { SetWindowTextW(hwnd, title.as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_lock_reports_running_only_while_held() {
        let dir = std::env::temp_dir().join(format!("hearth-desktop-tray-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_tray_running(&dir));
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(dir.join("tray.lock"))
            .unwrap();
        assert!(!is_tray_running(&dir), "an unlocked file is not a running tray");
        lock.try_lock().unwrap();
        assert!(is_tray_running(&dir));
        drop(lock);
        assert!(!is_tray_running(&dir), "free again once released");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
