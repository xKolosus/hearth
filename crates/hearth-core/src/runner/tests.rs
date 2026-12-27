use super::stream::StreamAccumulator;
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
fn a_command_is_known_whatever_unseen_stands_before_it() {
    for command in ["/", "/model fig-2", " \n\t/model", "\u{feff}/teamwork", "\u{200b}/model", "\u{feff} \u{200b}\u{2060}/x"] {
        assert!(is_slash_command(command), "{command:?}");
    }
    for text in ["", "\u{feff}", "src/main.rs", "look at /etc", "\u{feff}a /b"] {
        assert!(!is_slash_command(text), "{text:?}");
    }
    assert_eq!(command_in("\u{feff} /teamwork go"), Some("teamwork go"));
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
        assert!(
            !a.iter().any(|x| x == "--mode" || x == "--permission-mode"),
            "{a:?}"
        );
    }
}

#[test]
fn plan_mode_never_skips_permissions_even_when_auto_approve_is_on() {
    for provider in [Provider::Anthropic, Provider::Google] {
        let plan = args(&request(provider, RunMode::Plan, true));
        assert!(
            !plan.iter().any(|x| x == "--dangerously-skip-permissions"),
            "{plan:?}"
        );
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
        &[
            "-p",
            "hello",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages"
        ]
    );
    assert!(has_pair(&claude, "--resume", "sid-1"));
    assert!(has_pair(&claude, "--model", "opus"));
    assert!(has_pair(&claude, "--effort", "high"));

    let agy = args(&request(Provider::Google, RunMode::Default, false));
    assert_eq!(&agy[..3], &["--prompt=hello", "--output-format", "stream-json"]);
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
    assert!(
        !a.iter()
            .any(|x| x == "--resume" || x == "--model" || x == "--effort"),
        "{a:?}"
    );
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

#[test]
fn stream_accumulator_parses_deltas_tools_and_usage() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(
        r#"{"session_id":"sess-42","model":"claude-opus-4-6","type":"stream_event","event":{"type":"content_block_delta","delta":{"text":"Hi "}}}"#,
        &events,
    );
    acc.ingest_line(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi "},{"type":"tool_use","name":"Read"}],"usage":{"input_tokens":100,"output_tokens":20}}}"#,
        &events,
    );
    acc.ingest_line(r#"{"result":"Done","status":"SUCCESS"}"#, &events);

    assert_eq!(acc.session_id, "sess-42");
    assert_eq!(acc.model, "Claude Opus 4.6");
    assert_eq!(acc.streamed_text, "Hi ");
    assert_eq!(acc.final_response, "Done");
    assert_eq!(acc.tokens.total(), 120);

    let collected: Vec<RunEvent> = rx.try_iter().collect();
    assert!(collected
        .iter()
        .any(|e| matches!(e, RunEvent::SessionKnown(id) if id == "sess-42")));
    assert!(collected
        .iter()
        .any(|e| matches!(e, RunEvent::Tool(name) if name == "Read")));
}

/// The shape `agy -p <prompt> --output-format stream-json` prints, captured from a real run on 20 Dec 2026 (the tool
/// list shortened, the reply cut to three deltas): every record sits inside an envelope named by its `event`.
const AGY_STREAM_JSON: &str = r#"{"event":"init","conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","init":{"cwd":"C:\\scratch","tools":["run_command","view_file"],"permission_mode":"always-proceed"}}
{"event":"step_update","step_update":{"conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","step_index":0,"state":"DONE","step_type":"user_input"}}
{"event":"step_update","step_update":{"conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"It looks lik"}}
{"event":"step_update","step_update":{"conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"e you meant `/help`."}}
{"event":"step_update","step_update":{"conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"\n","duration_seconds":9.1051566,"usage":{"input_tokens":12026,"output_tokens":725,"thinking_tokens":403,"cache_read_tokens":0,"total_tokens":12751}}}
{"event":"result","result":{"conversation_id":"58e0a03b-f688-4e3a-8aed-19e0593b89eb","status":"SUCCESS","response":"It looks like you meant `/help`.\n","duration_seconds":20.7378312,"num_turns":1,"usage":{"input_tokens":12026,"output_tokens":725,"thinking_tokens":403,"cache_read_tokens":0,"total_tokens":12751}}}"#;

#[test]
fn agy_stream_json_gives_the_reply_the_session_and_the_usage() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    for line in AGY_STREAM_JSON.lines() {
        acc.ingest_line(line, &events);
    }
    assert_eq!(acc.session_id, "58e0a03b-f688-4e3a-8aed-19e0593b89eb");
    assert_eq!(acc.streamed_text, "It looks like you meant `/help`.\n", "the deltas stream as they come");
    assert_eq!(acc.final_response, "It looks like you meant `/help`.\n", "the result's response is the reply");
    assert_eq!(acc.status_label, "SUCCESS");
    let t = &acc.tokens;
    assert_eq!((t.input, t.output, t.cache_read), (12026, 725, 0), "the kinds as agy reported them");
    assert_eq!(t.total(), 12751, "agy's total_tokens: its 403 thinking tokens are inside output, not added on top");
    assert_eq!(t.thinking, 0);
    assert_eq!(acc.error, None);

    let collected: Vec<RunEvent> = rx.try_iter().collect();
    let deltas: String =
        collected.iter().filter_map(|e| if let RunEvent::Delta(d) = e { Some(d.as_str()) } else { None }).collect();
    assert_eq!(deltas, "It looks like you meant `/help`.\n");
    let known = collected.iter().filter(|e| matches!(e, RunEvent::SessionKnown(_))).count();
    assert_eq!(known, 1, "the session is named once");
}

#[test]
fn an_agy_result_without_deltas_still_gives_the_reply_and_the_usage() {
    // `--output-format json` prints the result record alone; a run that streamed nothing ends the same way.
    let mut acc = StreamAccumulator::new("given".into(), String::new());
    acc.ingest_line(
        r#"{"event":"result","result":{"conversation_id":"c-1","status":"SUCCESS","response":"Done.","usage":{"input_tokens":10,"output_tokens":2}}}"#,
        &None,
    );
    assert_eq!((acc.session_id.as_str(), acc.final_response.as_str()), ("c-1", "Done."));
    assert_eq!(acc.tokens.total(), 12);
    assert!(acc.streamed_text.is_empty());
}

#[test]
fn thinking_beyond_the_other_kinds_counts_toward_agys_total() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(
        r#"{"event":"result","result":{"status":"SUCCESS","response":"ok","usage":{"input_tokens":100,"output_tokens":20,"thinking_tokens":50,"cache_read_tokens":30,"total_tokens":180}}}"#,
        &None,
    );
    let t = &acc.tokens;
    assert_eq!((t.input, t.output, t.cache_read, t.thinking), (100, 20, 30, 30));
    assert_eq!(t.total(), 180);
    // Without a total, the kinds are summed as before.
    let mut plain = StreamAccumulator::new(String::new(), String::new());
    plain.ingest_line(r#"{"usage":{"input_tokens":1,"output_tokens":2,"thinking_tokens":3}}"#, &None);
    assert_eq!(plain.tokens.total(), 6);
}

#[test]
fn an_agy_error_event_with_a_text_payload_ends_the_run_as_an_error() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    for line in AGY_STREAM_JSON.lines().take(3) {
        acc.ingest_line(line, &None);
    }
    acc.ingest_line(r#"{"event":"error","error":"RESOURCE_EXHAUSTED: weekly quota used up"}"#, &None);
    assert_eq!(acc.error.as_deref(), Some("RESOURCE_EXHAUSTED: weekly quota used up"));
    acc.surface_error();
    assert_eq!(acc.status_label, "ERROR");
    assert_eq!(acc.final_response, "agy error: RESOURCE_EXHAUSTED: weekly quota used up");
    let error = crate::engine::run_error(&acc.status_label, &acc.final_response);
    assert_eq!(error.as_deref(), Some("ERROR: agy error: RESOURCE_EXHAUSTED: weekly quota used up"));
}

#[test]
fn an_agy_error_object_or_a_results_error_text_is_kept_too() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(r#"{"event":"error","error":{"message":"model unavailable","code":503}}"#, &None);
    assert_eq!(acc.error.as_deref(), Some("model unavailable"));
    let mut result = StreamAccumulator::new(String::new(), String::new());
    result.ingest_line(
        r#"{"event":"result","result":{"status":"ERROR","response":"partial","error":"stream dropped","finished_reason":"error"}}"#,
        &None,
    );
    result.surface_error();
    assert_eq!((result.status_label.as_str(), result.final_response.as_str()), ("ERROR", "agy error: stream dropped\n\npartial"));
    // A record with an empty or null error is no error.
    let mut fine = StreamAccumulator::new(String::new(), String::new());
    fine.ingest_line(r#"{"event":"result","result":{"status":"SUCCESS","response":"ok","error":null}}"#, &None);
    fine.ingest_line(r#"{"event":"step_update","step_update":{"error":"","text_delta":"x"}}"#, &None);
    fine.surface_error();
    assert_eq!((fine.error, fine.status_label.as_str(), fine.final_response.as_str()), (None, "SUCCESS", "ok"));
}

#[test]
fn a_claude_stream_event_is_not_mistaken_for_an_agy_envelope() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"text":"Hi"}},"session_id":"s-1"}"#,
        &None,
    );
    acc.ingest_line(r#"{"type":"result","result":"Hi","session_id":"s-1","usage":{"input_tokens":3,"output_tokens":1}}"#, &None);
    assert_eq!((acc.streamed_text.as_str(), acc.final_response.as_str()), ("Hi", "Hi"));
    assert_eq!((acc.session_id.as_str(), acc.tokens.total()), ("s-1", 4));
}

#[test]
fn classify_run_error_detects_quota_and_rate_limit_signatures() {
    for sig in [
        "Error: rate limit exceeded",
        "rate_limit_error from API",
        "You hit your weekly limit",
        "Usage limit reached; resets at 18:00",
        "You have hit your limit for today",
        "HTTP 429 Too Many Requests",
        "API overloaded, please retry",
        "Your credit balance is too low",
        "insufficient_quota: upgrade plan",
    ] {
        assert!(classify_run_error(sig, None).is_some(), "missed: {sig}");
    }
    assert!(classify_run_error("ok stderr", Some("429 Too Many Requests")).is_some());
    assert!(classify_run_error("syntax error on line 3", None).is_none());
    assert!(classify_run_error("", None).is_none());
}

mod guard {
    use super::super::*;
    use crate::db::HearthDb;
    use crate::session_guard::{held_by_hearth, try_lock};
    use std::path::Path;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn paths(root: &Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: root.join("agy").join("brain"),
            claude_projects_dir: root.join("claude").join("projects"),
            hearth_state_dir: root.join("hearth"),
            code_roots: Vec::new(),
        }
    }

    fn resume(session: Option<&str>) -> RunRequest {
        RunRequest {
            provider: Provider::Anthropic,
            session_id: session.map(str::to_string),
            repo: "hearth".into(),
            cwd: None,
            model: None,
            effort: None,
            mode: RunMode::Default,
            tag: None,
            prompt: "look at the diff".into(),
            skip_permissions: false,
            handoff_from: None,
        }
    }

    fn never_runs(_: RunRequest, _: Option<Sender<RunEvent>>) -> Result<RunResult, String> {
        panic!("a refused run must not start")
    }

    /// Waits up to 2 s for `cond`.
    fn soon(cond: impl Fn() -> bool) -> bool {
        (0..200).any(|_| cond() || {
            std::thread::sleep(Duration::from_millis(10));
            false
        })
    }

    #[test]
    fn a_woken_turns_claim_reads_the_mail_signs_and_a_persons_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        // An empty registry (so no process list is read) and a transcript written just now: open only by a sign
        // that the mail check alone reads.
        std::fs::create_dir_all(p.claude_sessions_dir()).unwrap();
        let transcript = tmp.path().join("sid-fresh-0001.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let sid = "sid-fresh-0001";
        let when_open = WhenOpen::Mail { transcript: Some(transcript) };
        let err = guarded(resume(Some(sid)), &p, None, when_open, never_runs).unwrap_err();
        assert_eq!(err, "sid-fres is open in another process (its transcript was written in the last 2 minutes); not sent");
        let err = guarded(resume(Some(sid)), &p, None, WhenOpen::Queue, |_, _| Err("ran".to_string())).unwrap_err();
        assert_eq!(err, "ran", "a person's resume is not stopped by a fresh transcript");
    }

    #[test]
    fn an_open_session_is_queued_for_a_person_and_refused_for_a_woken_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let sid = "sid-busy-0001";
        let _held = try_lock(&p.hearth_state_dir, sid, (777, None)).unwrap();
        let (tx, rx) = channel();
        let err = guarded(resume(Some(sid)), &p, Some(tx), WhenOpen::Queue, never_runs).unwrap_err();
        assert_eq!(err, "sid-busy is open in another process (pid 777); your message waits in its inbox, and it reads it at its next turn");
        assert!(matches!(rx.try_recv(), Ok(RunEvent::Failed(m)) if m == err), "the front end is told");
        let err = guarded(resume(Some(sid)), &p, None, WhenOpen::Mail { transcript: None }, never_runs).unwrap_err();
        assert_eq!(err, "sid-busy is open in another process (pid 777); not sent");
        let inbox = HearthDb::open(&p).unwrap().read_inbox(sid, false, false, Utc::now()).unwrap();
        assert_eq!(inbox.len(), 1, "only the person's send was queued");
        assert_eq!(inbox[0].body, "look at the diff");
        // Another agent's task is not put there as if the person had written it.
        let task = RunRequest { tag: Some(HAND_OVER_TAG.into()), ..resume(Some(sid)) };
        assert_eq!((sent_by(&task), sent_by(&resume(Some(sid)))), (WhenOpen::Refuse, WhenOpen::QueueAsPerson));
        assert!(guarded(task, &p, None, WhenOpen::Refuse, never_runs).unwrap_err().ends_with("not sent"));
        assert_eq!(HearthDb::open(&p).unwrap().read_inbox(sid, false, false, Utc::now()).unwrap().len(), 1);
    }

    #[test]
    fn a_new_session_is_claimed_once_its_id_is_known_and_freed_when_the_run_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let state = p.hearth_state_dir.clone();
        let (tx, rx) = channel();
        let err = guarded(resume(None), &p, Some(tx), WhenOpen::Queue, |_, events| {
            let events = events.unwrap();
            events.send(RunEvent::SessionKnown("new-session-0001".into())).unwrap();
            assert!(soon(|| held_by_hearth(&state, "new-session-0001")), "claimed as soon as it is known");
            Err("boom".into())
        })
        .unwrap_err();
        assert_eq!(err, "boom");
        assert!(!held_by_hearth(&p.hearth_state_dir, "new-session-0001"), "freed when the run ended");
        assert!(matches!(rx.recv(), Ok(RunEvent::SessionKnown(s)) if s == "new-session-0001"));
        assert!(matches!(rx.recv(), Ok(RunEvent::Failed(m)) if m == "boom"));
    }

    #[test]
    fn the_claim_is_let_go_before_the_last_event_so_a_follow_up_finds_the_session_free() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(tmp.path());
        let sid = "sid-free-0001";
        let (tx, rx) = channel();
        let state = p.hearth_state_dir.clone();
        // A front end that sends its queued follow-up the moment the run reports its end.
        let follow_up = std::thread::spawn(move || loop {
            if let Ok(RunEvent::Failed(_)) = rx.recv() {
                return held_by_hearth(&state, sid);
            }
        });
        let state = p.hearth_state_dir.clone();
        let _ = guarded(resume(Some(sid)), &p, Some(tx), WhenOpen::Queue, |_, events| {
            assert!(held_by_hearth(&state, sid), "held while it runs");
            events.unwrap().send(RunEvent::Failed("done".into())).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            Err("done".into())
        });
        assert!(!follow_up.join().unwrap(), "the follow-up was not refused by our own claim");
    }
}

#[test]
fn a_claude_turn_that_asks_takes_its_prompt_on_its_input() {
    let mut req = request(Provider::Anthropic, RunMode::Default, false);
    let a = asking_cli_args(&req);
    assert_eq!(a[..3], ["-p", "--output-format", "stream-json"], "{a:?}");
    assert!(!a.iter().any(|x| x == "hello" || x.is_empty()), "{a:?}");
    assert!(has_pair(&a, "--input-format", "stream-json") && has_pair(&a, "--permission-prompt-tool", "stdio"), "{a:?}");
    assert!(has_pair(&a, "--resume", "sid-1") && has_pair(&a, "--model", "opus"), "{a:?}");
    req.prompt = "x".repeat(STDIN_PROMPT_THRESHOLD + 1);
    assert_eq!(asking_cli_args(&req), a, "a long prompt changes nothing");
    assert!(!RunControl::new().can_answer() && RunControl::answering().clone().can_answer());
    let pasted = crate::pasted_dir().display().to_string();
    assert!(!a.contains(&"--add-dir".to_string()));
    req.prompt = format!("[Attached files]\n- {pasted}\\paste-1.png\n\nlook");
    assert!(has_pair(&asking_cli_args(&req), "--add-dir", &pasted) && has_pair(&cli_args(&req), "--add-dir", &pasted));
}

/// Against the real CLI, in an empty folder: `cargo test -p hearth-core --lib live_claude -- --ignored`. It spends a
/// little of the Claude plan, so it is run by hand when Claude Code or this protocol changes.
#[test]
#[ignore = "starts Claude Code"]
fn live_claude_asks_and_takes_the_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: vec![],
    };
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let req = RunRequest {
        session_id: None,
        cwd: Some(cwd.clone()),
        model: Some("claude-haiku-5-5".into()),
        effort: None,
        prompt: "Ask me one question with AskUserQuestion: which word, with the options alpha and beta. Then use the Write tool to \
                 create word.txt with exactly my answer, and say done."
            .into(),
        ..request(Provider::Anthropic, RunMode::Default, false)
    };
    let control = RunControl::answering();
    let (tx, rx) = channel();
    let answering = control.clone();
    let person = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for event in rx {
            if let RunEvent::Asked(ask) = event {
                let reply = match &ask.kind {
                    AskKind::Questions(q) => AskReply::Answers(vec!["gamma".into(); q.len()]),
                    _ => AskReply::Allow,
                };
                seen.push(ask.wants.clone());
                assert!(answering.answer(&ask, &reply));
            }
        }
        seen
    });
    let done = execute_run_with_control(req, &Ledger::new(paths), Some(tx), &control).unwrap();
    let seen = person.join().unwrap();
    assert_eq!(done.outcome, RunOutcome::Completed, "{}", done.reply);
    assert_eq!(seen.first().map(String::as_str), Some("ask you something"), "{seen:?}");
    assert!(seen.iter().any(|w| w == "write word.txt"), "{seen:?}");
    assert_eq!(std::fs::read_to_string(cwd.join("word.txt")).unwrap().trim(), "gamma");
    println!("session {} · {:?} · {:.1}s", done.run.session_id, seen, done.run.duration_secs);
}

/// As above, by hand. A message sent while it works is read within the turn; one sent at the turn's last moment is not lost.
#[test]
#[ignore = "starts Claude Code"]
fn live_claude_takes_a_message_while_it_works() {
    let tmp = tempfile::tempdir().unwrap();
    let mut paths = HearthPaths::discover();
    paths.hearth_state_dir = tmp.path().join("state");
    let req = RunRequest {
        session_id: None,
        cwd: Some(tmp.path().to_path_buf()),
        model: Some("claude-haiku-5-5".into()),
        effort: None,
        prompt: "Run `sleep 4` with Bash, then run it once more in a separate call, then say in one sentence what you did.".into(),
        ..request(Provider::Anthropic, RunMode::Default, false)
    };
    let control = RunControl::answering();
    let (tx, rx) = channel();
    let person_control = control.clone();
    let person = std::thread::spawn(move || {
        let (mut said, mut heard) = (false, Vec::new());
        for event in rx {
            match event {
                RunEvent::Asked(ask) => assert!(person_control.answer(&ask, &AskReply::AllowForTurn)),
                RunEvent::Tool(_) if !said => said = person_control.say("22222222-2222-4222-8222-222222222222", "End your sentence with the word PINEAPPLE."),
                RunEvent::Delta(d) => assert!(!d.contains("End your sentence"), "what was sent is not the answer"),
                RunEvent::Heard(id) => heard.push(id),
                _ => {}
            }
        }
        heard
    });
    let done = execute_run_with_control(req, &Ledger::new(paths), Some(tx), &control).unwrap();
    assert_eq!(person.join().unwrap().len(), 1);
    assert_eq!(done.outcome, RunOutcome::Completed, "{}", done.reply);
    assert!(done.reply.contains("PINEAPPLE"), "{}", done.reply);
    println!("session {} · {:.1}s · {}", done.run.session_id, done.run.duration_secs, done.reply);
}

/// As above, by hand: `cargo test -p hearth-core --lib live_claude -- --ignored`. A conversation that began in a terminal,
/// and says so, shows a picture once it goes on in Hearth.
#[test]
#[ignore = "starts Claude Code"]
fn live_claude_shows_a_picture_in_a_conversation_from_a_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let mut paths = HearthPaths::discover();
    paths.hearth_state_dir = tmp.path().join("state");
    let cwd = tmp.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let ask = |session: Option<String>, prompt: &str, control: &RunControl| {
        let req = RunRequest {
            session_id: session,
            cwd: Some(cwd.clone()),
            model: Some("sonnet".into()),
            effort: None,
            prompt: prompt.into(),
            ..request(Provider::Anthropic, RunMode::Default, true)
        };
        execute_run_with_control(req, &Ledger::new(paths.clone()), None, control).unwrap()
    };
    let first = ask(None, "Draw a tiny strawberry in ascii. Is this chat in a terminal? One sentence.", &RunControl::new());
    let id = first.run.session_id.clone();
    assert!(shown_in::must_tell(&paths, Some(&id)));
    let shown = ask(Some(id.clone()), "Make a small picture of a strawberry and show it to me here", &RunControl::answering());
    println!("FIRST {}\nTHEN {}\n{:?}", first.reply, shown.reply, shown.run.tokens);
    assert!(shown.reply.contains("](file:///"), "{}", shown.reply);
    assert!(!shown_in::must_tell(&paths, Some(&id)), "told once");
    let page = ask(Some(id), "Now a tiny page with a button that counts clicks, to use here", &RunControl::answering());
    println!("PAGE {}", page.reply);
    assert!(page.reply.contains(".html)"), "{}", page.reply);
}

/// The records of Claude Code 2.1.354 on a day its usage plugin had a notice to show.
#[test]
fn a_notice_of_claudes_program_is_no_part_of_the_answer_and_two_texts_stay_apart() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = stream::StreamAccumulator::new(String::new(), String::new());
    let begins = r#"{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"text","text":""}},"session_id":"s"}"#;
    let words = |t: &str| format!(r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{t}"}}}},"session_id":"s"}}"#);
    for line in [
        r#"{"type":"system","subtype":"status","status":"requesting","session_id":"s"}"#,
        r#"{"type":"system","subtype":"ui_toast","plugin":"usage-tracker","text":"7-day limit at 82%","timeout_ms":8000,"session_id":"s"}"#,
        begins,
        &words("STAR"),
        &words("TED"),
        r#"{"type":"system","subtype":"ui_status","text":"82%","session_id":"s"}"#,
        begins,
        &words("PLUM"),
    ] {
        acc.ingest_line(line, &events);
    }
    assert_eq!(acc.streamed_text, "STARTED\n\nPLUM");
    assert_eq!(acc.status_label, "SUCCESS", "what the program does is not how the run went");
    drop(events);
    let said: Vec<String> = rx.iter().filter_map(|e| match e { RunEvent::Delta(t) => Some(t), RunEvent::NewWords => Some("|".into()), _ => None }).collect();
    assert_eq!(said.concat(), "|STARTED|PLUM");
}

#[test]
fn a_helpers_lines_change_neither_the_model_nor_the_answer() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = StreamAccumulator::new("s".into(), String::new());
    acc.ingest_line(r#"{"type":"assistant","parent_tool_use_id":null,"message":{"model":"claude-opus-9","content":[{"type":"text","text":"I ask a helper."}]}}"#, &events);
    let model = acc.model.clone();
    rx.try_iter().for_each(drop);
    acc.ingest_line(r#"{"type":"assistant","parent_tool_use_id":"t1","message":{"model":"claude-haiku-9","content":[{"type":"text","text":"Mine"},{"type":"tool_use","name":"Read"}]}}"#, &events);
    assert_eq!((acc.model.as_str(), acc.streamed_text.as_str()), (model.as_str(), "I ask a helper."));
    let told: Vec<RunEvent> = rx.try_iter().collect();
    assert!(matches!(&told[..], [RunEvent::Tool(t), RunEvent::Status(_)] if t == "Read"), "{told:?}");
}

#[test]
fn a_retry_is_told_with_its_reason_until_claude_answers() {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = Some(tx);
    let mut acc = StreamAccumulator::new("s".into(), String::new());
    let mut said = |line: &str| {
        acc.ingest_line(line, &events);
        rx.try_iter().filter_map(|e| if let RunEvent::Retrying(why) = e { Some(why) } else { None }).collect::<Vec<_>>()
    };
    let retry = |status: &str, error: &str| format!(r#"{{"type":"system","subtype":"api_retry","attempt":3,"max_retries":10,"retry_delay_ms":900,"error_status":{status},"error":"{error}","session_id":"s"}}"#);
    assert_eq!(said(&retry("null", "unknown")), [Some("No connection to Claude, trying again (3 of 10)".to_string())]);
    assert_eq!(said(&retry("529", "overloaded")), [Some("Claude is overloaded, trying again (3 of 10)".to_string())]);
    assert!(said(r#"{"type":"system","subtype":"status","status":"requesting"}"#).is_empty());
    assert_eq!(said(r#"{"type":"stream_event","event":{"type":"message_start"}}"#), [None]);
    assert!(said(r#"{"type":"stream_event","event":{"type":"message_stop"}}"#).is_empty());
}

#[test]
fn an_antigravity_turn_without_an_answer_failed_and_says_why() {
    let ended = |agy_finished: bool, stderr: &str| {
        let run = serde_json::from_value(serde_json::json!({
            "run_id": "r", "timestamp": Utc::now(), "provider": Provider::Google, "session_id": "s", "repo": "tide", "tag": null, "model": "m",
            "prompt": "p", "response_preview": "", "status": "SUCCESS", "duration_secs": 1.0, "tokens": crate::model::TokenUsage::default(), "images": [],
        }))
        .unwrap();
        let mut cli = CliRun {
            run,
            outcome: RunOutcome::Completed,
            reply: String::new(),
            stderr: stderr.into(),
            permission_mode: None,
            stopped_for_mode: false,
            refused_tools: Vec::new(),
            agy_finished,
        };
        fail_if_unanswered(&mut cli);
        (cli.outcome, cli.run.response_preview)
    };
    assert_eq!(ended(true, "").0, RunOutcome::Completed);
    let (outcome, why) = ended(false, "jetski: no output produced: a tool required the \"command\" permission; pass --dangerous\n");
    assert_eq!(outcome, RunOutcome::Failed { exit_code: None });
    assert_eq!(why, "Antigravity ended without an answer. It says: jetski: no output produced: a tool required the \"command\" permission");
}

#[test]
fn only_an_asking_default_turn_goes_over_acp() {
    let agy = request(Provider::Google, RunMode::Default, false);
    assert!(speaks_acp(&agy, true) && !speaks_acp(&agy, false), "somebody must be there to answer");
    assert!(speaks_acp(&RunRequest { tag: Some(PHONE_TAG.into()), ..agy.clone() }, true));
    for other in [
        request(Provider::Google, RunMode::Auto, false),
        request(Provider::Google, RunMode::Plan, false),
        request(Provider::Google, RunMode::Default, true),
        request(Provider::Anthropic, RunMode::Default, false),
        RunRequest { tag: Some(HAND_OVER_TAG.into()), ..request(Provider::Anthropic, RunMode::Default, false) },
    ] {
        assert!(!speaks_acp(&other, true), "{other:?}");
    }
    for mode in [RunMode::Default, RunMode::Auto] {
        let task = RunRequest { tag: Some(HAND_OVER_TAG.into()), ..request(Provider::Google, mode, false) };
        assert!(speaks_acp(&task, true) && speaks_acp(&task, false), "a task of another agent always does");
    }
}

#[test]
fn a_phones_antigravity_turn_never_runs_without_asking() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: Vec::new(),
    };
    let ledger = Ledger::new(paths);
    let phone = |mode, skip| RunRequest { tag: Some(PHONE_TAG.into()), session_id: None, ..request(Provider::Google, mode, skip) };
    let cases = [
        (phone(RunMode::Default, false), RunControl::new()),
        (phone(RunMode::Auto, false), RunControl::answering()),
        (phone(RunMode::Plan, false), RunControl::answering()),
        (phone(RunMode::Default, true), RunControl::answering()),
    ];
    for (req, control) in cases {
        let shown = format!("{req:?}");
        // Refused before a program is looked for: this PC's own one must not start here.
        let refused = execute_run_guarded(req.clone(), &ledger, None, &control, WhenOpen::Refuse).unwrap_err();
        assert!(refused.starts_with("From a phone, Antigravity works only when it asks first"), "{shown}: {refused}");
        let keeping = Keeping { bin: "no-such-program-of-hearths-tests", kept: None, tell: None, room: &|| true, park: Box::new(|_| panic!("nothing stays")) };
        let (tx, _rx) = channel();
        let held = execute_held_run(req, &ledger, tx, &control, keeping).unwrap_err();
        assert_eq!(held, refused, "{shown}");
    }
    assert!(ledger.list_runs().is_empty());
    assert!(refused_from_phone(&phone(RunMode::Default, false), true).is_ok());
}
