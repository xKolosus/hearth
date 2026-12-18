use crate::ledger::Ledger;
use crate::model::{
    extract_png_paths, hide_console_window, normalize_model_name, truncate_clean, LedgerRun,
    Provider, SessionRecord, SessionStatus, TokenUsage,
};
use crate::run_control::{RunControl, RunOutcome};
use crate::run_mode::RunMode;
use crate::stderr_tail::{drain_tail, STDERR_TAIL_BYTES};
use chrono::Utc;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub provider: Provider,
    pub session_id: Option<String>,
    pub repo: String,
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Default or plan mode. Plan mode drops `skip_permissions`, so it never turns into an unprompted run.
    pub mode: RunMode,
    pub tag: Option<String>,
    pub prompt: String,
    pub skip_permissions: bool,
    pub handoff_from: Option<String>,
}

/// Rejects malformed or flag-like session IDs before they reach CLI arguments or terminal launchers (S8).
pub fn validate_session_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("invalid session id length".into());
    }
    if trimmed.starts_with('-') {
        return Err("session id must not start with '-'".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("session id contains disallowed characters".into());
    }
    Ok(())
}

/// Prompts larger than this are piped over stdin instead of `-p <prompt>` to stay well clear
/// of Windows's 32,767-character CreateProcess command-line limit (S8).
const STDIN_PROMPT_THRESHOLD: usize = 12_000;

/// The arguments a run passes to its provider's CLI, after the binary: the prompt in `stream-json` print mode, the
/// session to resume, model, effort, mode, and whether to skip permission prompts.
pub(crate) fn cli_args(req: &RunRequest) -> Vec<String> {
    let via_stdin = req.prompt.len() > STDIN_PROMPT_THRESHOLD;
    let mut args: Vec<String> = if via_stdin {
        vec!["-p".into(), "--output-format".into(), "stream-json".into()]
    } else {
        vec!["-p".into(), req.prompt.clone(), "--output-format".into(), "stream-json".into()]
    };
    let resume_flag = match req.provider {
        Provider::Google => "-r",
        Provider::Anthropic => {
            // Claude Code prints stream-json in print mode only with --verbose, and
            // --include-partial-messages enables real-time token-by-token streaming deltas.
            args.push("--verbose".into());
            args.push("--include-partial-messages".into());
            "--resume"
        }
    };
    let mut flag = |name: &str, value: &Option<String>| {
        if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
            args.push(name.into());
            args.push(v.into());
        }
    };
    flag(resume_flag, &req.session_id);
    flag("--model", &req.model);
    flag("--effort", &req.effort);
    args.extend(req.mode.cli_args(req.provider).iter().map(|a| a.to_string()));
    if req.skip_permissions && req.mode.allows_skip_permissions() {
        args.push("--dangerously-skip-permissions".into());
    }
    args
}

#[derive(Debug, Clone)]
pub enum RunEvent {
    Started {
        provider: Provider,
        repo: String,
    },
    Status(SessionStatus),
    /// The CLI named the session this run belongs to (sent once, when a new session's id first appears).
    SessionKnown(String),
    /// The CLI reported the active model name for this turn.
    Model(String),
    Delta(String),
    Tool(String),
    /// The run ended: completed, failed with an exit code, or stopped by the user.
    Finished {
        run: LedgerRun,
        outcome: RunOutcome,
    },
    /// The run could not be launched or followed, so there is no ledger entry.
    Failed(String),
}

/// A finished run and how it ended.
#[derive(Debug, Clone)]
pub struct RunResult {
    pub run: LedgerRun,
    pub outcome: RunOutcome,
}

/// Format a user prompt with optional attached files (images, code, logs, PDFs, etc.)
/// so both Antigravity (`agy`) and Claude (`claude`) can inspect every attached path.
pub fn format_prompt_with_attachments(prompt: &str, attachments: &[PathBuf]) -> String {
    let trimmed = prompt.trim();
    if attachments.is_empty() {
        return trimmed.to_string();
    }
    let mut out = String::new();
    out.push_str("[Attached files — inspect these paths directly with your file/image reading tools]\n");
    for path in attachments {
        out.push_str(&format!("- {}\n", path.display()));
    }
    if !trimmed.is_empty() {
        out.push('\n');
        out.push_str(trimmed);
    }
    out
}

/// Build a compact, structured cross-provider handoff prompt carrying the full
/// session ID, resume command, lifecycle state, user session notes, latest output,
/// and any generated image paths from one provider to the other.
pub fn build_handoff_prompt(source: &SessionRecord, user_instruction: &str) -> String {
    let mut out = String::new();
    let lifecycle = source.lifecycle(Utc::now()).label();
    let resume_hint = match source.provider {
        Provider::Google => format!("agy -r {}", source.id),
        Provider::Anthropic => format!("claude --resume {}", source.id),
    };
    out.push_str(&format!(
        "[Hearth Handoff from {} ({}) | repo: {} | session: {} | state: {}]\n",
        source.provider.label(),
        source.model,
        source.repo,
        source.short_id(),
        lifecycle,
    ));
    out.push_str(&format!("Session ID: {} (resume: `{}`)\n", source.id, resume_hint));
    if let Some(br) = &source.branch {
        out.push_str(&format!("Branch: {br}\n"));
    }
    if !source.notes.trim().is_empty() {
        out.push_str("\nSession notes:\n");
        out.push_str(source.notes.trim());
        out.push('\n');
    }
    if !source.last_message.is_empty() {
        out.push_str("\nLatest output from source session:\n");
        out.push_str(&source.last_message);
        out.push('\n');
    }
    if !source.images.is_empty() {
        out.push_str("\nReferenced / generated image files:\n");
        for img in source.images.iter().take(6) {
            out.push_str(&format!("- {}\n", img.display()));
        }
    }
    out.push_str("\nTask for you:\n");
    out.push_str(user_instruction.trim());
    out
}

/// Execute a prompt against `agy` (Google) or `claude` (Anthropic) using their
/// official non-interactive `stream-json` interfaces, emitting live `RunEvent`s
/// and recording exact timing + token usage into `Ledger`.
pub fn execute_run(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
) -> Result<LedgerRun, String> {
    execute_run_with_control(req, ledger, events, &RunControl::new()).map(|result| result.run)
}

/// [`execute_run`] that `control` can stop from another thread; a stopped run ends with
/// [`RunOutcome::StoppedByUser`].
pub fn execute_run_with_control(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<RunResult, String> {
    let result = run_to_end(req, ledger, events.clone(), control);
    // Every way a run can end sends one last event, so a front end never shows it running for ever.
    if let Err(msg) = &result {
        send(&events, RunEvent::Failed(msg.clone()));
    }
    result
}

fn run_to_end(
    req: RunRequest,
    ledger: &Ledger,
    events: Option<Sender<RunEvent>>,
    control: &RunControl,
) -> Result<RunResult, String> {
    let started = Instant::now();
    if let Some(sid) = req.session_id.as_deref().filter(|s| !s.is_empty()) {
        validate_session_id(sid)?;
    }
    send(&events, RunEvent::Started {
        provider: req.provider,
        repo: req.repo.clone(),
    });
    send(&events, RunEvent::Status(SessionStatus::Answering));

    let name = req.provider.cli_name();
    let bin = crate::config::resolve_binary(name)
        .unwrap_or_else(|| if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
    let mut cmd = Command::new(bin);
    cmd.args(cli_args(&req));

    if let Some(dir) = &req.cwd {
        if dir.is_dir() {
            cmd.current_dir(dir);
        }
    }
    let via_stdin = req.prompt.len() > STDIN_PROMPT_THRESHOLD;
    cmd.stdin(if via_stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch {}: {e}", req.provider.cli_name()))?;
    if via_stdin {
        if let Some(mut stdin_pipe) = child.stdin.take() {
            let prompt_bytes = req.prompt.as_bytes().to_vec();
            std::thread::spawn(move || {
                use std::io::Write;
                let _ = stdin_pipe.write_all(&prompt_bytes);
                let _ = stdin_pipe.flush();
            });
        }
    }
    let stdout = child.stdout.take();
    // stderr is read on its own thread: left unread, a chatty run fills the pipe and hangs for ever.
    let stderr_tail = child.stderr.take().map(|pipe| drain_tail(pipe, STDERR_TAIL_BYTES));
    control.adopt(child);
    let Some(stdout) = stdout else {
        control.stop();
        return Err("missing stdout pipe".to_string());
    };
    let reader = BufReader::new(stdout);

    let mut session_id = req.session_id.clone().unwrap_or_default();
    let mut model = req.model.clone().unwrap_or_default();
    let mut final_response = String::new();
    let mut streamed_text = String::new();
    let mut tokens = TokenUsage::default();
    let mut status_label = String::from("SUCCESS");
    let mut images: Vec<PathBuf> = Vec::new();
    let mut saw_partial_delta = false;

    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            // Capture session/conversation id
            if let Some(cid) = v
                .get("conversation_id")
                .or_else(|| v.get("session_id"))
                .and_then(|x| x.as_str())
            {
                if !cid.is_empty() && cid != session_id {
                    session_id = cid.to_string();
                    send(&events, RunEvent::SessionKnown(session_id.clone()));
                }
            }
            if let Some(m) = v
                .get("model")
                .or_else(|| v.pointer("/message/model"))
                .or_else(|| v.pointer("/event/message/model"))
                .and_then(|x| x.as_str())
            {
                if !m.is_empty() {
                    let normalized = normalize_model_name(m);
                    if normalized != model {
                        model = normalized.clone();
                        send(&events, RunEvent::Model(normalized));
                    }
                }
            }

            // Real-time Claude partial message stream events (`--include-partial-messages`)
            if v.get("type").and_then(|x| x.as_str()) == Some("stream_event") {
                if let Some(ev) = v.get("event") {
                    let ev_type = ev.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    if ev_type == "content_block_delta" {
                        if let Some(t) = ev.pointer("/delta/text").and_then(|x| x.as_str()) {
                            if !t.is_empty() {
                                saw_partial_delta = true;
                                streamed_text.push_str(t);
                                send(&events, RunEvent::Delta(t.to_string()));
                            }
                        }
                    } else if ev_type == "content_block_start" {
                        if ev.pointer("/content_block/type").and_then(|x| x.as_str()) == Some("tool_use") {
                            if let Some(name) = ev.pointer("/content_block/name").and_then(|x| x.as_str()) {
                                send(&events, RunEvent::Tool(name.to_string()));
                                send(&events, RunEvent::Status(SessionStatus::ToolUse(name.to_string())));
                            }
                        }
                    }
                }
            }

            // Streamed text chunks (works for both agy and claude stream-json envelopes)
            if let Some(delta) = v
                .get("delta")
                .or_else(|| v.get("text"))
                .or_else(|| v.pointer("/content/text"))
                .and_then(|x| x.as_str())
            {
                if !delta.is_empty() {
                    streamed_text.push_str(delta);
                    send(&events, RunEvent::Delta(delta.to_string()));
                }
            }

            // Claude assistant message blocks inside stream-json (skip duplicate text when partial deltas already streamed)
            if let Some(arr) = v.pointer("/message/content").and_then(|x| x.as_array()) {
                for item in arr {
                    let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    if kind == "text" {
                        if !saw_partial_delta {
                            if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                                streamed_text.push_str(t);
                                send(&events, RunEvent::Delta(t.to_string()));
                            }
                        }
                    } else if kind == "tool_use" {
                        if let Some(name) = item.get("name").and_then(|x| x.as_str()) {
                            send(&events, RunEvent::Tool(name.to_string()));
                            send(&events, RunEvent::Status(SessionStatus::ToolUse(name.to_string())));
                        }
                    }
                }
                // Reset per assistant turn so multi-turn tool-use replies still stream cleanly.
                saw_partial_delta = false;
            }

            // Tool events in agy stream-json
            if let Some(tool) = v
                .get("tool_name")
                .or_else(|| v.pointer("/tool_call/name"))
                .and_then(|x| x.as_str())
            {
                send(&events, RunEvent::Tool(tool.to_string()));
                send(&events, RunEvent::Status(SessionStatus::ToolUse(tool.to_string())));
            }

            // Final envelope response text
            if let Some(resp) = v
                .get("response")
                .or_else(|| v.get("result"))
                .and_then(|x| x.as_str())
            {
                if !resp.is_empty() {
                    final_response = resp.to_string();
                }
            }
            if let Some(st) = v.get("status").and_then(|x| x.as_str()) {
                status_label = st.to_string();
            }

            // Token usage object (both agy & claude conventions)
            if let Some(u) = v.get("usage").or_else(|| v.pointer("/message/usage")) {
                let inp = u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                let out = u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                let thk = u.get("thinking_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
                let cr = u
                    .get("cache_read_tokens")
                    .or_else(|| u.get("cache_read_input_tokens"))
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                let cc = u
                    .get("cache_creation_input_tokens")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0);
                let parsed = TokenUsage {
                    input: inp,
                    output: out,
                    thinking: thk,
                    cache_read: cr,
                    cache_creation: cc,
                };
                if parsed.total() > 0 {
                    // Use the latest authoritative total if larger (final result envelope)
                    if parsed.total() >= tokens.total() {
                        tokens = parsed;
                    }
                }
            }

            for p in extract_png_paths(trimmed) {
                if !images.contains(&p) {
                    images.push(p);
                }
            }
        } else {
            streamed_text.push_str(trimmed);
            streamed_text.push('\n');
            send(&events, RunEvent::Delta(format!("{trimmed}\n")));
        }
    }

    let exit = control.wait().map_err(|e| format!("wait failed: {e}"))?;
    let duration_secs = started.elapsed().as_secs_f64();
    let stderr = stderr_tail
        .and_then(|handle| handle.join().ok())
        .map(|tail| tail.text())
        .unwrap_or_default();

    let outcome = RunOutcome::from_exit(control.is_stop_requested(), exit.success(), exit.code());
    status_label = outcome.ledger_status(&status_label);
    if matches!(outcome, RunOutcome::Failed { .. })
        && final_response.is_empty()
        && streamed_text.is_empty()
        && !stderr.trim().is_empty()
    {
        final_response = stderr.trim().to_string();
    }

    let full_text = if !final_response.is_empty() {
        final_response
    } else {
        streamed_text
    };
    for p in extract_png_paths(&full_text) {
        if !images.contains(&p) {
            images.push(p);
        }
    }

    if model.is_empty() {
        model = req.provider.cli_name().to_string();
    }

    let run = LedgerRun {
        run_id: format!("run-{}", Utc::now().timestamp_millis()),
        timestamp: Utc::now(),
        provider: req.provider,
        session_id,
        repo: req.repo,
        tag: req.tag,
        model,
        prompt: req.prompt,
        response_preview: truncate_clean(&full_text, 400),
        status: status_label,
        duration_secs,
        tokens,
        images,
        handoff_from: req.handoff_from,
    };

    let _ = ledger.append_run(&run);
    send(&events, RunEvent::Finished {
        run: run.clone(),
        outcome,
    });
    Ok(RunResult { run, outcome })
}

/// Open an interactive terminal session for a given provider & session ID (Windows PowerShell / WezTerm).
pub fn launch_interactive_terminal(session: &SessionRecord) -> Result<(), String> {
    validate_session_id(&session.id)?;
    let bin_name = session.provider.cli_name();
    let bin = crate::config::resolve_binary(bin_name)
        .unwrap_or_else(|| if cfg!(windows) { format!("{bin_name}.exe") } else { bin_name.to_string() });
    let resume_flag = match session.provider {
        Provider::Google => "-r",
        Provider::Anthropic => "--resume",
    };
    let args: Vec<String> = vec![bin, resume_flag.into(), session.id.clone()];

    #[cfg(windows)]
    {
        // Prefer configured WezTerm (or default D:\tools\wezterm), otherwise fall back to cmd/PowerShell safely.
        let cfg = crate::config::HearthConfig::load(&crate::paths::HearthPaths::discover());
        let wez = PathBuf::from(&cfg.wezterm_path);
        let wez = if wez.is_file() {
            wez
        } else {
            PathBuf::from(r"D:\tools\wezterm\wezterm-gui.exe")
        };
        let mut cmd = if wez.is_file() {
            let mut c = Command::new(wez);
            c.arg("start");
            if let Some(dir) = &session.cwd {
                if dir.is_dir() {
                    c.args(["--cwd", &dir.to_string_lossy()]);
                }
            }
            c.arg("--");
            for a in &args {
                c.arg(a);
            }
            c
        } else {
            // Safe PowerShell invocation: quote the executable path and pass validated literal args.
            let esc = |s: &str| format!("'{}'", s.replace('\'', "''"));
            let script = format!("& {} {} {}", esc(&args[0]), esc(&args[1]), esc(&args[2]));
            let mut c = Command::new("powershell.exe");
            c.args(["-NoExit", "-Command", &script]);
            if let Some(dir) = &session.cwd {
                if dir.is_dir() {
                    c.current_dir(dir);
                }
            }
            c
        };
        cmd.spawn()
            .map_err(|e| format!("failed to launch terminal: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        Err("interactive terminal launch is only wired for Windows today".into())
    }
}

fn send(tx: &Option<Sender<RunEvent>>, ev: RunEvent) {
    if let Some(s) = tx {
        let _ = s.send(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(provider: Provider, mode: RunMode, skip_permissions: bool) -> RunRequest {
        RunRequest {
            provider,
            session_id: Some("sid-1".into()),
            repo: "hearth".into(),
            cwd: None,
            model: Some("opus".into()),
            effort: Some("high".into()),
            mode,
            tag: None,
            prompt: "hello".into(),
            skip_permissions,
            handoff_from: None,
        }
    }

    fn args(req: &RunRequest) -> Vec<String> {
        cli_args(req)
    }

    fn has_pair(args: &[String], a: &str, b: &str) -> bool {
        args.windows(2).any(|w| w[0] == a && w[1] == b)
    }

    #[test]
    fn claude_plan_mode_adds_permission_mode_plan() {
        let a = args(&request(Provider::Anthropic, RunMode::Plan, false));
        assert!(has_pair(&a, "--permission-mode", "plan"), "{a:?}");
        assert!(!a.iter().any(|x| x == "--mode"));
    }

    #[test]
    fn agy_plan_mode_adds_mode_plan() {
        let a = args(&request(Provider::Google, RunMode::Plan, false));
        assert!(has_pair(&a, "--mode", "plan"), "{a:?}");
        assert!(!a.iter().any(|x| x == "--permission-mode"));
    }

    #[test]
    fn the_default_mode_adds_no_mode_flag() {
        for provider in [Provider::Anthropic, Provider::Google] {
            let a = args(&request(provider, RunMode::Default, false));
            assert!(!a.iter().any(|x| x == "--mode" || x == "--permission-mode"), "{a:?}");
        }
    }

    #[test]
    fn plan_mode_never_skips_permissions_even_when_auto_approve_is_on() {
        for provider in [Provider::Anthropic, Provider::Google] {
            let plan = args(&request(provider, RunMode::Plan, true));
            assert!(!plan.iter().any(|x| x == "--dangerously-skip-permissions"), "{plan:?}");
            let default = args(&request(provider, RunMode::Default, true));
            assert!(default.iter().any(|x| x == "--dangerously-skip-permissions"));
            let ask = args(&request(provider, RunMode::Default, false));
            assert!(!ask.iter().any(|x| x == "--dangerously-skip-permissions"));
        }
    }

    #[test]
    fn model_effort_and_resume_reach_each_cli() {
        let claude = args(&request(Provider::Anthropic, RunMode::Default, false));
        assert_eq!(
            &claude[..6],
            &["-p", "hello", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]
        );
        assert!(has_pair(&claude, "--resume", "sid-1"));
        assert!(has_pair(&claude, "--model", "opus"));
        assert!(has_pair(&claude, "--effort", "high"));

        let agy = args(&request(Provider::Google, RunMode::Default, false));
        assert_eq!(&agy[..4], &["-p", "hello", "--output-format", "stream-json"]);
        assert!(has_pair(&agy, "-r", "sid-1"));
        assert!(has_pair(&agy, "--model", "opus"));
        assert!(has_pair(&agy, "--effort", "high"));

        // Large prompts (>12 KB) omit the inline prompt arg and pipe via stdin (S8).
        let mut big = request(Provider::Anthropic, RunMode::Default, false);
        big.prompt = "x".repeat(15_000);
        let big_args = args(&big);
        assert_eq!(big_args[0], "-p");
        assert_eq!(big_args[1], "--output-format");
    }

    #[test]
    fn blank_model_effort_and_session_add_no_flags() {
        let mut req = request(Provider::Anthropic, RunMode::Default, false);
        req.session_id = Some(String::new());
        req.model = None;
        req.effort = Some(String::new());
        let a = args(&req);
        assert!(!a.iter().any(|x| x == "--resume" || x == "--model" || x == "--effort"), "{a:?}");
    }

    #[test]
    fn session_id_validation_blocks_flags_and_shell_metacharacters() {
        assert!(validate_session_id("a3ea2d32-4f48-41c9-84d4-047ef816f03d").is_ok());
        assert!(validate_session_id("local_933d60f0").is_ok());
        assert!(validate_session_id("").is_err());
        assert!(validate_session_id("--dangerously-skip-permissions").is_err());
        assert!(validate_session_id("abc; calc").is_err());
        assert!(validate_session_id("id\nwhoami").is_err());
    }
}
