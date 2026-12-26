//! A boxed run with its CLI faked: real temp git repositories and a temp ledger, never a real agy.

use super::boxed::boxed_run_with;
use super::stream::StreamAccumulator;
use super::*;
use crate::agy_box::{self, BoxMode, BoxVerdict, BoxedJob};
use crate::git::git;
use crate::model::TokenUsage;
use std::fs;
use tempfile::TempDir;

fn setup() -> (TempDir, Ledger, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("code").join("demo");
    fs::create_dir_all(&repo).unwrap();
    let g = |args: &[&str]| git(&repo, args).unwrap();
    g(&["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "a\n").unwrap();
    g(&["add", "."]);
    g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: vec![tmp.path().join("code")],
    };
    (tmp, Ledger::new(paths), repo)
}

fn request(job: &BoxedJob) -> RunRequest {
    RunRequest {
        provider: Provider::Google,
        session_id: None,
        repo: "demo".into(),
        cwd: Some(job.worktree.clone()),
        model: Some("claude-sonnet-5-5-medium".into()),
        effort: None,
        mode: RunMode::Default,
        tag: Some("agy-review".into()),
        prompt: "review a.txt".into(),
        skip_permissions: false,
        handoff_from: None,
    }
}

/// What agy would have left: a successful run with `reply`, reporting `mode`.
fn cli_run(req: &RunRequest, reply: &str, mode: Option<&str>, stderr: &str) -> CliRun {
    CliRun {
        run: LedgerRun {
            run_id: "run-1".into(),
            timestamp: Utc::now(),
            provider: req.provider,
            session_id: "conv-1".into(),
            repo: req.repo.clone(),
            tag: req.tag.clone(),
            model: "claude-sonnet-5-5-medium".into(),
            prompt: req.prompt.clone(),
            response_preview: truncate_clean(reply, 400),
            status: "SUCCESS".into(),
            duration_secs: 1.0,
            tokens: TokenUsage::default(),
            images: Vec::new(),
            handoff_from: None,
            boxed: None,
        },
        outcome: RunOutcome::Completed,
        reply: reply.into(),
        stderr: stderr.into(),
        permission_mode: mode.map(str::to_string),
        stopped_for_mode: false,
        refused_tools: Vec::new(),
        agy_finished: !reply.trim().is_empty(),
    }
}

#[test]
fn a_boxed_run_gets_the_boxs_settings_in_its_worktree_and_its_record_holds_the_check() {
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let long_reply = "Finding: ".to_string() + &"a.txt reads fine. ".repeat(40);
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, args, _| {
        assert_eq!(req.cwd.as_deref(), Some(job.worktree.as_path()));
        assert_eq!(args[0], "--settings");
        let settings: serde_json::Value = serde_json::from_str(&args[1]).unwrap();
        assert_eq!(settings["toolPermission"], "request-review");
        assert_eq!(settings["allowNonWorkspaceAccess"], false);
        assert!(!cli_args(&req).iter().any(|a| a == "--dangerously-skip-permissions"));
        Ok(cli_run(&req, &long_reply, Some("request-review"), "jetski: no output produced"))
    })
    .unwrap();
    assert_eq!(done.error, None);
    assert_eq!(done.reply, long_reply, "the whole reply, not the 400-character preview");
    let rec = done.boxed().unwrap();
    assert_eq!((rec.mode, rec.verdict, rec.kept), (BoxMode::Review, BoxVerdict::Clean, false));
    assert!(rec.notes.iter().any(|n| n.contains("jetski: no output produced")), "{:?}", rec.notes);
    let stored = ledger.list_runs();
    assert_eq!(stored.len(), 1);
    let stored = stored[0].boxed.as_ref().unwrap();
    assert_eq!(stored.worktree, job.worktree);
    assert_eq!(stored.verdict, BoxVerdict::Clean);
    assert_eq!(stored.mode, BoxMode::Review);
}

#[test]
fn a_review_that_wrote_fails_and_its_ledger_entry_says_so() {
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, _, _| {
        fs::write(job.worktree.join("a.txt"), "rewritten\n").unwrap();
        Ok(cli_run(&req, "I fixed it.", Some("request-review"), ""))
    })
    .unwrap();
    let err = done.error.clone().unwrap();
    assert!(err.contains("M a.txt"), "{err}");
    assert_eq!(done.run.status, "ERROR");
    assert!(done.run.response_preview.starts_with("the agy review changed files"), "{}", done.run.response_preview);
    let stored = &ledger.list_runs()[0];
    assert_eq!(stored.status, "ERROR");
    assert_eq!(stored.boxed.as_ref().unwrap().verdict, BoxVerdict::Violated);
    assert!(crate::engine::run_error(&stored.status, &stored.response_preview).is_some());
}

#[test]
fn a_run_reporting_another_permission_mode_fails() {
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Fix).unwrap();
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, _, _| {
        let mut run = cli_run(&req, "", Some("always-proceed"), "");
        run.stopped_for_mode = true;
        run.outcome = RunOutcome::StoppedByUser;
        run.run.status = "STOPPED".into();
        Ok(run)
    })
    .unwrap();
    assert!(done.error.unwrap().contains("not request-review"));
    assert_eq!(done.outcome, RunOutcome::Failed { exit_code: None }, "not a stop by its user");
    assert_eq!(done.run.status, "ERROR");
}

#[test]
fn an_empty_reply_is_no_pass_and_says_what_agy_denied() {
    // As the 21 Dec live check ended: read_file denied in the worktree, nothing streamed, agy's status SUCCESS.
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let denial = "jetski: no output produced \u{2014} a tool required the \"read_file\" permission";
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, _, _| Ok(cli_run(&req, "", Some("request-review"), denial)))
        .unwrap();
    let err = done.error.unwrap();
    assert!(err.starts_with("agy did not finish its answer: agy: jetski: no output produced"), "{err}");
    assert_eq!(done.run.status, "ERROR");
    assert!(!job.worktree.exists(), "the review's worktree is still removed");
}

#[test]
fn a_request_outside_the_job_worktree_never_runs_and_the_job_is_discarded() {
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let mut req = request(&job);
    req.cwd = Some(repo.clone());
    let err = boxed_run_with(req, &job, &ledger, None, |_, _, _| panic!("a refused run must not start")).unwrap_err();
    assert!(err.contains("only in its own job worktree"), "{err}");
    assert!(!job.worktree.exists());
    assert!(ledger.list_runs().is_empty());
}

#[test]
fn a_cli_that_could_not_start_leaves_no_worktree_and_no_ledger_entry() {
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Fix).unwrap();
    let err = boxed_run_with(request(&job), &job, &ledger, None, |_, _, _| Err("failed to launch agy: not found".into()))
        .unwrap_err();
    assert!(err.starts_with("failed to launch agy"), "{err}");
    assert!(!job.worktree.exists());
    assert!(ledger.list_runs().is_empty());
}

#[test]
fn the_reply_is_the_streamed_text_when_a_denial_blanked_agys_response() {
    let stream = [
        r#"{"event":"init","conversation_id":"c-9","init":{"model":"claude-sonnet-5-5-medium","permission_mode":"request-review"}}"#,
        r#"{"event":"step_update","step_update":{"conversation_id":"c-9","text_delta":"The file looks fine.\n"}}"#,
        r#"{"event":"result","result":{"conversation_id":"c-9","status":"SUCCESS","response":""}}"#,
    ];
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    for line in stream {
        acc.ingest_line(line, &None);
    }
    assert_eq!(acc.permission_mode.as_deref(), Some("request-review"));
    assert_eq!(reply_text(&acc.final_response, &acc.streamed_text), "The file looks fine.\n");
    assert_eq!(reply_text("Whole answer.", "Whole answer."), "Whole answer.");
}

#[test]
fn another_mode_once_reported_sticks_and_breaks_the_required_one() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    acc.ingest_line(r#"{"event":"init","init":{"permission_mode":"always-proceed"}}"#, &None);
    acc.ingest_line(r#"{"event":"init","init":{"permission_mode":"request-review"}}"#, &None);
    assert_eq!(acc.permission_mode.as_deref(), Some("always-proceed"));
    // Claude's records carry no agy envelope and are not read for it.
    let mut claude = StreamAccumulator::new(String::new(), String::new());
    claude.ingest_line(r#"{"type":"system","permission_mode":"default"}"#, &None);
    assert_eq!(claude.permission_mode, None);
    assert!(permission_mode_breaks(Some("request-review"), Some("always-proceed")));
    assert!(!permission_mode_breaks(Some("request-review"), Some("request-review")));
    assert!(!permission_mode_breaks(Some("request-review"), None), "not reported yet");
    assert!(!permission_mode_breaks(None, Some("always-proceed")), "nothing required");
}

#[test]
fn a_ledger_record_without_the_boxed_field_still_reads() {
    let old = r#"{"run_id":"run-1","timestamp":"2026-12-20T10:00:00Z","provider":"google","session_id":"c","repo":"r","tag":null,"model":"m","prompt":"p","response_preview":"x","status":"SUCCESS","duration_secs":1.0,"tokens":{"input":0,"output":0,"thinking":0,"cache_read":0,"cache_creation":0},"images":[],"handoff_from":null}"#;
    let run: LedgerRun = serde_json::from_str(old).unwrap();
    assert!(run.boxed.is_none());
    assert!(!serde_json::to_string(&run).unwrap().contains("boxed"), "an unboxed run writes no boxed field");
}

#[test]
fn a_web_search_that_ran_in_the_box_fails_the_job() {
    let mut acc = StreamAccumulator::new(String::new(), String::new());
    let step = |state: &str| format!(r#"{{"event":"step_update","step_update":{{"step_type":"tool","state":"{state}","tool_name":"search_web"}}}}"#);
    acc.ingest_line(&step("ERROR"), &None);
    assert!(acc.refused_tools.is_empty(), "the hook refused it");
    acc.ingest_line(&step("DONE"), &None);
    assert_eq!(acc.refused_tools, vec!["search_web"]);
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, _, _| {
        let mut run = cli_run(&req, "Found it online.", Some("request-review"), "");
        run.refused_tools = acc.refused_tools.clone();
        Ok(run)
    })
    .unwrap();
    assert!(done.error.unwrap().contains("agy's log says search_web ran, which the box refuses"));
}

#[test]
fn a_review_a_denial_cut_off_after_its_first_words_is_no_pass() {
    let ended = |result: &str| {
        let mut acc = StreamAccumulator::new(String::new(), String::new());
        acc.ingest_line(r#"{"event":"step_update","step_update":{"text_delta":"Let me read the files first."}}"#, &None);
        if !result.is_empty() {
            acc.ingest_line(&format!(r#"{{"event":"result","result":{result}}}"#), &None);
        }
        acc.agy_finished
    };
    assert!(ended(r#"{"status":"SUCCESS","response":"No findings."}"#));
    assert!(!ended(r#"{"status":"SUCCESS","response":""}"#), "a denied tool blanks the answer");
    assert!(!ended(""), "a stream that just stops");
    let (_tmp, ledger, repo) = setup();
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let done = boxed_run_with(request(&job), &job, &ledger, None, |req, _, _| {
        let mut run = cli_run(&req, "Let me read the files first.", Some("request-review"), "");
        run.agy_finished = false;
        Ok(run)
    })
    .unwrap();
    assert!(done.error.unwrap().contains("did not finish its answer"));
    assert_eq!(done.reply, "Let me read the files first.", "still shown");
}

#[test]
fn links_in_the_answer_lead_to_the_project_once_the_copy_is_gone() {
    let (_tmp, ledger, repo) = setup();
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let answered = |job: &BoxedJob, change: bool| {
        let copy = slashes(&job.worktree);
        let reply = format!("See [a.txt](file:///{copy}/a.txt#L1) and `{}`.", copy.replace('/', "\\") + "\\a.txt");
        let done = boxed_run_with(request(job), job, &ledger, None, |req, _, _| {
            if change {
                fs::write(job.worktree.join("a.txt"), "better\n").unwrap();
            }
            Ok(cli_run(&req, &reply, Some("request-review"), ""))
        })
        .unwrap();
        (reply, done)
    };
    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Review).unwrap();
    let (_, done) = answered(&job, false);
    assert!(!done.reply.contains("agy-review-") && !done.run.response_preview.contains("agy-review-"), "{}", done.reply);
    assert!(done.reply.ends_with(&format!("`{}\\a.txt`.", slashes(&job.source).replace('/', "\\"))), "{}", done.reply);
    assert!(done.reply.contains("/demo/a.txt#L1)"), "{}", done.reply);

    let job = agy_box::prepare(ledger.paths(), &repo, BoxMode::Fix).unwrap();
    let (reply, done) = answered(&job, true);
    assert_eq!((done.boxed().unwrap().kept, done.reply), (true, reply), "a kept copy is where the changes are");
}
