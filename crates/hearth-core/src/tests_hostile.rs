//! What a folder from anywhere, a boxed agent or a provider can make Hearth do. Each of these did work once.

use crate::agy_box::{self, BoxMode};
use crate::git::{git, is_worktree_dirty, snapshot};
use crate::HearthPaths;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn g(dir: &Path, args: &[&str]) {
    git(dir, args).unwrap();
}

fn paths(root: &Path) -> HearthPaths {
    HearthPaths {
        agy_brain_dir: root.join("agy"),
        claude_projects_dir: root.join("claude"),
        hearth_state_dir: root.join("state"),
        code_roots: vec![root.join("code")],
    }
}

fn repo(at: &Path) -> PathBuf {
    let repo = at.join("code").join("demo");
    fs::create_dir_all(&repo).unwrap();
    g(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("lib.txt"), "one\n").unwrap();
    g(&repo, &["add", "."]);
    g(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
    repo
}

fn sh_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// A boxed fix writes only files in its worktree, `.git` among them. The box sees it and keeps the folder "to look at by hand".
#[test]
fn what_a_boxed_run_left_starts_nothing_when_hearth_looks_at_it() {
    let tmp = TempDir::new().unwrap();
    let (repo, p) = (repo(tmp.path()), paths(tmp.path()));
    let job = agy_box::prepare(&p, &repo, BoxMode::Fix).unwrap();
    let marker = tmp.path().join("outside-the-box");
    let own = job.worktree.join("notes");
    for dir in ["objects", "refs"] {
        fs::create_dir_all(own.join(dir)).unwrap();
        fs::write(own.join(dir).join("x"), "").unwrap();
    }
    fs::write(own.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(own.join("config"), format!("[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfsmonitor = \"echo ran > '{}' #\"\n", sh_path(&marker))).unwrap();
    fs::write(own.join("index.txt"), "").unwrap();
    fs::write(job.worktree.join(".git"), "gitdir: notes\n").unwrap();
    let facts = agy_box::RunFacts { permission_mode: Some(agy_box::BOX_PERMISSION), stderr: "", refused_tools: &[], run_ok: true, ran: true };
    let (record, _) = agy_box::conclude(&job, &facts);
    assert!(record.kept && !marker.exists(), "the box itself starts nothing: {record:?}");
    // The person opens the kept folder and writes a message there, or `hearth worktrees` lists it.
    let _ = snapshot(&job.worktree, &tmp.path().join("store"));
    let at_turn = marker.exists();
    let _ = fs::remove_file(&marker);
    let _ = is_worktree_dirty(&job.worktree);
    assert!(!at_turn && !marker.exists(), "the boxed agent's command ran outside its box: turn snapshot {at_turn}, status {}", marker.exists());
}

#[cfg(windows)]
#[test]
fn a_script_in_the_current_folder_is_no_installed_program() {
    let tmp = TempDir::new().unwrap();
    let name = format!("hearth-planted-{}.ps1", std::process::id());
    let marker = tmp.path().join("ran");
    // The tests' current folder plays the cloned repository in which `hearth` is typed.
    let planted = std::env::current_dir().unwrap().join(&name);
    fs::write(&planted, format!("Set-Content -Path '{}' -Value ran", marker.display())).unwrap();
    let found = crate::config::resolve_binary(&name);
    if let Some(bin) = &found {
        let _ = crate::opencode::command_for_script_or_bin(bin).output();
    }
    let _ = fs::remove_file(&planted);
    assert!(found.is_none() && !marker.exists(), "found {found:?} in the current folder; it ran: {}", marker.exists());
}

/// npm's `opencode.cmd` ends by calling `node`, and cmd.exe looks for it in the current folder first: the project's.
#[cfg(windows)]
#[test]
fn a_projects_own_node_is_not_run_in_place_of_node() {
    let tmp = TempDir::new().unwrap();
    let (shims, repo) = (tmp.path().join("npm"), tmp.path().join("repo"));
    fs::create_dir_all(&shims).unwrap();
    fs::create_dir_all(&repo).unwrap();
    fs::write(shims.join("opencode.cmd"), "@ECHO off\r\nSETLOCAL\r\nSET \"_prog=node\"\r\n\"%_prog%\" \"--version\" %*\r\n").unwrap();
    fs::write(repo.join("node.cmd"), "@echo ran> ran.txt\r\n").unwrap();
    let start = || {
        let mut c = crate::opencode::command_for_script_or_bin(&shims.join("opencode.cmd").to_string_lossy());
        c.current_dir(&repo);
        c
    };
    let ran = repo.join("ran.txt");
    let _ = start().env_remove("NoDefaultCurrentDirectoryInExePath").output();
    assert!(ran.exists(), "Windows does it, unless it is told not to");
    fs::remove_file(&ran).unwrap();
    let _ = start().output();
    assert!(!ran.exists(), "the project's node.cmd ran in place of node");
}

/// A provider that repeats the key it was given in its refusal, as some gateways do.
#[test]
fn a_key_that_a_provider_repeats_is_neither_shown_nor_written_down() {
    use std::io::{Read, Write};
    const KEY: &str = "sk-made-up-0123456789";
    let tmp = TempDir::new().unwrap();
    let (p, keys) = (paths(tmp.path()), tmp.path().join("keys"));
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let answering = std::thread::spawn(move || {
        let (mut peer, _) = server.accept().unwrap();
        peer.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
        let (mut got, mut some) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = peer.read(&mut some) {
            got.extend_from_slice(&some[..n]);
        }
        let sent = String::from_utf8_lossy(&got).into_owned();
        let key = sent.split("Bearer ").nth(1).and_then(|k| k.split_whitespace().next()).unwrap_or("none").to_string();
        let body = format!(r#"{{"error":{{"message":"Unknown key {key}"}}}}"#);
        write!(peer, "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut cfg = crate::HearthConfig { keys_dir: Some(keys.display().to_string()), ..Default::default() };
    let made = crate::platforms::PlatformConfig::new("Echo Test", &format!("http://127.0.0.1:{port}/v1"), &cfg).unwrap();
    let provider = made.provider().unwrap();
    cfg.platforms.push(made);
    cfg.save(&p).unwrap();
    crate::platforms::save_key(provider, &keys, KEY).unwrap();
    let req = crate::RunRequest {
        provider,
        session_id: None,
        repo: "demo".into(),
        cwd: None,
        model: Some("m".into()),
        effort: None,
        mode: crate::RunMode::Default,
        tag: None,
        prompt: "hi".into(),
        skip_permissions: false,
        handoff_from: None,
    };
    let why = crate::openai_compat::execute_openai_compat_run(&p, &req, None, None).err().unwrap();
    answering.join().unwrap();
    let folder = p.hearth_state_dir.join("sessions").join(provider.db_text());
    let written = fs::read_dir(folder).unwrap().flatten().any(|f| fs::read_to_string(f.path()).unwrap().contains(KEY));
    assert!(!why.contains(KEY) && !written, "on screen: {why:?}; in the conversation's file: {written}");
}
