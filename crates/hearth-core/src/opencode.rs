//! OpenCode CLI adapter (`opencode run --format json`) with key injection, NDJSON streaming,
//! Hearth-native JSONL mirroring, and automatic Zen API fallback when the CLI is absent.

use crate::config::{resolve_binary, HearthConfig};
use crate::key_store;
use crate::ledger::Ledger;
use crate::model::{
    extract_png_paths, hide_console_window, truncate_clean, LedgerRun, Provider, SessionStatus,
    TokenUsage,
};
use crate::openai_compat;
use crate::os::start_tracked;
use crate::paths::HearthPaths;
use crate::run_control::{RunControl, RunOutcome};
use crate::runner::{classify_run_error, validate_session_id, RunEvent, RunRequest, RunResult};
use crate::stderr_tail::{drain_tail, STDERR_TAIL_BYTES};
use chrono::Utc;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Instant;

/// Resolves the `opencode` executable across Windows wrappers (`.cmd`, `.exe`, `.ps1`) and `PATH`.
pub fn resolve_opencode_binary() -> Option<String> {
    let candidates: &[&str] = if cfg!(windows) {
        &["opencode.cmd", "opencode.exe", "opencode.ps1", "opencode"]
    } else {
        &["opencode"]
    };
    for name in candidates {
        if let Some(found) = resolve_binary(name) {
            return Some(found);
        }
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let p = PathBuf::from(appdata).join("npm").join("opencode.cmd");
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            for rel in [
                r".opencode\bin\opencode.exe",
                r".bun\bin\opencode.exe",
            ] {
                let p = PathBuf::from(&home).join(rel);
                if p.is_file() {
                    return Some(p.to_string_lossy().to_string());
                }
            }
        }
    }
    None
}

/// Probes `opencode --version` without flashing a console window.
pub fn probe_opencode_version() -> Option<String> {
    let bin = resolve_opencode_binary()?;
    let mut cmd = command_for_script_or_bin(&bin);
    cmd.arg("--version");
    hide_console_window(&mut cmd);
    crate::os::first_line_capped(cmd, crate::config::VERSION_PROBE_CAP)
}

/// Runs a `.cmd` as it is, so that Rust quotes each argument the way batch files read them, and a `.ps1` via `powershell.exe` on Windows.
/// The command never opens a console window, whichever caller spawns it.
pub(crate) fn command_for_script_or_bin(bin: &str) -> Command {
    let mut c = script_or_bin_command(bin);
    crate::model::hide_console_window(&mut c);
    crate::model::ignore_programs_in_folder(&mut c);
    c
}

fn script_or_bin_command(bin: &str) -> Command {
    #[cfg(windows)]
    {
        let lower = bin.to_ascii_lowercase();
        if lower.ends_with(".ps1") {
            let mut c = Command::new("powershell.exe");
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", bin]);
            return c;
        }
    }
    Command::new(bin)
}

/// Builds CLI arguments for `opencode run --format json`. The prompt is not among them: it goes in on the input, where
/// no shell and no option parser reads it.
pub fn build_opencode_args(req: &RunRequest) -> Vec<String> {
    let mut args = vec!["run".to_string(), "--format".to_string(), "json".to_string()];
    if let Some(m) = req.model.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("-m".to_string());
        args.push(m.to_string());
    }
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("-s".to_string());
        args.push(sid.to_string());
    }
    if let Some(dir) = &req.cwd {
        let s = dir.to_string_lossy();
        if !s.trim().is_empty() {
            args.push("--dir".to_string());
            args.push(s.to_string());
        }
    }
    if req.skip_permissions && req.mode.allows_skip_permissions() {
        args.push("--auto".to_string());
    }
    args
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenCodeEvent {
    pub session_id: Option<String>,
    pub delta: Option<String>,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Flexibly parses an OpenCode NDJSON event line, falling back to plain text delta when non-JSON.
pub fn parse_opencode_json_line(line: &str) -> Option<OpenCodeEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return Some(OpenCodeEvent {
            delta: Some(format!("{trimmed}\n")),
            ..OpenCodeEvent::default()
        });
    };

    let session_id = v
        .get("sessionID")
        .or_else(|| v.get("session_id"))
        .or_else(|| v.pointer("/part/sessionID"))
        .or_else(|| v.pointer("/part/session_id"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let event_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let part = v.get("part");

    let delta = match event_type {
        "text" | "message" | "step_finish" => part
            .and_then(|p| p.get("text"))
            .or_else(|| v.get("text"))
            .or_else(|| v.get("delta"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        "error" => v
            .pointer("/error/message")
            .or_else(|| v.get("error"))
            .or_else(|| v.get("message"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("[error] {s}")),
        _ => part
            .and_then(|p| p.get("text"))
            .or_else(|| v.get("text"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };

    let tool = if event_type == "tool_use" || event_type == "tool" {
        part.and_then(|p| p.get("tool").or_else(|| p.get("name")))
            .or_else(|| v.get("tool"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        part.and_then(|p| p.get("tool"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    let model = part
        .and_then(|p| p.get("model"))
        .or_else(|| v.get("model"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let tokens_obj = part
        .and_then(|p| p.get("tokens"))
        .or_else(|| v.get("tokens"))
        .or_else(|| v.get("usage"));
    let input_tokens = tokens_obj
        .and_then(|t| t.get("input").or_else(|| t.get("prompt_tokens")).or_else(|| t.get("prompt")))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let output_tokens = tokens_obj
        .and_then(|t| {
            t.get("output")
                .or_else(|| t.get("completion_tokens"))
                .or_else(|| t.get("completion"))
        })
        .and_then(|x| x.as_u64())
        .unwrap_or(0);

    if session_id.is_none()
        && delta.is_none()
        && tool.is_none()
        && model.is_none()
        && input_tokens == 0
        && output_tokens == 0
    {
        return None;
    }

    Some(OpenCodeEvent {
        session_id,
        delta,
        tool,
        model,
        input_tokens,
        output_tokens,
    })
}

/// Executes a prompt through the `opencode` CLI (with child env key injection and Hearth-native
/// JSONL mirroring). Falls back to OpenCode's Zen OpenAI-compatible endpoint if the binary is
/// missing and an `opencode.env` / `OPENCODE_API_KEY` key is available.
pub fn execute_opencode_run(
    paths: &HearthPaths,
    req: &RunRequest,
    tx: Option<Sender<RunEvent>>,
    control: Option<RunControl>,
) -> Result<RunResult, String> {
    let cfg = HearthConfig::load(paths);
    let keys_dir = cfg.effective_keys_dir();

    let Some(bin) = resolve_opencode_binary() else {
        if key_store::load_provider_key(Provider::OpenCode, keys_dir.as_deref()).is_ok() {
            return openai_compat::execute_openai_compat_run(paths, req, tx, control);
        }
        return Err(
            "OpenCode CLI (`opencode`) not found on PATH, and no OPENCODE_API_KEY / opencode.env key is configured."
                .to_string(),
        );
    };

    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        validate_session_id(sid)?;
    }

    let started = Instant::now();
    let control = control.unwrap_or_default();
    emit(&tx, RunEvent::Started { provider: Provider::OpenCode, repo: req.repo.clone() });
    emit(&tx, RunEvent::Status(SessionStatus::Answering));

    let mut cmd = command_for_script_or_bin(&bin);
    cmd.args(build_opencode_args(req));
    if let Some(dir) = &req.cwd {
        if dir.is_dir() {
            cmd.current_dir(dir);
        }
    }
    for (k, v) in key_store::keys_for_opencode(keys_dir.as_deref(), req.model.as_deref()) {
        cmd.env(k, v.expose());
    }
    if let Some((name, config)) = crate::runner::shown_in::opencode_config(&paths.hearth_state_dir) {
        cmd.env(name, config);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let (mut child, job) = start_tracked(&mut cmd).map_err(|e| format!("failed to launch opencode ({bin}): {e}"))?;
    if let Some(mut input) = child.stdin.take() {
        let prompt = req.prompt.clone();
        std::thread::spawn(move || drop(std::io::Write::write_all(&mut input, prompt.as_bytes())));
    }
    let stdout = child.stdout.take();
    let stderr_tail = child
        .stderr
        .take()
        .map(|pipe| drain_tail(pipe, STDERR_TAIL_BYTES));
    control.adopt((child, job));

    let Some(stdout) = stdout else {
        control.stop();
        return Err("missing stdout pipe from opencode".to_string());
    };

    let mut session_id = req
        .session_id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let mut announced_session = !session_id.is_empty();
    let mut model = req.model.clone().unwrap_or_default();
    let mut full_text = String::new();
    let mut tokens = TokenUsage::default();

    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let Some(ev) = parse_opencode_json_line(&line) else {
            continue;
        };
        if let Some(sid) = ev.session_id {
            if session_id.is_empty() {
                session_id = sid.clone();
            }
            if !announced_session {
                announced_session = true;
                emit(&tx, RunEvent::SessionKnown(sid));
            }
        }
        if let Some(m) = ev.model {
            if m != model {
                model = m.clone();
                emit(&tx, RunEvent::Model(m));
            }
        }
        if let Some(tool) = ev.tool {
            emit(&tx, RunEvent::Status(SessionStatus::ToolUse(tool.clone())));
            emit(&tx, RunEvent::Tool(tool));
        }
        if ev.input_tokens > 0 {
            tokens.input = tokens.input.saturating_add(ev.input_tokens);
        }
        if ev.output_tokens > 0 {
            tokens.output = tokens.output.saturating_add(ev.output_tokens);
        }
        if let Some(chunk) = ev.delta {
            full_text.push_str(&chunk);
            emit(&tx, RunEvent::Delta(chunk));
        }
    }

    let exit = control.wait().map_err(|e| format!("opencode wait failed: {e}"))?;
    let duration_secs = started.elapsed().as_secs_f64();
    let stderr = stderr_tail
        .and_then(|handle| handle.join().ok())
        .map(|tail| tail.text())
        .unwrap_or_default();

    let outcome = RunOutcome::from_exit(control.is_stop_requested(), exit.success(), exit.code());
    if matches!(outcome, RunOutcome::Failed { .. }) {
        let stdout_err = (!full_text.is_empty()).then_some(full_text.as_str());
        if let Some(friendly) = classify_run_error(&stderr, stdout_err) {
            full_text = friendly;
        } else if full_text.is_empty() && !stderr.trim().is_empty() {
            full_text = stderr.trim().to_string();
        }
    }

    if session_id.is_empty() {
        session_id = openai_compat::new_native_session_id(Provider::OpenCode);
        emit(&tx, RunEvent::SessionKnown(session_id.clone()));
    }
    if model.is_empty() {
        model = "opencode".to_string();
    }
    let images = extract_png_paths(&full_text);
    let now = Utc::now();

    let _ = openai_compat::append_native_turn(
        &paths.hearth_state_dir,
        Provider::OpenCode,
        &session_id,
        &req.repo,
        req.cwd.as_deref(),
        &model,
        &req.prompt,
        &full_text,
        tokens,
        now,
    );

    let run = LedgerRun {
        run_id: format!("run-{}", now.timestamp_millis()),
        timestamp: now,
        provider: Provider::OpenCode,
        session_id,
        repo: req.repo.clone(),
        tag: req.tag.clone(),
        model,
        prompt: req.prompt.clone(),
        response_preview: truncate_clean(&full_text, 400),
        status: outcome.ledger_status("OK"),
        duration_secs,
        tokens,
        images,
        handoff_from: req.handoff_from.clone(),
        boxed: None,
    };

    let ledger = Ledger::new(paths.clone());
    let _ = ledger.append_run(&run);
    emit(&tx, RunEvent::Finished { run: run.clone(), outcome });
    Ok(RunResult { run, outcome, reply: full_text })
}

fn emit(tx: &Option<Sender<RunEvent>>, ev: RunEvent) {
    if let Some(s) = tx {
        let _ = s.send(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_mode::RunMode;

    #[test]
    fn script_shims_are_wrapped_and_plain_binaries_are_not() {
        let program = |bin: &str| {
            let c = command_for_script_or_bin(bin);
            let args: Vec<String> =
                c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            (c.get_program().to_string_lossy().into_owned(), args)
        };
        let (prog, args) = program("opencode");
        assert_eq!(prog, "opencode");
        assert!(args.is_empty());
        #[cfg(windows)]
        {
            let (prog, args) = program(r"C:\npm\opencode.CMD");
            assert_eq!(prog, r"C:\npm\opencode.CMD");
            assert!(args.is_empty());
            let (prog, args) = program(r"C:\npm\opencode.ps1");
            assert_eq!(prog, "powershell.exe");
            assert_eq!(args.last().map(String::as_str), Some(r"C:\npm\opencode.ps1"));
        }
    }

    /// What would be a second command to a shell, handed on by a script as npm writes them.
    #[cfg(windows)]
    #[test]
    fn an_argument_of_a_script_stays_one_argument() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("say.cmd");
        std::fs::write(&script, "@echo off\r\necho %*\r\n").unwrap();
        let made = tmp.path().join("made.txt");
        for quote in ["", "\""] {
            let odd = format!("a{quote} & echo x> {} & {quote}b", made.display());
            let out = command_for_script_or_bin(&script.to_string_lossy()).arg(&odd).output().unwrap();
            assert!(out.status.success() && !made.exists(), "{}", String::from_utf8_lossy(&out.stdout));
        }
    }

    #[test]
    fn build_opencode_args_includes_flags_and_respects_plan_mode() {
        let req = RunRequest {
            provider: Provider::OpenCode,
            session_id: Some("oc-123".into()),
            repo: "hearth".into(),
            cwd: Some(PathBuf::from(r"D:\code\hearth")),
            model: Some("openrouter/anthropic/claude-sonnet-4".into()),
            effort: None,
            mode: RunMode::Default,
            tag: None,
            prompt: "Summarize diff".into(),
            skip_permissions: true,
            handoff_from: None,
        };
        let args = build_opencode_args(&req);
        assert_eq!(args[0], "run");
        assert_eq!(args[1], "--format");
        assert_eq!(args[2], "json");
        assert!(args.windows(2).any(|w| w == ["-m", "openrouter/anthropic/claude-sonnet-4"]));
        assert!(args.windows(2).any(|w| w == ["-s", "oc-123"]));
        assert!(args.windows(2).any(|w| w == ["--dir", r"D:\code\hearth"]));
        assert!(args.contains(&"--auto".to_string()));
        assert!(!args.iter().any(|a| a.contains("Summarize")), "the prompt goes in on the input");

        let mut plan_req = req;
        plan_req.mode = RunMode::Plan;
        let plan_args = build_opencode_args(&plan_req);
        assert!(!plan_args.contains(&"--auto".to_string()));
    }

    #[test]
    fn parse_opencode_json_line_handles_events_and_plain_text() {
        let text_line = r#"{"type":"text","sessionID":"ses_abc","part":{"text":"Hello OpenCode"}}"#;
        let ev = parse_opencode_json_line(text_line).expect("text event");
        assert_eq!(ev.session_id.as_deref(), Some("ses_abc"));
        assert_eq!(ev.delta.as_deref(), Some("Hello OpenCode"));

        let tool_line = r#"{"type":"tool_use","sessionID":"ses_abc","part":{"tool":"read"}}"#;
        let tev = parse_opencode_json_line(tool_line).expect("tool event");
        assert_eq!(tev.tool.as_deref(), Some("read"));

        let fin_line = r#"{"type":"step_finish","sessionID":"ses_abc","part":{"tokens":{"input":80,"output":24},"model":"big-pickle"}}"#;
        let fev = parse_opencode_json_line(fin_line).expect("finish event");
        assert_eq!(fev.input_tokens, 80);
        assert_eq!(fev.output_tokens, 24);
        assert_eq!(fev.model.as_deref(), Some("big-pickle"));

        let plain = parse_opencode_json_line("raw stdout line").expect("plain fallback");
        assert_eq!(plain.delta.as_deref(), Some("raw stdout line\n"));
    }
}
