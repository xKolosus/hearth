use super::*;
use crate::db::ArtifactStamp;
use crate::machine::MachineProject;
use crate::model::{MessagePreview, Provider, SessionStatus, TokenUsage};
use chrono::Duration;
use std::time::SystemTime;
use tempfile::TempDir;

/// Not `TempDir::new()`: its `.tmpXXXX` folder is a dot-folder, which the index rightly refuses.
fn tempdir() -> TempDir {
    tempfile::Builder::new().prefix("hearth-art-").tempdir().unwrap()
}

fn test_paths(root: &Path) -> HearthPaths {
    HearthPaths {
        agy_brain_dir: root.join("agy").join("brain"),
        claude_projects_dir: root.join("home").join(".claude").join("projects"),
        hearth_state_dir: root.join("state"),
        code_roots: Vec::new(),
    }
}

fn session(id: &str, provider: Provider, cwd: &Path, msg: &str, age_mins: i64) -> SessionRecord {
    let at = Utc::now() - Duration::minutes(age_mins);
    SessionRecord {
        id: id.into(),
        provider,
        model: "m".into(),
        title: "t".into(),
        repo: "proj".into(),
        cwd: Some(cwd.to_path_buf()),
        branch: None,
        status: SessionStatus::Idle,
        last_role: "assistant".into(),
        last_message: msg.into(),
        recent_messages: vec![MessagePreview { role: "assistant".into(), text: msg.into(), timestamp: None, tool_name: None }],
        started_at: Some(at),
        updated_at: Some(at),
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 1,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    }
}

/// One path per line: `artifact_scan` reads one drive path per line segment.
fn lines(paths: &[&Path]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
}

fn write(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn set_mtime(path: &Path, secs_ago: u64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::now() - std::time::Duration::from_secs(secs_ago)).unwrap();
}

struct World {
    tmp: TempDir,
    paths: HearthPaths,
    config: HearthConfig,
    proj: PathBuf,
    vault: PathBuf,
}

fn world() -> World {
    let tmp = tempdir();
    let paths = test_paths(tmp.path());
    let proj = tmp.path().join("code").join("proj");
    let vault = tmp.path().join("code").join("vault");
    fs::create_dir_all(&proj).unwrap();
    fs::create_dir_all(&vault).unwrap();
    let mut config = HearthConfig::default();
    config.machine.projects = vec![
        MachineProject { path: proj.to_string_lossy().to_string(), ..MachineProject::default() },
        MachineProject { path: vault.to_string_lossy().to_string(), private: true, ..MachineProject::default() },
    ];
    World { tmp, paths, config, proj, vault }
}

fn open(w: &World) -> HearthDb {
    HearthDb::open_path(&w.tmp.path().join("hearth.db")).unwrap()
}

fn pass(
    w: &World,
    db: &mut HearthDb,
    sessions: &[SessionRecord],
    opencode: Vec<OpenCodeSession>,
    limits: IndexLimits,
    full: bool,
    now: i64,
) -> PassReport {
    let input = PassInput { paths: &w.paths, config: &w.config, sessions, opencode: Ok(opencode), limits, full, now };
    run_pass(db, input, &|| false).unwrap()
}

fn all_rows(db: &HearthDb) -> Vec<IndexedArtifact> {
    db.query_artifacts(&ArtifactQuery { include_missing: true, limit: 1000, ..Default::default() }).unwrap()
}

#[test]
fn a_pass_indexes_message_paths_and_opencode_writes_with_kinds_titles_projects_and_hashes() {
    let w = world();
    let plan = w.proj.join("docs").join("rollout-plan.md");
    let page = w.proj.join("preview.html");
    let code = w.proj.join("src").join("main.rs");
    let private_doc = w.vault.join("notes.md");
    let diagram = w.proj.join("flow.mmd");
    let written_csv = w.proj.join("table.csv");
    let env = w.proj.join(".env");
    let token = w.proj.join("api_token.md");
    write(&plan, "intro\n## Not this\n# Rollout plan\n");
    write(&page, "<html><head><title>Live <b>Preview</b></title></head></html>");
    write(&code, "fn main() {}");
    write(&private_doc, "# Vault secrets inside\nbody");
    write(&diagram, "graph TD; a-->b");
    write(&written_csv, "a,b");
    write(&env, "K=V");
    write(&token, "x");

    let claude = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&plan, &page, &code, &token]), 5);
    let agy = session("agy-1", Provider::Google, &w.vault, &lines(&[&private_doc]), 10);
    let oc = OpenCodeSession {
        record: session("ses_1", Provider::OpenCode, &w.proj, "", 1),
        written_files: vec![diagram.clone(), env.clone(), code.clone(), written_csv.clone(), w.proj.join("gone.md")],
    };

    let mut db = open(&w);
    let report = pass(&w, &mut db, &[claude, agy], vec![oc], IndexLimits::default(), false, 1_000);
    assert!(report.full && !report.truncated);
    assert_eq!(report.sessions_scanned, 3);
    assert_eq!(report.upserted, 4);
    assert_eq!(report.by_provider.get("anthropic"), Some(&2));
    assert_eq!(report.by_provider.get("google"), Some(&1));
    assert_eq!(report.by_provider.get("opencode"), Some(&1), "the written csv (data) is not taken from a tool write");

    let all = all_rows(&db);
    let by_name = |n: &str| all.iter().find(|a| a.path.ends_with(n)).unwrap_or_else(|| panic!("{n} missing"));
    let p = by_name("rollout-plan.md");
    assert_eq!((p.kind.as_str(), p.title.as_str(), p.project.as_deref(), p.private), ("plan", "Rollout plan", Some("proj"), false));
    assert_eq!(p.sha256.as_deref().map(str::len), Some(64));
    let h = by_name("preview.html");
    assert_eq!((h.kind.as_str(), h.title.as_str()), ("html", "Live Preview"));
    let v = by_name("notes.md");
    assert_eq!(
        (v.kind.as_str(), v.title.as_str(), v.project.as_deref(), v.private),
        ("doc", "notes.md", Some("vault"), true),
        "a private row's title is its file name"
    );
    let d = by_name("flow.mmd");
    assert_eq!((d.kind.as_str(), d.provider.as_str(), d.session_id.as_str()), ("diagram", "opencode", "ses_1"));
    assert!(all.iter().all(|a| !a.path.ends_with("main.rs") && !a.path.ends_with(".env") && !a.path.contains("token")));
}

#[test]
fn dot_dot_aliases_land_in_the_private_project_and_one_file_is_one_row() {
    let w = world();
    let secret = w.vault.join("x.md");
    write(&secret, "# Secret heading");
    // Reached from the public project through `..`, and named directly by another session.
    let alias = w.proj.join("..").join("vault").join("x.md");
    let s1 = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&alias]), 5);
    let s2 = session("cl-2", Provider::Anthropic, &w.vault, &lines(&[&secret]), 6);
    let mut db = open(&w);
    pass(&w, &mut db, &[s1, s2], Vec::new(), IndexLimits::default(), true, 1_000);
    let all = all_rows(&db);
    assert_eq!(all.len(), 1, "one file, one row");
    assert_eq!((all[0].project.as_deref(), all[0].private, all[0].title.as_str()), (Some("vault"), true, "x.md"));
    assert!(!all[0].path.contains(".."));
}

#[cfg(windows)]
#[test]
fn a_mixed_case_spelling_is_the_same_file() {
    let w = world();
    let doc = w.vault.join("Plan.md");
    write(&doc, "# P");
    let upper = PathBuf::from(doc.to_string_lossy().to_uppercase().replace(".MD", ".md"));
    let s1 = session("a", Provider::Google, &w.proj, &lines(&[&doc]), 5);
    let s2 = session("b", Provider::Google, &w.proj, &lines(&[&upper]), 6);
    let mut db = open(&w);
    pass(&w, &mut db, &[s1, s2], Vec::new(), IndexLimits::default(), true, 1_000);
    let all = all_rows(&db);
    assert_eq!(all.len(), 1);
    assert!(all[0].private, "the vault project matched whatever the spelling");
}

#[test]
fn a_junction_or_link_is_followed_to_the_real_file() {
    let w = world();
    let real = w.vault.join("deep");
    write(&real.join("plan.md"), "# Deep");
    let link = w.proj.join("shortcut");
    #[cfg(windows)]
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(&real)
        .output()
        .is_ok_and(|o| o.status.success());
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&real, &link).is_ok();
    if !made {
        eprintln!("skipped: could not make a junction here");
        return;
    }
    let s = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&link.join("plan.md")]), 5);
    let mut db = open(&w);
    pass(&w, &mut db, &[s], Vec::new(), IndexLimits::default(), true, 1_000);
    let all = all_rows(&db);
    assert_eq!(all.len(), 1);
    assert!(all[0].private, "the link's target is in the private vault");
    assert!(!all[0].path.contains("shortcut"), "keyed by the real path");
}

#[test]
fn a_project_marked_private_later_flips_its_rows_on_the_next_pass() {
    let mut w = world();
    let doc = w.proj.join("design.md");
    write(&doc, "# Design notes");
    let s = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&doc]), 120);
    let mut db = open(&w);
    let now = Utc::now().timestamp();
    pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), IndexLimits::default(), false, now);
    assert!(!all_rows(&db)[0].private);

    w.config.machine.projects[0].private = true;
    // An incremental pass: the session is older than the last pass and is not scanned again.
    let r = pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), IndexLimits::default(), false, now + 60);
    assert_eq!((r.sessions_scanned, r.reprojected), (0, 1));
    let row = &all_rows(&db)[0];
    assert_eq!((row.private, row.title.as_str()), (true, "design.md"));

    w.config.machine.projects[0].private = false;
    pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), IndexLimits::default(), false, now + 120);
    let row = &all_rows(&db)[0];
    assert_eq!((row.private, row.title.as_str()), (false, "Design notes"));
}

#[test]
fn exclusions_cover_dot_folders_credentials_and_allow_the_known_roots() {
    let w = world();
    let roots = artifact_roots(&w.paths);
    let ex = |p: &Path| index_excluded(&canonical_path(p), &roots);
    // Dot-folders anywhere, except the known artifact roots.
    assert!(ex(&w.proj.join(".cache").join("notes.md")));
    let wt = w.proj.join(".claude").join("worktrees").join("x");
    assert!(!ex(&wt.join("docs").join("plan.md")), "a Claude Code worktree is a checkout");
    assert!(ex(&wt.join(".git").join("x.md")) && ex(&wt.join(".cache").join("x.md")), "dot-folders below it are not");
    assert!(ex(&w.proj.join(".claude").join("worktrees").join("plan.md")), "only inside a named worktree");
    assert!(ex(&w.proj.join(".claude").join("other").join("plan.md")));
    assert!(!ex(&w.proj.join(".opencode").join("plans").join("spec.md")));
    assert!(!ex(&w.proj.join(".opencode").join("artifacts").join("page.html")));
    assert!(ex(&w.proj.join(".opencode").join("other").join("spec.md")));
    let claude = w.paths.claude_projects_dir.parent().unwrap();
    assert!(!ex(&claude.join("plans").join("p.md")));
    assert!(ex(&claude.join("projects").join("p.md")), "only the plans/artifacts roots, not the rest of ~/.claude");
    assert!(!ex(&w.paths.agy_brain_dir.join("conv-1").join("plan.md")));
    assert!(ex(&w.paths.agy_brain_dir.join("conv-1").join(".hidden").join("plan.md")));
    let home = claude.parent().unwrap();
    assert!(!ex(&home.join(".codex").join("plans").join("p.md")));
    assert!(!ex(&home.join(".codex").join("artifacts").join("p.html")));
    assert!(ex(&home.join(".codex").join("sessions").join("p.md")));
    // Credential names, wherever they are.
    for name in ["auth.json", "credentials.md", "Credentials-backup.txt", "service-account-prod.json", "hosts.yml", "cert.pem",
        "server.key", "bundle.p12", "bundle.pfx", "id_rsa.md", "id_ed25519.txt"]
    {
        assert!(ex(&w.proj.join(name)), "{name}");
    }
    assert!(ex(&claude.join("plans").join("config.json")), "config.json under a dot-folder");
    assert!(!ex(&w.proj.join("config.json")), "a project's own config.json is fine");
    assert!(!ex(&w.proj.join("plan.md")));
    // `artifact_scan`'s own exclusions still apply.
    assert!(ex(&w.proj.join(".env")) && ex(&w.proj.join("my_secret.md")) && ex(&w.proj.join("keys").join("a.md")));
}

#[test]
fn files_in_a_claude_code_worktree_are_indexed_but_not_its_dot_folders() {
    let w = world();
    let wt = w.tmp.path().join("repo").join(".claude").join("worktrees").join("w1");
    let plan = wt.join("docs").join("plan.md");
    let page = wt.join("preview.html");
    let in_git = wt.join(".git").join("x.md");
    write(&plan, "# Worktree plan");
    write(&page, "<title>Preview</title>");
    write(&in_git, "# Git internals");
    let s = session("cl-wt", Provider::Anthropic, &wt, &lines(&[&plan, &page, &in_git]), 5);
    let oc = OpenCodeSession { record: session("ses_wt", Provider::OpenCode, &wt, "", 1), written_files: vec![in_git.clone()] };
    let mut db = open(&w);
    pass(&w, &mut db, &[s], vec![oc], IndexLimits::default(), true, 1_000);
    let mut titles: Vec<String> = all_rows(&db).into_iter().map(|a| a.title).collect();
    titles.sort();
    assert_eq!(titles, ["Preview", "Worktree plan"]);
}

#[test]
fn tool_writes_count_only_as_doc_plan_html_or_diagram() {
    let w = world();
    let names = ["a.md", "b.html", "c.svg", "d.csv", "e.png", "f.json", "g.pdf"];
    let files: Vec<PathBuf> = names.iter().map(|n| w.proj.join(n)).collect();
    for f in &files {
        write(f, "x");
    }
    let oc = OpenCodeSession { record: session("ses_1", Provider::OpenCode, &w.proj, "", 1), written_files: files };
    let mut db = open(&w);
    pass(&w, &mut db, &[], vec![oc], IndexLimits::default(), true, 1_000);
    let mut kinds: Vec<String> = all_rows(&db).into_iter().map(|a| a.kind).collect();
    kinds.sort();
    assert_eq!(kinds, ["diagram", "doc", "doc", "html"]);
}

#[test]
fn the_file_budget_counts_only_real_candidates_and_a_short_pass_continues_next_time() {
    let w = world();
    let files: Vec<PathBuf> = (0..3).map(|i| w.proj.join(format!("n{i}.md"))).collect();
    for f in &files {
        write(f, "# N");
    }
    // Code and excluded paths come first in the message; they must not use the budget.
    let code = w.proj.join("x.rs");
    let secret = w.proj.join("secret.md");
    write(&code, "x");
    write(&secret, "x");
    let mut refs: Vec<&Path> = vec![&code, &secret];
    refs.extend(files.iter().map(PathBuf::as_path));
    let s = session("cl-1", Provider::Anthropic, &w.proj, &lines(&refs), 5);
    let limits = IndexLimits { max_files: 1, ..IndexLimits::default() };
    let mut db = open(&w);
    let now = Utc::now().timestamp();
    let r1 = pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), limits, false, now);
    assert!(r1.truncated);
    assert_eq!(r1.upserted, 1);
    assert_eq!(db.artifact_index_last_pass(), None, "a truncated pass does not move the last-pass time");
    let r2 = pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), limits, false, now + 1);
    assert_eq!((r2.upserted, r2.truncated), (1, true), "continues where it stopped");
    let r3 = pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), limits, false, now + 2);
    assert_eq!((r3.upserted, r3.truncated, r3.total), (1, false, 3));
    assert_eq!(db.artifact_index_last_pass(), Some(now + 2));
}

#[test]
fn a_stop_request_ends_the_pass_early_and_leaves_the_last_pass_time() {
    let w = world();
    let doc = w.proj.join("a.md");
    write(&doc, "# A");
    let s = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&doc]), 5);
    let mut db = open(&w);
    let input = PassInput {
        paths: &w.paths,
        config: &w.config,
        sessions: std::slice::from_ref(&s),
        opencode: Ok(Vec::new()),
        limits: IndexLimits::default(),
        full: false,
        now: 10,
    };
    let r = run_pass(&mut db, input, &|| true).unwrap();
    assert!(r.interrupted && r.truncated);
    assert_eq!((r.sessions_scanned, r.upserted), (0, 0));
    assert_eq!(db.artifact_index_last_pass(), None);

    // A busy OpenCode store also leaves the time, but the rest is indexed.
    let input = PassInput {
        paths: &w.paths,
        config: &w.config,
        sessions: std::slice::from_ref(&s),
        opencode: Err(crate::opencode_store::ReadError::Busy),
        limits: IndexLimits::default(),
        full: false,
        now: 20,
    };
    let r = run_pass(&mut db, input, &|| false).unwrap();
    assert!(r.opencode_busy && r.truncated);
    assert_eq!(r.upserted, 1);
    assert_eq!(db.artifact_index_last_pass(), None);
}

#[test]
fn passes_are_incremental_and_vanished_files_are_flagged_even_while_their_session_is_scanned() {
    let w = world();
    let a = w.proj.join("a.md");
    let b = w.proj.join("b.md");
    write(&a, "# A");
    write(&b, "# B");
    set_mtime(&a, 3600);
    let s = session("cl-1", Provider::Anthropic, &w.proj, &lines(&[&a, &b]), 5);
    let mut db = open(&w);
    let now = Utc::now().timestamp();
    assert_eq!(pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), IndexLimits::default(), false, now).upserted, 2);

    // Unchanged and older than the last pass: not scanned, only checked.
    let mut old = s.clone();
    old.updated_at = Some(Utc::now() - Duration::hours(2));
    let r2 = pass(&w, &mut db, std::slice::from_ref(&old), Vec::new(), IndexLimits::default(), false, now + 60);
    assert_eq!((r2.sessions_scanned, r2.upserted, r2.marked_missing), (0, 0, 0));

    // b vanishes while its session is still active (scanned again): flagged at once. a changes: read again.
    fs::remove_file(&b).unwrap();
    write(&a, "# A again, longer");
    let r3 = pass(&w, &mut db, std::slice::from_ref(&s), Vec::new(), IndexLimits::default(), true, now + 120);
    assert_eq!((r3.sessions_scanned, r3.upserted, r3.marked_missing, r3.total), (1, 1, 1, 1));
    let rows = all_rows(&db);
    let ra = rows.iter().find(|r| r.path.ends_with("a.md")).unwrap();
    assert_eq!((ra.title.as_str(), ra.session_id.as_str()), ("A again, longer", "cl-1"));
    assert!(rows.iter().find(|r| r.path.ends_with("b.md")).unwrap().missing);
}

#[test]
fn listing_json_is_shared_and_the_agent_view_leaves_private_rows_out() {
    let w = world();
    let secret = w.vault.join("plan.md");
    let public = w.proj.join("readme.md");
    write(&secret, "# Secret plan");
    write(&public, "# Readme");
    let s = session("agy-9", Provider::Google, &w.proj, &lines(&[&secret, &public]), 1);
    let mut db = HearthDb::open(&w.paths).unwrap();
    let input = PassInput {
        paths: &w.paths,
        config: &w.config,
        sessions: std::slice::from_ref(&s),
        opencode: Ok(Vec::new()),
        limits: IndexLimits::default(),
        full: true,
        now: 50,
    };
    run_pass(&mut db, input, &|| false).unwrap();
    let everything = artifacts_json(&w.paths, &ArtifactQuery::default(), true).unwrap();
    let v: serde_json::Value = serde_json::from_str(&everything).unwrap();
    assert_eq!(v["count"], 2);
    assert!(v["last_pass"].is_string());
    let agent = artifacts_json(&w.paths, &ArtifactQuery { exclude_private: true, ..Default::default() }, false).unwrap();
    assert!(!agent.contains('\n'), "compact");
    let v: serde_json::Value = serde_json::from_str(&agent).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["artifacts"][0]["title"], "Readme");
    assert!(!agent.contains("vault"));
}

#[test]
fn session_artifacts_reads_one_sessions_rows_read_only_with_its_private_rows() {
    let w = world();
    // Nothing built yet: empty, and neither reader creates hearth.db.
    assert_eq!(session_artifacts(&w.paths, "agy-a", 50).unwrap(), SessionFiles::default());
    assert!(HearthDb::open_read_only(&w.paths).is_err());
    assert!(!w.paths.db_path().exists());

    let secret = w.vault.join("plan.md");
    let public = w.proj.join("readme.md");
    let other = w.proj.join("other.md");
    write(&secret, "# Secret plan");
    write(&public, "# Readme");
    write(&other, "# Other");
    set_mtime(&secret, 300);
    set_mtime(&public, 200);
    let a = session("agy-a", Provider::Google, &w.proj, &lines(&[&secret, &public]), 1);
    let b = session("cl-b", Provider::Anthropic, &w.proj, &lines(&[&other]), 1);
    let mut db = HearthDb::open(&w.paths).unwrap();
    let input = PassInput {
        paths: &w.paths,
        config: &w.config,
        sessions: &[a, b],
        opencode: Ok(Vec::new()),
        limits: IndexLimits::default(),
        full: true,
        now: 50,
    };
    run_pass(&mut db, input, &|| false).unwrap();
    // Newer screenshots than the docs: they must not push the docs out of a small limit.
    let shots: Vec<ArtifactRow> = (0..3)
        .map(|i| {
            let path = w.proj.join(format!("shot{i}.png"));
            ArtifactRow {
                key: crate::artifact_scan::normalize_path_key(&path),
                path: path.display().to_string(),
                kind: "image".into(),
                title: format!("shot{i}.png"),
                provider: "google".into(),
                session_id: "agy-a".into(),
                session_cwd: None,
                project: Some("proj".into()),
                private: false,
                size: 3,
                mtime: Utc::now().timestamp() + 60,
                sha256: None,
            }
        })
        .collect();
    db.apply_artifact_changes(&ArtifactChanges { upserts: shots, ..Default::default() }, 60, false).unwrap();
    let images = all_rows(&db).iter().filter(|r| r.session_id == "agy-a" && r.kind == "image").count();
    assert_eq!(images, 3);

    let files = session_artifacts(&w.paths, "agy-a", 50).unwrap();
    assert_eq!(files.total, 2);
    assert_eq!(files.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["Readme", "plan.md"]);
    assert!(files.rows.iter().all(|r| r.session_id == "agy-a" && r.kind != "image"));
    assert!(files.rows.iter().any(|r| r.private), "the session's own private rows are shown to its viewer");
    let first = session_artifacts(&w.paths, "agy-a", 1).unwrap();
    assert_eq!((first.rows.len(), first.total), (1, 2), "the limit caps the rows, not the total");
    assert_eq!(first.rows[0].title, "Readme");
    let rows = session_artifacts(&w.paths, "cl-b", 50).unwrap().rows;
    assert_eq!(rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["Other"]);
    assert_eq!(session_artifacts(&w.paths, "nobody", 50).unwrap(), SessionFiles::default());
    assert_eq!(session_artifacts(&w.paths, "  ", 50).unwrap(), SessionFiles::default());

    let ro = HearthDb::open_read_only(&w.paths).unwrap();
    assert!(ro.conn.execute("DELETE FROM artifact_index", []).is_err(), "the reader cannot write");
}

#[test]
fn kinds_and_titles() {
    assert_eq!(index_kind(Path::new("x/plans/a.md")), Some("plan"));
    assert_eq!(index_kind(Path::new("x/spec.md")), Some("doc"));
    assert_eq!(index_kind(Path::new("x/report.pdf")), Some("doc"));
    assert_eq!(index_kind(Path::new("x/a.svg")), Some("diagram"));
    assert_eq!(index_kind(Path::new("x/a.png")), Some("image"));
    assert_eq!(index_kind(Path::new("x/a.csv")), Some("data"));
    assert_eq!(index_kind(Path::new("x/a.puml")), Some("diagram"));
    assert_eq!(index_kind(Path::new("x/a.rs")), None);
    assert_eq!(index_kind(Path::new("x/a.exe")), None);
    assert_eq!(markdown_title("intro\n#NoSpace\n## Two\n  # One  \n"), Some("One".into()));
    assert_eq!(markdown_title("---\ntitle: x\n---\nbody"), None);
    assert_eq!(html_title("<H1 class=x>Big</H1>"), Some("Big".into()));
    let tmp = tempdir();
    let f = tmp.path().join("t.md");
    fs::write(&f, format!("# \u{7}Bell\ttitle {}", "y".repeat(200))).unwrap();
    let t = title_for(&f);
    assert!(t.starts_with("Bell title yyy") && t.chars().count() == 80, "{t}");
    let txt = tmp.path().join("notes.txt");
    fs::write(&txt, "# Looks like a heading").unwrap();
    assert_eq!(title_for(&txt), "notes.txt");
    assert_eq!(title_for(&tmp.path().join("absent.md")), "absent.md");
    assert_eq!(title_of(&f, true), "t.md");
}

#[test]
fn hashes_stop_at_the_cap() {
    let tmp = tempdir();
    let f = tmp.path().join("big.md");
    fs::write(&f, vec![b'a'; 100]).unwrap();
    assert!(file_sha256(&f, 99).is_none());
    assert_eq!(file_sha256(&f, 100).map(|h| h.len()), Some(64));
}

#[test]
fn stamps_keep_what_the_recompute_needs() {
    // Compile-time guard: the recompute reads the stored folder and title, never the file.
    let st = ArtifactStamp {
        path: "p".into(),
        size: 0,
        mtime: 0,
        last_seen: 0,
        missing: false,
        session_cwd: Some("c".into()),
        project: None,
        private: false,
        title: "t".into(),
    };
    assert_eq!(st.session_cwd.as_deref(), Some("c"));
}
