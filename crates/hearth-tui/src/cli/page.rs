//! `hearth page`: drive local dev-server pages open in Hearth's window (`http://` on this PC only).
//! Internet websites stay human-only in the window's `OnlinePage` view.

use clap::{Args, Subcommand};
use hearth_core::dev_pages::{DevClient, ErrorCode, Op, PageAct, Preset, TabId, TabRow, WaitKind, HUMAN};
use hearth_core::HearthPaths;
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Args)]
pub struct PageArgs {
    /// Your session id (falls back to HEARTH_SESSION_ID, then CLAUDE_CODE_SESSION_ID). Never "person".
    #[arg(long, global = true)]
    pub session: Option<String>,
    /// Project name shown in Hearth's Pages tab.
    #[arg(long, global = true)]
    pub project: Option<String>,
    #[command(subcommand)]
    pub action: PageCmd,
}

#[derive(Debug, Clone, Args)]
pub struct ViewportFlags {
    /// Phone preset (390x844, touch, mobile user agent).
    #[arg(long, conflicts_with_all = ["desktop", "size"])]
    pub mobile: bool,
    /// Desktop preset (1280x800).
    #[arg(long, conflicts_with_all = ["mobile", "size"])]
    pub desktop: bool,
    /// Custom size as WxH (240..=2560 each side).
    #[arg(long, value_name = "WxH", conflicts_with_all = ["mobile", "desktop"], value_parser = parse_size)]
    pub size: Option<(u32, u32)>,
}

impl ViewportFlags {
    fn preset_or_default(&self) -> Preset {
        self.preset().unwrap_or(Preset::Desktop)
    }

    fn preset(&self) -> Option<Preset> {
        if self.mobile {
            Some(Preset::Mobile)
        } else if self.desktop {
            Some(Preset::Desktop)
        } else {
            self.size.map(|(width, height)| Preset::Custom { width, height })
        }
    }
}

#[derive(Debug, Clone, Subcommand)]
pub enum PageCmd {
    /// Open a local http:// page (localhost, 127.0.0.1, or [::1]) in Hearth's window.
    Open {
        url: String,
        #[command(flatten)]
        viewport: ViewportFlags,
        /// Reuse your existing tab with this label instead of opening another one.
        #[arg(long)]
        label: Option<String>,
    },
    /// List open local pages (yours by default, or every session's with --all).
    List {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print the page as text with @eN references for elements.
    Snap { tab: String },
    /// Perform an action on the page.
    Act {
        tab: String,
        #[command(subcommand)]
        action: ActCmd,
    },
    /// Change the page's viewport size and device emulation.
    Viewport {
        tab: String,
        #[command(flatten)]
        viewport: RequiredViewportFlags,
    },
    /// Save a screenshot of the page and print its path and recent console errors.
    Shot {
        tab: String,
        /// Copy the screenshot to this path (refuses to overwrite an existing file).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Print console messages and blocked external hosts for the page.
    Console {
        tab: String,
        #[arg(long)]
        clear: bool,
    },
    /// Close a page you own.
    Close { tab: String },
}

#[derive(Debug, Clone, Args)]
#[group(required = true, multiple = false)]
pub struct RequiredViewportFlags {
    /// Phone preset (390x844, touch, mobile user agent).
    #[arg(long)]
    pub mobile: bool,
    /// Desktop preset (1280x800).
    #[arg(long)]
    pub desktop: bool,
    /// Custom size as WxH (240..=2560 each side).
    #[arg(long, value_name = "WxH", value_parser = parse_size)]
    pub size: Option<(u32, u32)>,
}

impl RequiredViewportFlags {
    fn preset(&self) -> Result<Preset, String> {
        if self.mobile {
            Ok(Preset::Mobile)
        } else if self.desktop {
            Ok(Preset::Desktop)
        } else if let Some((width, height)) = self.size {
            Ok(Preset::Custom { width, height })
        } else {
            Err("Choose one of --mobile, --desktop, or --size WxH.".into())
        }
    }
}

#[derive(Clone, Subcommand)]
pub enum ActCmd {
    /// Click an element (@eN reference or CSS selector).
    Click {
        #[arg(allow_hyphen_values = true)]
        target: String,
    },
    /// Replace the value of a field.
    Fill {
        #[arg(allow_hyphen_values = true)]
        target: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Type text at the current focus.
    Type {
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Press a key (e.g. Enter, Escape, Tab).
    Press { key: String },
    /// Scroll by dx and dy pixels.
    Scroll {
        #[arg(allow_hyphen_values = true)]
        dx: i64,
        #[arg(allow_hyphen_values = true)]
        dy: i64,
    },
    /// Wait for @eN, CSS selector, text:..., gone:..., or ms:N.
    Wait {
        #[arg(allow_hyphen_values = true)]
        target: String,
        #[arg(long)]
        ms: Option<u64>,
    },
}

impl std::fmt::Debug for ActCmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ActCmd::Click { target } => f.debug_struct("Click").field("target", target).finish(),
            ActCmd::Fill { target, .. } => f.debug_struct("Fill").field("target", target).field("value", &"[redacted]").finish(),
            ActCmd::Type { .. } => f.debug_struct("Type").field("value", &"[redacted]").finish(),
            ActCmd::Press { key } => f.debug_struct("Press").field("key", key).finish(),
            ActCmd::Scroll { dx, dy } => f.debug_struct("Scroll").field("dx", dx).field("dy", dy).finish(),
            ActCmd::Wait { target, ms } => f.debug_struct("Wait").field("target", target).field("ms", ms).finish(),
        }
    }
}

fn io_err(e: std::io::Error) -> String {
    e.to_string()
}

pub fn parse_size(raw: &str) -> Result<(u32, u32), String> {
    let lower = raw.trim().to_ascii_lowercase();
    let (w, h) = lower.split_once('x').ok_or_else(|| "Write size as WxH, e.g. 400x700.".to_string())?;
    let width: u32 = w.parse().map_err(|_| format!("Invalid width in {raw:?}; write WxH, e.g. 400x700."))?;
    let height: u32 = h.parse().map_err(|_| format!("Invalid height in {raw:?}; write WxH, e.g. 400x700."))?;
    Preset::Custom { width, height }.check().map_err(|e| e.say)?;
    Ok((width, height))
}

fn parse_wait(target: &str, ms: Option<u64>) -> Result<(WaitKind, Option<u64>), String> {
    if let Some(raw) = target.strip_prefix("ms:") {
        let parsed: u64 = raw.parse().map_err(|_| format!("Expected milliseconds after ms:, got {raw:?}."))?;
        if ms.is_some() {
            return Err("Give the time as ms:N or with --ms N, not both.".into());
        }
        Ok((WaitKind::Time, Some(parsed)))
    } else if let Some(text) = target.strip_prefix("text:") {
        Ok((WaitKind::Text(text.to_string()), ms))
    } else if let Some(gone) = target.strip_prefix("gone:") {
        Ok((WaitKind::Gone(gone.to_string()), ms))
    } else {
        Ok((WaitKind::Target(target.to_string()), ms))
    }
}

/// Resolves which session asks: `--session`, else `HEARTH_SESSION_ID`, else `CLAUDE_CODE_SESSION_ID`.
/// Refuses if none is present or if `"person"` is given.
pub fn resolve_session(flag: Option<&str>, hearth_env: Option<&str>, claude_env: Option<&str>) -> Result<String, String> {
    for candidate in [flag, hearth_env, claude_env] {
        if let Some(id) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            if id.eq_ignore_ascii_case(HUMAN) {
                return Err("Refusing to act as \"person\". Pass your session id with --session <id>.".into());
            }
            return Ok(id.to_string());
        }
    }
    Err("Say which session asks: pass --session <id>, or set HEARTH_SESSION_ID or CLAUDE_CODE_SESSION_ID.".into())
}

/// Copies a screenshot created by Hearth's window to `dest`, refusing to overwrite an existing file.
fn copy_shot_no_overwrite(src: &Path, dest: &Path) -> Result<(), String> {
    let mut reader = std::fs::File::open(src).map_err(|e| format!("Could not read screenshot {}: {e}", src.display()))?;
    let mut writer = OpenOptions::new().write(true).create_new(true).open(dest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("Refusing to overwrite existing file: {}", dest.display())
        } else {
            format!("Could not create {}: {e}", dest.display())
        }
    })?;
    std::io::copy(&mut reader, &mut writer).map_err(|e| format!("Could not copy screenshot to {}: {e}", dest.display()))?;
    Ok(())
}

fn format_fail(code: ErrorCode, say: &str) -> String {
    match code {
        ErrorCode::Stale => format!("{say} Run `hearth page snap <tab>` first."),
        _ => say.to_string(),
    }
}

fn build_op(action: &PageCmd) -> Result<Op, String> {
    Ok(match action {
        PageCmd::Open { url, viewport, label } => Op::Open {
            url: url.clone(),
            viewport: viewport.preset_or_default(),
            label: label.clone(),
        },
        PageCmd::List { all, .. } => Op::List { all: *all },
        PageCmd::Snap { tab } => Op::Snap { tab: TabId(tab.clone()) },
        PageCmd::Act { tab, action } => {
            let act = match action {
                ActCmd::Click { target } => PageAct::Click { target: target.clone() },
                ActCmd::Fill { target, value } => PageAct::Fill { target: target.clone(), value: value.clone() },
                ActCmd::Type { value } => PageAct::Type { value: value.clone() },
                ActCmd::Press { key } => PageAct::Press { key: key.clone() },
                ActCmd::Scroll { dx, dy } => PageAct::Scroll { dx: *dx, dy: *dy },
                ActCmd::Wait { target, ms } => {
                    let (kind, ms) = parse_wait(target, *ms)?;
                    PageAct::Wait { kind, ms }
                }
            };
            Op::Act { tab: TabId(tab.clone()), act }
        }
        PageCmd::Viewport { tab, viewport } => Op::Viewport { tab: TabId(tab.clone()), viewport: viewport.preset()? },
        PageCmd::Shot { tab, .. } => Op::Shot { tab: TabId(tab.clone()) },
        PageCmd::Console { tab, clear } => Op::Console { tab: TabId(tab.clone()), clear: *clear },
        PageCmd::Close { tab } => Op::Close { tab: TabId(tab.clone()) },
    })
}

fn format_reply(action: &PageCmd, data: Value, out: &mut impl Write) -> Result<(), String> {
    match action {
        PageCmd::Open { .. } => {
            let tab = data["tab"].as_str().unwrap_or("?");
            let url = data["url"].as_str().unwrap_or("");
            writeln!(out, "{tab}  {url}").map_err(io_err)?;
            if let Some(say) = data["say"].as_str().filter(|s| !s.is_empty()) {
                writeln!(out, "{say}").map_err(io_err)?;
            }
        }
        PageCmd::List { json: true, .. } => {
            let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
            writeln!(out, "{text}").map_err(io_err)?;
        }
        PageCmd::List { json: false, .. } => {
            let tabs: Vec<TabRow> = serde_json::from_value(data["tabs"].clone()).map_err(|e| format!("Bad tab list: {e}"))?;
            if tabs.is_empty() {
                return writeln!(out, "no local pages open").map_err(io_err);
            }
            for row in tabs {
                let state = if row.asleep {
                    "asleep"
                } else if row.busy {
                    "busy"
                } else {
                    "live"
                };
                let label = row.label.as_deref().unwrap_or("-");
                let vp = match row.viewport {
                    Preset::Desktop => "desktop".to_string(),
                    Preset::Mobile => "mobile".to_string(),
                    Preset::Custom { width, height } => format!("{width}x{height}"),
                };
                let errs = if row.errors > 0 { format!("  {} err", row.errors) } else { String::new() };
                writeln!(out, "{}  {state:<6}  {vp:<9}  {label}  {}{errs}", row.id, row.url).map_err(io_err)?;
            }
        }
        PageCmd::Snap { .. } | PageCmd::Console { .. } => {
            let text = data["text"].as_str().unwrap_or("");
            writeln!(out, "{text}").map_err(io_err)?;
        }
        PageCmd::Act { .. } => {
            let done = data["done"].as_str().unwrap_or("done");
            let url = data["url"].as_str().unwrap_or("");
            let moved = if data["new_page"].as_bool().unwrap_or(false) { " (new page)" } else { "" };
            writeln!(out, "{done}{moved}  {url}").map_err(io_err)?;
        }
        PageCmd::Viewport { .. } => {
            let tab = data["tab"].as_str().unwrap_or("?");
            let w = data["width"].as_u64().unwrap_or(0);
            let h = data["height"].as_u64().unwrap_or(0);
            writeln!(out, "{tab}  {w}x{h}").map_err(io_err)?;
        }
        PageCmd::Shot { out: dest, .. } => {
            let src = data["path"].as_str().ok_or_else(|| "Hearth did not return a screenshot path.".to_string())?;
            let final_path = if let Some(dest) = dest {
                copy_shot_no_overwrite(Path::new(src), dest)?;
                dest.display().to_string()
            } else {
                src.to_string()
            };
            writeln!(out, "{final_path}").map_err(io_err)?;
            if let Some(text) = data["text"].as_str().filter(|s| !s.is_empty()) {
                writeln!(out, "{text}").map_err(io_err)?;
            }
        }
        PageCmd::Close { .. } => {
            let tab = data["closed"].as_str().unwrap_or("?");
            writeln!(out, "closed {tab}").map_err(io_err)?;
        }
    }
    Ok(())
}

pub fn cmd_page(paths: &HearthPaths, args: PageArgs, out: &mut impl Write) -> Result<(), String> {
    let hearth_env = std::env::var("HEARTH_SESSION_ID").ok();
    let claude_env = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    let session = resolve_session(args.session.as_deref(), hearth_env.as_deref(), claude_env.as_deref())?;
    let op = build_op(&args.action)?;
    let client = DevClient::find(paths).map_err(|f| format_fail(f.code, &f.say))?;
    let data = client.ask(&session, args.project.as_deref(), op).map_err(|f| format_fail(f.code, &f.say))?;
    format_reply(&args.action, data, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use tempfile::TempDir;

    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        cmd: TestCmd,
    }

    #[derive(Subcommand)]
    enum TestCmd {
        Page(PageArgs),
    }

    fn parse(args: &[&str]) -> Result<PageArgs, String> {
        TestCli::try_parse_from(args)
            .map(|c| match c.cmd {
                TestCmd::Page(p) => p,
            })
            .map_err(|e| e.to_string())
    }

    fn temp_paths(tmp: &TempDir) -> HearthPaths {
        let root = tmp.path();
        HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("state"),
            code_roots: vec![root.join("code")],
        }
    }

    #[test]
    fn parses_all_subcommands_and_flags() {
        let p = parse(&["hearth", "page", "--session", "s1", "open", "http://localhost:3000", "--mobile", "--label", "app"]).unwrap();
        assert_eq!(p.session.as_deref(), Some("s1"));
        assert!(matches!(build_op(&p.action).unwrap(), Op::Open { viewport: Preset::Mobile, label: Some(l), .. } if l == "app"));

        let p = parse(&["hearth", "page", "open", "http://localhost:5173", "--size", "400x700"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Open { viewport: Preset::Custom { width: 400, height: 700 }, .. }));

        let p = parse(&["hearth", "page", "act", "t1", "click", "@e3"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { tab: TabId(t), act: PageAct::Click { target } } if t == "t1" && target == "@e3"));

        let p = parse(&["hearth", "page", "act", "t1", "fill", "#email", "a@b.c"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Fill { target, value }, .. } if target == "#email" && value == "a@b.c"));

        let p = parse(&["hearth", "page", "act", "t1", "type", "hello"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Type { value }, .. } if value == "hello"));

        let p = parse(&["hearth", "page", "act", "t1", "press", "Enter"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Press { key }, .. } if key == "Enter"));

        let p = parse(&["hearth", "page", "act", "t1", "scroll", "0", "-300"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Scroll { dx: 0, dy: -300 }, .. }));

        let p = parse(&["hearth", "page", "act", "t1", "wait", "text:Saved", "--ms", "5000"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Wait { kind: WaitKind::Text(t), ms: Some(5000) }, .. } if t == "Saved"));

        let p = parse(&["hearth", "page", "act", "t1", "wait", "gone:#spinner"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Wait { kind: WaitKind::Gone(s), ms: None }, .. } if s == "#spinner"));

        let p = parse(&["hearth", "page", "act", "t1", "wait", "ms:250"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Act { act: PageAct::Wait { kind: WaitKind::Time, ms: Some(250) }, .. }));

        let p = parse(&["hearth", "page", "viewport", "t1", "--mobile"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Viewport { viewport: Preset::Mobile, .. }));

        let p = parse(&["hearth", "page", "shot", "t1", "--out", "C:\\tmp\\shot.png"]).unwrap();
        assert!(matches!(p.action, PageCmd::Shot { ref tab, out: Some(_) } if tab == "t1"));

        let p = parse(&["hearth", "page", "list", "--all", "--json"]).unwrap();
        assert!(matches!(p.action, PageCmd::List { all: true, json: true }));

        let p = parse(&["hearth", "page", "console", "t1", "--clear"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Console { clear: true, .. }));

        let p = parse(&["hearth", "page", "close", "t1"]).unwrap();
        assert!(matches!(build_op(&p.action).unwrap(), Op::Close { tab: TabId(t) } if t == "t1"));

        assert!(parse(&["hearth", "page", "open", "http://localhost:3000", "--size", "100x500"]).is_err());
        assert!(parse(&["hearth", "page", "viewport", "t1"]).is_err());
    }

    #[test]
    fn missing_or_human_session_is_refused() {
        assert!(resolve_session(None, None, None).is_err());
        assert!(resolve_session(Some("  "), Some(""), None).is_err());
        assert!(resolve_session(Some("person"), None, None).is_err());
        assert!(resolve_session(Some("Person"), None, None).is_err());
        assert_eq!(resolve_session(None, Some("hearth-1"), Some("claude-2")).unwrap(), "hearth-1");
        assert_eq!(resolve_session(None, None, Some("claude-2")).unwrap(), "claude-2");
        assert_eq!(resolve_session(Some("flag-3"), Some("hearth-1"), Some("claude-2")).unwrap(), "flag-3");
    }

    #[test]
    fn closed_window_gives_clear_message() {
        let tmp = TempDir::new().unwrap();
        let paths = temp_paths(&tmp);
        std::fs::create_dir_all(&paths.hearth_state_dir).unwrap();
        let args = parse(&["hearth", "page", "--session", "s1", "list"]).unwrap();
        let mut out = Vec::new();
        let err = cmd_page(&paths, args, &mut out).unwrap_err();
        assert!(err.contains("Hearth's window is not open"), "got: {err}");
    }

    #[test]
    fn shot_out_copies_and_refuses_to_overwrite() {
        let tmp = TempDir::new().unwrap();
        let paths = temp_paths(&tmp);
        let shots = paths.hearth_state_dir.join("dev-pages").join("shots");
        std::fs::create_dir_all(&shots).unwrap();
        let src = shots.join("s1.png");
        let dest = tmp.path().join("copy.png");
        std::fs::write(&src, b"png-bytes").unwrap();

        let action = PageCmd::Shot { tab: "t1".into(), out: Some(dest.clone()) };
        let data = serde_json::json!({ "path": src.to_string_lossy(), "text": "" });
        let mut out = Vec::new();
        format_reply(&action, data.clone(), &mut out).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"png-bytes");

        // Second copy to the same destination must refuse to overwrite.
        let err = format_reply(&action, data, &mut Vec::new()).unwrap_err();
        assert!(err.contains("Refusing to overwrite"), "got: {err}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"png-bytes");
    }
}
