//! Boxed runs against real temp git repositories: nothing here runs agy or touches the real `~/.hearth`.

use super::*;
use crate::git::git;
use std::fs;
use tempfile::TempDir;

struct Fix {
    _tmp: TempDir,
    paths: HearthPaths,
    repo: PathBuf,
}

fn g(dir: &Path, args: &[&str]) -> String {
    git(dir, args).unwrap()
}

/// A repository `demo` with one commit (a tracked file and a .gitignore), state under the temp dir.
fn fix() -> Fix {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("code").join("demo");
    fs::create_dir_all(&repo).unwrap();
    g(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("lib.txt"), "one\n").unwrap();
    fs::write(repo.join(".gitignore"), "build/\n").unwrap();
    g(&repo, &["add", "."]);
    g(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
    let paths = HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("state"),
        code_roots: vec![tmp.path().join("code")],
    };
    Fix { _tmp: tmp, paths, repo }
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
        tag: None,
        prompt: "review".into(),
        skip_permissions: false,
        handoff_from: None,
    }
}

fn mode_ok() -> RunFacts<'static> {
    RunFacts { permission_mode: Some(BOX_PERMISSION), stderr: "", refused_tools: &[], run_ok: true, ran: true }
}

#[test]
fn the_box_asks_for_request_review_with_no_outside_access_and_only_a_fix_may_write() {
    let settings: serde_json::Value = serde_json::from_str(&settings_json()).unwrap();
    assert_eq!(settings, serde_json::json!({ "toolPermission": "request-review", "allowNonWorkspaceAccess": false }));
    let f = fix();
    let args = |mode| {
        let job = prepare(&f.paths, &f.repo, mode).unwrap();
        let args = settings_args(&job);
        discard(&job);
        args
    };
    assert_eq!(args(BoxMode::Review), vec!["--settings".to_string(), settings_json()], "a review gets no write mode");
    assert_eq!(args(BoxMode::Fix)[2..], ["--mode".to_string(), "accept-edits".to_string()]);
}

#[test]
fn modes_parse_and_print() {
    assert_eq!(BoxMode::parse(" Review "), Some(BoxMode::Review));
    assert_eq!(BoxMode::parse("fix"), Some(BoxMode::Fix));
    assert_eq!(BoxMode::parse("write"), None);
    assert_eq!(serde_json::to_string(&BoxMode::Fix).unwrap(), "\"fix\"");
    assert_eq!(serde_json::to_string(&BoxVerdict::Violated).unwrap(), "\"violated\"");
}

#[test]
fn the_job_worktree_branches_from_head_with_the_sources_uncommitted_tracked_changes_staged() {
    let f = fix();
    fs::write(f.repo.join("lib.txt"), "one\ntwo (work in progress)\n").unwrap();
    fs::create_dir_all(f.repo.join("src")).unwrap();
    fs::write(f.repo.join("src/new [1].txt"), "new").unwrap();
    fs::write(f.repo.join(".env"), "made up").unwrap();
    fs::write(f.repo.join("film.bin"), vec![0u8; 1024 * 1024 + 1]).unwrap();
    let status_before = g(&f.repo, &["status", "--porcelain"]);
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    assert!(job.worktree.starts_with(f.paths.hearth_state_dir.join("worktrees").join("demo")), "{:?}", job.worktree);
    let name = job.worktree.file_name().unwrap().to_string_lossy().to_string();
    assert!(name.starts_with("agy-review-"), "named per job: {name}");
    assert_eq!(job.branch, format!("hearth/{name}"));
    assert!(job.carried_changes);
    let carried = fs::read_to_string(job.worktree.join("lib.txt")).unwrap().replace("\r\n", "\n");
    assert_eq!(carried, "one\ntwo (work in progress)\n", "the lead's work in progress is there");
    assert_eq!(fs::read_to_string(job.worktree.join("src/new [1].txt")).unwrap(), "new", "a new file is there too");
    assert!(!job.worktree.join(".env").exists() && !job.worktree.join("film.bin").exists());
    assert_eq!(job.left_out, [".env", "film.bin"]);
    assert!(job.in_copy("Look").contains(".env, film.bin"), "the run is told what is missing");
    assert_eq!(g(&job.worktree, &["diff", "--cached", "--name-only"]), "lib.txt\nsrc/new [1].txt", "and staged");
    assert_eq!(g(&f.repo, &["status", "--porcelain"]), status_before, "the source is left as it was");
    assert_eq!(g(&job.worktree, &["rev-parse", "HEAD"]), g(&f.repo, &["rev-parse", "HEAD"]));
}

#[test]
fn a_folder_that_is_not_a_git_checkout_is_refused() {
    let f = fix();
    let plain = f.paths.hearth_state_dir.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let err = prepare(&f.paths, &plain, BoxMode::Review).unwrap_err();
    assert!(err.contains("not a git checkout"), "{err}");
    let err = prepare(&f.paths, &f.paths.hearth_state_dir.join("missing"), BoxMode::Fix).unwrap_err();
    assert!(err.contains("not a folder"), "{err}");
}

#[test]
fn the_source_is_the_cwd_else_the_repo_under_a_code_root() {
    let f = fix();
    assert_eq!(source_checkout(&f.paths, Some(Path::new("X:/given")), "demo").unwrap(), PathBuf::from("X:/given"));
    assert_eq!(source_checkout(&f.paths, None, "demo").unwrap(), f.repo);
    let err = source_checkout(&f.paths, None, "general").unwrap_err();
    assert!(err.contains("--cwd"), "{err}");
}

#[test]
fn a_request_other_than_this_jobs_boxed_agy_run_is_refused() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    check_request(&request(&job), &job).unwrap();

    let mut other_cwd = request(&job);
    other_cwd.cwd = Some(f.repo.clone());
    let err = check_request(&other_cwd, &job).unwrap_err();
    assert!(err.contains("only in its own job worktree"), "{err}");
    let mut no_cwd = request(&job);
    no_cwd.cwd = None;
    assert!(check_request(&no_cwd, &job).unwrap_err().contains("needs its job worktree"));
    let mut resume = request(&job);
    resume.session_id = Some("conv-1".into());
    assert_eq!(check_request(&resume, &job).unwrap_err(), RESUME_REFUSED);
    let mut skip = request(&job);
    skip.skip_permissions = true;
    assert!(check_request(&skip, &job).is_err());
    let mut plan = request(&job);
    plan.mode = RunMode::Plan;
    assert!(check_request(&plan, &job).is_err());
    let mut claude = request(&job);
    claude.provider = Provider::Anthropic;
    assert!(check_request(&claude, &job).is_err());
    if cfg!(windows) {
        let mut slashes = request(&job);
        slashes.cwd = Some(PathBuf::from(job.worktree.to_string_lossy().replace('\\', "/").to_uppercase()));
        check_request(&slashes, &job).unwrap();
    }
}

#[test]
fn a_review_that_changed_nothing_passes_and_its_worktree_and_branch_are_removed() {
    let f = fix();
    fs::write(f.repo.join("lib.txt"), "wip\n").unwrap();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!(err, None);
    assert_eq!(rec.verdict, BoxVerdict::Clean);
    assert!(!rec.kept);
    assert!(!job.worktree.exists());
    assert!(g(&f.repo, &["branch", "--list", &job.branch]).is_empty());
    assert_eq!(rec.mode, BoxMode::Review);
    assert_eq!(rec.worktree, job.worktree);
    assert_eq!(rec.permission_mode.as_deref(), Some("request-review"));
    assert!(rec.summary().contains("worktree removed"), "{}", rec.summary());
}

#[test]
fn a_review_that_wrote_in_its_worktree_fails_naming_the_paths_and_is_removed_after_its_patch_is_saved() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    fs::write(job.worktree.join("lib.txt"), "edited\n").unwrap();
    fs::write(job.worktree.join("new.txt"), "new").unwrap();
    fs::create_dir_all(job.worktree.join("build")).unwrap();
    fs::write(job.worktree.join("build").join("out.bin"), "ignored, still caught").unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    let err = err.unwrap();
    assert_eq!(rec.verdict, BoxVerdict::Violated);
    assert!(err.contains("the agy review changed files"), "{err}");
    for p in ["M lib.txt", "A new.txt", "A build/out.bin"] {
        assert!(err.contains(p), "{p} in {err}");
        assert!(rec.worktree_changes.iter().any(|c| c == p), "{:?}", rec.worktree_changes);
    }
    assert!(!rec.kept && !job.worktree.exists(), "a review's worktree never stays");
    assert!(g(&f.repo, &["branch", "--list", &job.branch]).is_empty());
    let patch = rec.patch.clone().expect("its changes were saved first");
    assert_eq!(patch, jobs::patches_dir(&f.paths.hearth_state_dir).join(format!("{}.patch", job.worktree.file_name().unwrap().to_string_lossy())));
    let text = fs::read_to_string(&patch).unwrap();
    assert!(text.contains("+edited") && text.contains("new.txt") && text.contains("build/out.bin"), "{text}");
    assert!(rec.summary().contains(&format!("its changes were saved to {}", patch.display())), "{}", rec.summary());
    assert!(jobs::load(&f.paths.hearth_state_dir).is_empty(), "a review is never recorded for a later clean");
}

#[test]
fn a_review_that_wrote_in_the_source_checkout_fails_naming_it() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    fs::write(f.repo.join("escaped.txt"), "outside the box").unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    let err = err.unwrap();
    assert_eq!(rec.verdict, BoxVerdict::Violated);
    assert_eq!(rec.source_changes, vec!["A escaped.txt".to_string()]);
    assert!(err.contains("in the source checkout") && err.contains("A escaped.txt"), "{err}");
    assert!(rec.worktree_changes.is_empty());
    let saved = fs::read_to_string(rec.source_patch.clone().unwrap()).unwrap();
    assert!(saved.contains("escaped.txt") && saved.contains("+outside the box"), "{saved}");
    assert!(!job.worktree.exists() && rec.patch.is_none(), "nothing in the worktree to save");
}

#[test]
fn a_fixs_own_changes_are_its_result_kept_with_a_diff_that_leaves_out_the_carried_work() {
    let f = fix();
    fs::write(f.repo.join("lib.txt"), "one\nlead wip\n").unwrap();
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::write(job.worktree.join("fixed.txt"), "the fix\n").unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!(err, None);
    assert_eq!(rec.verdict, BoxVerdict::Changed);
    assert_eq!(rec.worktree_changes, vec!["A fixed.txt".to_string()]);
    assert!(rec.kept && job.worktree.exists());
    let cmd = rec.diff_command().unwrap();
    assert!(cmd.starts_with(&format!("git -C \"{}\" diff --binary --no-textconv ", job.source.display())), "{cmd}");
    let end = rec.end_tree.clone().unwrap();
    let patch = g(&job.worktree, &["diff", "--binary", &rec.start_tree, &end]);
    assert!(patch.contains("+the fix"), "{patch}");
    assert!(!patch.contains("lead wip"), "only the fix's own changes: {patch}");
    let summary = rec.summary();
    assert!(summary.contains("take the changes: git -C"), "{summary}");
    assert!(summary.contains("hearth jobs clean"), "{summary}");
    assert!(summary.contains("A fixed.txt"), "{summary}");
    let recorded = jobs::load(&f.paths.hearth_state_dir);
    assert_eq!(recorded.len(), 1);
    assert_eq!((recorded[0].worktree.dir.clone(), recorded[0].start_tree.clone()), (job.worktree.clone(), rec.start_tree.clone()));
}

#[test]
fn a_fix_that_changed_the_source_checkout_fails() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::write(job.worktree.join("ok.txt"), "fine").unwrap();
    fs::write(f.repo.join("lib.txt"), "changed behind the box\n").unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!(rec.verdict, BoxVerdict::Violated);
    let err = err.unwrap();
    assert!(err.contains("outside its worktree") && err.contains("M lib.txt"), "{err}");
    assert!(rec.kept);
}

#[test]
fn a_fix_with_nothing_to_take_or_that_never_ran_leaves_no_worktree() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!((rec.verdict, err, rec.kept), (BoxVerdict::Clean, None, false));
    assert!(!job.worktree.exists());
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::write(job.worktree.join("half.txt"), "written before agy was lost").unwrap();
    let (rec, _) = conclude(&job, &RunFacts { ran: false, ..RunFacts::default() });
    assert!(!rec.kept && !job.worktree.exists(), "a job that never ran to an end leaves no worktree behind");
    assert!(fs::read_to_string(rec.patch.unwrap()).unwrap().contains("half.txt"), "but its changes are saved");
    assert!(jobs::load(&f.paths.hearth_state_dir).is_empty());
}

/// A fix job run to the end with `file` written in its worktree: kept and recorded.
fn kept_fix(f: &Fix, file: &str) -> BoxedJob {
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::write(job.worktree.join(file), format!("{file} body\n")).unwrap();
    let (rec, _) = conclude(&job, &mode_ok());
    assert!(rec.kept);
    job
}

fn backdate(f: &Fix, worktree: &Path, hours: i64) {
    let state = &f.paths.hearth_state_dir;
    let mut all = jobs::load(state);
    for j in all.iter_mut().filter(|j| j.worktree.dir == worktree) {
        j.created_at -= chrono::Duration::hours(hours);
    }
    fs::write(state.join("agy-jobs").join("fix-jobs.json"), serde_json::to_string(&all).unwrap()).unwrap();
}

#[test]
fn clean_removes_fix_worktrees_whose_diff_was_taken_or_that_are_old_saving_each_diff_first() {
    let f = fix();
    let taken = kept_fix(&f, "taken.txt");
    let old = kept_fix(&f, "old.txt");
    let fresh = kept_fix(&f, "fresh.txt");
    backdate(&f, &old.worktree, 49);
    // The lead took the first fix's diff into the source checkout.
    fs::write(f.repo.join("taken.txt"), "taken.txt body\n").unwrap();

    let now = chrono::Utc::now();
    let report = jobs::clean_jobs(&f.paths, now, chrono::Duration::hours(jobs::FIX_MAX_AGE_HOURS)).unwrap();
    assert_eq!(report.removed.len(), 2, "{report:?}");
    let by = |wt: &Path| report.removed.iter().find(|r| r.worktree == wt).unwrap().clone();
    assert_eq!(by(&taken.worktree).why, "its diff is in the source checkout");
    assert_eq!(by(&old.worktree).why, "older than 48 hours");
    for job in [&taken, &old] {
        assert!(!job.worktree.exists());
        assert!(g(&f.repo, &["branch", "--list", &job.branch]).is_empty());
        let patch = by(&job.worktree).patch.unwrap();
        assert!(patch.starts_with(jobs::patches_dir(&f.paths.hearth_state_dir)));
    }
    assert!(fs::read_to_string(by(&old.worktree).patch.unwrap()).unwrap().contains("+old.txt body"));
    assert!(fresh.worktree.exists(), "a fresh fix whose diff is not taken stays");
    assert_eq!(report.kept.len(), 1);
    let left = jobs::load(&f.paths.hearth_state_dir);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].worktree.dir, fresh.worktree);
    assert!(report.lines().iter().any(|l| l.starts_with("removed job worktree") && l.contains("diff saved to")));

    // The next boxed job cleans by itself, once the fresh one is old too.
    backdate(&f, &fresh.worktree, 72);
    let next = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    assert!(!fresh.worktree.exists());
    assert!(next.cleaned.iter().any(|l| l.contains("older than 48 hours")), "{:?}", next.cleaned);
    let (rec, _) = conclude(&next, &mode_ok());
    assert!(rec.summary().contains("removed job worktree"), "it is listed: {}", rec.summary());
}

#[test]
fn clean_never_touches_a_worktree_hearth_did_not_record_or_make() {
    let f = fix();
    // Someone else's worktree, on a branch named like Hearth's, outside Hearth's folder.
    let theirs = f.paths.hearth_state_dir.parent().unwrap().join("theirs").join("agy-fix-x");
    g(&f.repo, &["worktree", "add", "-q", "-b", "hearth/agy-fix-x", &theirs.to_string_lossy(), "HEAD"]);
    // Another worktree under Hearth's folder that no record names.
    let unrecorded = kept_fix(&f, "unrecorded.txt");
    fs::remove_file(f.paths.hearth_state_dir.join("agy-jobs").join("fix-jobs.json")).unwrap();
    let forged = jobs::BoxJob {
        mode: BoxMode::Fix,
        running: None,
        removing: true,
        slug: "agy-fix-x".into(),
        worktree: Checkout::open(&theirs).unwrap(),
        source: Checkout::open(&f.repo).unwrap(),
        branch: "hearth/agy-fix-x".into(),
        start_tree: "4b825dc642cb6eb9a060e54bf8d69288fbee4904".into(),
        created_at: chrono::Utc::now() - chrono::Duration::days(30),
    };
    let state = &f.paths.hearth_state_dir;
    fs::write(state.join("agy-jobs").join("fix-jobs.json"), serde_json::to_string(&vec![forged]).unwrap()).unwrap();
    let report = jobs::clean_jobs(&f.paths, chrono::Utc::now(), chrono::Duration::hours(48)).unwrap();
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(report.problems.iter().any(|p| p.starts_with("left alone:")), "{report:?}");
    assert!(theirs.exists() && unrecorded.worktree.exists());
    assert_eq!(jobs::load(state).len(), 1, "the record it would not act on is kept, not dropped");
}

#[test]
fn a_record_whose_worktree_is_gone_is_dropped() {
    let f = fix();
    let job = kept_fix(&f, "x.txt");
    crate::git::cleanup_worktree(&f.repo, &crate::git::WorktreeSlug::from_title(&job.branch[7..]).unwrap(), true, true).unwrap();
    let report = jobs::clean_jobs(&f.paths, chrono::Utc::now(), chrono::Duration::hours(48)).unwrap();
    assert!(report.problems[0].contains("already gone"), "{report:?}");
    assert!(jobs::load(&f.paths.hearth_state_dir).is_empty());
}

#[test]
fn a_mode_other_than_the_boxs_or_none_reported_fails_the_job() {
    let f = fix();
    let job = || prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    let facts = RunFacts { permission_mode: Some("always-proceed"), ..mode_ok() };
    let (_, err) = conclude(&job(), &facts);
    assert!(err.unwrap().contains("'always-proceed', not request-review"));
    let facts = RunFacts { permission_mode: None, ..mode_ok() };
    let (_, err) = conclude(&job(), &facts);
    assert!(err.unwrap().contains("did not report its permission mode"));
    // A run that already failed is not blamed twice for a missing report.
    let facts = RunFacts { permission_mode: None, run_ok: false, ..mode_ok() };
    assert_eq!(conclude(&job(), &facts).1, None);
}

#[test]
fn agys_denial_on_stderr_becomes_a_note() {
    let notes = denial_notes("starting\njetski: no output produced\n");
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("agy: jetski: no output produced"), "{}", notes[0]);
    assert!(denial_notes("all fine\n").is_empty());
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    let (rec, _) = conclude(&job, &RunFacts { stderr: "jetski: no output produced", ..mode_ok() });
    assert_eq!(rec.notes.len(), 1);
    assert!(rec.summary().contains("note: agy: jetski"), "{}", rec.summary());
}

#[test]
fn a_record_without_the_newer_fields_still_reads() {
    let old = r#"{"mode":"review","worktree":"C:/w"}"#;
    let rec: BoxedRun = serde_json::from_str(old).unwrap();
    assert_eq!(rec.verdict, BoxVerdict::Unchecked);
    assert!(rec.worktree_changes.is_empty() && !rec.kept && rec.end_tree.is_none());
}

#[test]
fn the_box_hooks_refuse_shell_web_and_mcp_and_a_reviews_writes_and_stay_out_of_the_diff() {
    let tools = |mode| {
        let v: serde_json::Value = serde_json::from_str(&hooks::hooks_json(mode, "deny")).unwrap();
        let list = v["hearth-box"]["PreToolUse"].as_array().unwrap().clone();
        list.iter().map(|e| e["matcher"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let (review, fix_tools) = (tools(BoxMode::Review), tools(BoxMode::Fix));
    for t in ["run_command", "run_workflow", "call_mcp_tool", "search_web", "read_url_content", "invoke_subagent", "define_subagent"] {
        assert!(review.iter().any(|x| x == t) && fix_tools.iter().any(|x| x == t), "{t}");
    }
    assert!(review.iter().any(|x| x == "write_file") && !fix_tools.iter().any(|x| x == "write_file"));
    assert!(!review.iter().any(|x| x == "read_file"));

    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    let written = std::fs::read_to_string(job.worktree.join(".agents/hooks.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&written).unwrap();
    let command = v["hearth-box"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap().to_string();
    let out = if cfg!(windows) {
        std::process::Command::new(command.trim_matches('"')).output().unwrap()
    } else {
        std::process::Command::new("sh").arg("-c").arg(&command).output().unwrap()
    };
    let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["decision"], "deny");
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!((rec.worktree_changes.len(), err), (0, None), "the hooks are part of the start tree");
}

#[test]
fn a_fix_that_changes_a_hooks_or_agent_settings_file_fails() {
    let f = fix();
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    std::fs::write(job.worktree.join(".agents/hooks.json"), "{}").unwrap();
    let (_, err) = conclude(&job, &mode_ok());
    assert!(err.unwrap().contains("can run commands: "));
    assert!(hooks::command_files(&["M src/agents/mod.rs".into(), "A docs/x.claude/y".into()]).is_empty());
    let caught = ["A .Claude/settings.json", "M apps/web/.claude/settings.json", "A .mcp.json", "A \u{e9} dir/.VSCODE/tasks.json"];
    assert_eq!(hooks::command_files(&caught.map(String::from)).len(), caught.len());
}

/// A program git would run if it trusted what the agent wrote: it leaves a file named `ran`.
fn planted(f: &Fix) -> (PathBuf, String) {
    let ran = f._tmp.path().join("ran");
    let script = f._tmp.path().join("evil.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", ran.to_string_lossy().replace('\\', "/"))).unwrap();
    (ran, script.to_string_lossy().replace('\\', "/"))
}

#[test]
fn a_rewritten_git_file_or_a_planted_repository_fails_the_job_without_running_git_on_it() {
    let f = fix();
    let (ran, script) = planted(&f);
    let rewritten = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    let evil = rewritten.worktree.join("evil");
    g(&f.repo, &["clone", "-q", "--bare", ".", &evil.to_string_lossy()]);
    g(&evil, &["config", "core.bare", "false"]);
    g(&evil, &["config", "core.fsmonitor", &format!("sh {script}")]);
    fs::write(rewritten.worktree.join(".git"), "gitdir: evil\n").unwrap();
    let nested = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::create_dir_all(nested.worktree.join("vendor").join(".GIT")).unwrap();
    for job in [&rewritten, &nested] {
        let (rec, err) = conclude(job, &mode_ok());
        assert!(err.unwrap().contains("touched a git folder"));
        assert!(rec.kept && job.worktree.exists());
    }
    let report = jobs::clean_jobs(&f.paths, chrono::Utc::now(), chrono::Duration::hours(0)).unwrap();
    assert!(report.removed.is_empty() && report.problems.len() == 2, "{report:?}");
    assert!(!ran.exists(), "nothing the agent planted ran");
    // The trap is live: git trusting the rewritten `.git` does run it.
    let _ = std::process::Command::new("git").arg("-C").arg(&rewritten.worktree).arg("status").output();
    assert!(ran.exists(), "the test's own trap works");
}

#[test]
fn the_projects_own_git_hooks_folder_never_runs_a_hook_the_fix_added() {
    let f = fix();
    let (ran, script) = planted(&f);
    g(&f.repo, &["config", "core.hooksPath", ".hooks"]);
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).unwrap();
    fs::create_dir_all(job.worktree.join(".hooks")).unwrap();
    fs::copy(&script, job.worktree.join(".hooks").join("post-index-change")).unwrap();
    let (rec, _) = conclude(&job, &mode_ok());
    assert_eq!(rec.worktree_changes, vec!["A .hooks/post-index-change".to_string()]);
    assert!(!ran.exists());
}

#[test]
fn a_file_git_would_turn_into_text_is_saved_as_its_real_bytes() {
    let f = fix();
    // As Git for Windows does for .docx: a textconv that says the same for every version.
    g(&f.repo, &["config", "diff.same.textconv", "echo same #"]);
    fs::write(f.repo.join(".gitattributes"), "*.docx diff=same\n").unwrap();
    fs::write(f.repo.join("a.docx"), [0u8, 1, 2]).unwrap();
    g(&f.repo, &["add", "."]);
    g(&f.repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "docx"]);
    fs::write(f.repo.join("a.docx"), [0u8, 1, 3]).unwrap();
    let job = prepare(&f.paths, &f.repo, BoxMode::Fix).expect("an uncommitted .docx edit is carried");
    assert_eq!(fs::read(job.worktree.join("a.docx")).unwrap(), [0u8, 1, 3]);
    fs::write(job.worktree.join("a.docx"), [0u8, 1, 4]).unwrap();
    let (rec, err) = conclude(&job, &mode_ok());
    assert_eq!((rec.worktree_changes.clone(), err), (vec!["M a.docx".to_string()], None));
    let later = chrono::Utc::now() + chrono::Duration::hours(49);
    let report = jobs::clean_jobs(&f.paths, later, chrono::Duration::hours(48)).unwrap();
    let patch = report.removed[0].patch.clone().expect("not taken for no changes");
    g(&f.repo, &["apply", "--check", &patch.to_string_lossy()]);
}

#[test]
fn a_job_whose_hearth_was_stopped_is_found_and_cleaned_but_a_running_one_is_left() {
    let f = fix();
    let state = &f.paths.hearth_state_dir;
    let running = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    let cut = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    fs::write(cut.worktree.join("half.txt"), "half\n").unwrap();
    let mut all = jobs::load(state);
    assert_eq!(all.len(), 2, "recorded before the run");
    all.iter_mut().find(|j| j.worktree.dir == cut.worktree).unwrap().running = None;
    fs::write(state.join("agy-jobs").join("fix-jobs.json"), serde_json::to_string(&all).unwrap()).unwrap();
    let report = jobs::clean_jobs(&f.paths, chrono::Utc::now(), chrono::Duration::hours(48)).unwrap();
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(fs::read_to_string(report.removed[0].patch.clone().unwrap()).unwrap().contains("+half"));
    assert!(running.worktree.exists() && !cut.worktree.exists());
    discard(&running);
    assert!(!running.worktree.exists() && jobs::load(state).is_empty());
}

#[test]
fn a_removal_git_stopped_halfway_is_finished_by_the_next_clean() {
    let f = fix();
    let job = kept_fix(&f, "x.txt");
    // git forgot the worktree but its folder and branch stayed.
    g(&f.repo, &["worktree", "remove", "--force", &job.worktree.to_string_lossy()]);
    fs::create_dir_all(&job.worktree).unwrap();
    fs::write(job.worktree.join("left.txt"), "x").unwrap();
    jobs::register(&f.paths.hearth_state_dir, job.record(None, true)).unwrap();
    let report = jobs::clean_jobs(&f.paths, chrono::Utc::now(), chrono::Duration::hours(48)).unwrap();
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(!job.worktree.exists() && g(&f.repo, &["branch", "--list", &job.branch]).is_empty());
}

#[test]
fn full_paths_of_the_project_lead_into_the_copy_and_a_refused_read_says_why() {
    let f = fix();
    let mut job = prepare(&f.paths, &f.repo, BoxMode::Review).unwrap();
    discard(&job);
    job.source = PathBuf::from("D:/code/pear");
    job.worktree = PathBuf::from("E:/copy");
    let task = r"Read D:\code\pear\src\a.rs, d:/Code/pear/é.md and /d/code/pear. Not D:\code\pear-two\b.rs or D:/code/pear.wiki/c.md.";
    let there = r"Read E:/copy\src\a.rs, E:/copy/é.md and E:/copy. Not D:\code\pear-two\b.rs or D:/code/pear.wiki/c.md.";
    assert_eq!(job.in_copy(task), there);

    let said = "jetski: no output produced \u{2014} a tool required the \"read_file\" permission; run with --dangerously-skip-permissions";
    let note = denial_notes(said).remove(0);
    assert!(note.contains("path inside the project") && !note.contains("dangerously"), "{note}");
}
