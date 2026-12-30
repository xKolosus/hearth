use std::path::{Path, PathBuf};

/// Where a picture pasted into a message is kept, for the agent to open.
pub fn pasted_dir() -> PathBuf {
    HearthPaths::discover().hearth_state_dir.join("pasted")
}

#[derive(Debug, Clone)]
pub struct HearthPaths {
    pub agy_brain_dir: PathBuf,
    pub claude_projects_dir: PathBuf,
    pub hearth_state_dir: PathBuf,
    pub code_roots: Vec<PathBuf>,
}

impl HearthPaths {
    pub fn discover() -> Self {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        let agy_brain_dir = std::env::var_os("HEARTH_AGY_BRAIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".gemini").join("antigravity-cli").join("brain"));

        let claude_projects_dir = std::env::var_os("HEARTH_CLAUDE_PROJECTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude").join("projects"));

        let hearth_state_dir = std::env::var_os("HEARTH_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".hearth"));

        let mut code_roots = Vec::new();
        if let Some(raw) = std::env::var_os("HEARTH_CODE_ROOTS") {
            for part in raw.to_string_lossy().split(';') {
                let p = part.trim();
                if !p.is_empty() {
                    code_roots.push(PathBuf::from(p));
                }
            }
        }
        if code_roots.is_empty() {
            code_roots = configured_code_roots(&hearth_state_dir);
        }
        if code_roots.is_empty() {
            code_roots = code_roots_of_sessions(&claude_projects_dir);
        }

        Self {
            agy_brain_dir,
            claude_projects_dir,
            hearth_state_dir,
            code_roots,
        }
    }

    /// The Antigravity app's brain folder (`~/.gemini/antigravity/brain`), beside agy's own (`antigravity-cli`); the two
    /// keep their conversations apart, in one format. `None` when it is not here.
    pub fn agy_app_brain_dir(&self) -> Option<PathBuf> {
        let cli = self.agy_brain_dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "antigravity-cli"))?;
        Some(cli.with_file_name("antigravity").join("brain")).filter(|p| p.is_dir())
    }

    /// T3 Code's Antigravity ACP brain folders (`~/.t3/userdata/providers/antigravity/<hash>/antigravity-acp/brain`),
    /// derived from `agy_brain_dir` so tests with custom paths never touch the real home folder.
    pub fn t3_agy_brain_dirs(&self) -> Vec<PathBuf> {
        let Some(cli) = self.agy_brain_dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "antigravity-cli")) else {
            return Vec::new();
        };
        let Some(home) = cli.parent().filter(|p| p.file_name().is_some_and(|n| n == ".gemini")).and_then(Path::parent) else {
            return Vec::new();
        };
        let root = home.join(".t3").join("userdata").join("providers").join("antigravity");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("antigravity-acp").join("brain"))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        dirs
    }

    /// Every folder Antigravity's conversations are in: agy's, the app's, and T3 Code's ACP dirs when present.
    pub fn agy_brain_dirs(&self) -> Vec<PathBuf> {
        std::iter::once(self.agy_brain_dir.clone())
            .chain(self.agy_app_brain_dir())
            .chain(self.t3_agy_brain_dirs())
            .collect()
    }

    /// Whether conversation `id` belongs to T3 Code's Antigravity ACP host rather than agy CLI.
    pub fn is_t3_agy_session(&self, id: &str) -> bool {
        is_plain_session_id(id)
            && !self.agy_brain_dir.join(id).is_dir()
            && self.t3_agy_brain_dirs().iter().any(|dir| dir.join(id).is_dir())
    }

    /// Whether conversation `id` belongs to the Antigravity app or T3 Code's ACP host: agy CLI would not find it under its own folder.
    pub fn is_agy_app_session(&self, id: &str) -> bool {
        is_plain_session_id(id)
            && !self.agy_brain_dir.join(id).is_dir()
            && self
                .agy_app_brain_dir()
                .into_iter()
                .chain(self.t3_agy_brain_dirs())
                .any(|dir| dir.join(id).is_dir())
    }

    /// The folder of Antigravity conversation `id`, whichever brain folder keeps it.
    pub fn agy_session_dir(&self, id: &str) -> PathBuf {
        if is_plain_session_id(id) {
            if let Some(dir) = self.agy_brain_dirs().into_iter().find(|d| d.join(id).is_dir()) {
                return dir.join(id);
            }
        }
        self.agy_brain_dir.join(id)
    }

    /// Claude Code's live registry (`~/.claude/sessions`), beside its projects folder.
    pub fn claude_sessions_dir(&self) -> PathBuf {
        self.claude_projects_dir.with_file_name("sessions")
    }

    pub fn runs_ledger_path(&self) -> PathBuf {
        self.hearth_state_dir.join("runs.jsonl")
    }

    pub fn claims_path(&self) -> PathBuf {
        self.hearth_state_dir.join("claims.json")
    }

    pub fn build_lock_path(&self) -> PathBuf {
        self.hearth_state_dir.join("build-lock.json")
    }

    pub fn quota_cache_path(&self) -> PathBuf {
        self.hearth_state_dir.join("quota-cache.json")
    }

    pub fn db_path(&self) -> PathBuf {
        self.hearth_state_dir.join("hearth.db")
    }

    /// OpenCode's own session store (`~/.local/share/opencode/opencode.db`, read only by Hearth). `HEARTH_OPENCODE_DB`
    /// overrides it; otherwise the home folder is the one Claude's projects folder sits in (`<home>/.claude/projects`),
    /// so paths built for a temp folder never reach the real store.
    pub fn opencode_db_path(&self) -> PathBuf {
        if let Some(p) = std::env::var_os(OPENCODE_DB_ENV).filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        let home = self
            .claude_projects_dir
            .parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join(".local").join("share").join("opencode").join("opencode.db")
    }
}

/// The code folders Settings names.
fn configured_code_roots(state_dir: &Path) -> Vec<PathBuf> {
    let config = std::fs::read_to_string(state_dir.join("config.json")).ok();
    let config: Option<serde_json::Value> = config.and_then(|s| serde_json::from_str(&s).ok());
    let roots = config.as_ref().and_then(|c| c.get("code_roots")?.as_array());
    let set = roots.into_iter().flatten().filter_map(|r| r.as_str()).map(str::trim).filter(|r| !r.is_empty());
    set.map(PathBuf::from).collect()
}

/// How many projects' sessions are looked at for the code folders, and how much of one session's start.
const LOOK_AT_PROJECTS: usize = 200;
const LOOK_AT_BYTES: u64 = 32 * 1024;

/// The folders the person's projects are in, most used first: Claude Code keeps one folder of sessions per project, and
/// each session says where it ran. Used until Settings names some.
fn code_roots_of_sessions(claude_projects_dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(PathBuf, usize)> = Vec::new();
    for project in std::fs::read_dir(claude_projects_dir).into_iter().flatten().flatten().take(LOOK_AT_PROJECTS) {
        let mut sessions = std::fs::read_dir(project.path()).into_iter().flatten().flatten().map(|f| f.path());
        let Some(session) = sessions.find(|f| f.extension().is_some_and(|e| e == "jsonl")) else { continue };
        let Some(root) = session_folder(&session).as_deref().and_then(code_root_of) else { continue };
        match found.iter_mut().find(|(r, _)| crate::repo::normalize_path_key(r) == crate::repo::normalize_path_key(&root)) {
            Some((_, n)) => *n += 1,
            None => found.push((root, 1)),
        }
    }
    found.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    found.into_iter().map(|(r, _)| r).collect()
}

/// The folder a Claude Code session ran in.
fn session_folder(session: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(session).ok()?.take(LOOK_AT_BYTES).read_to_end(&mut start).ok()?;
    String::from_utf8_lossy(&start).lines().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        Some(PathBuf::from(v.get("cwd")?.as_str()?))
    })
}

/// The folder that holds the git project `dir` is in (the main checkout's, for a worktree inside it).
fn code_root_of(dir: &Path) -> Option<PathBuf> {
    let project = dir.ancestors().filter(|a| a.join(".git").is_dir()).last()?;
    // Never a whole drive.
    project.parent().filter(|p| p.parent().is_some()).map(PathBuf::from)
}

/// Overrides [`HearthPaths::opencode_db_path`] (tests, unusual installs).
pub const OPENCODE_DB_ENV: &str = "HEARTH_OPENCODE_DB";

/// Names the external app that owns an Antigravity conversation from its transcript path (`"T3 Code"` or
/// `"the Antigravity app"`), or `None` when it belongs to `agy` CLI (which Hearth can resume directly).
pub fn agy_external_host_of_path(path: &Path) -> Option<&'static str> {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if parts.iter().any(|p| p == "antigravity-cli") {
        return None;
    }
    if parts.iter().any(|p| p == "antigravity-acp") {
        return Some("T3 Code");
    }
    if parts.windows(2).any(|w| w[0] == "antigravity" && w[1] == "brain") {
        return Some("the Antigravity app");
    }
    None
}

fn is_plain_session_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_folders_are_settings_own_else_where_the_sessions_ran() {
        let tmp = tempfile::TempDir::new().unwrap();
        let at = |p: &str| tmp.path().join(p);
        for project in ["work/a", "work/b", "play/c"] {
            std::fs::create_dir_all(at(project).join(".git")).unwrap();
        }
        let worktree = at("work/a/.claude/worktrees/w");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: elsewhere").unwrap();
        for (i, ran_in) in [at("play/c"), worktree, at("work/b"), at("no-git")].iter().enumerate() {
            let dir = at("claude").join(i.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let line = serde_json::json!({ "type": "user", "cwd": ran_in });
            std::fs::write(dir.join("s.jsonl"), format!("{{\"type\":\"summary\"}}\n{line}\n")).unwrap();
        }
        assert_eq!(code_roots_of_sessions(&at("claude")), [at("work"), at("play")], "the most used first");
        assert!(code_roots_of_sessions(&at("nothing")).is_empty());

        assert!(configured_code_roots(tmp.path()).is_empty());
        std::fs::write(at("config.json"), r#"{"code_roots": [" C:/mine ", ""]}"#).unwrap();
        assert_eq!(configured_code_roots(tmp.path()), [PathBuf::from("C:/mine")]);
    }

    #[test]
    fn the_antigravity_apps_conversations_are_found_beside_agys() {
        let tmp = tempfile::TempDir::new().unwrap();
        let gemini = tmp.path().join(".gemini");
        let mut p = HearthPaths {
            agy_brain_dir: gemini.join("antigravity-cli").join("brain"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("hearth"),
            code_roots: Vec::new(),
        };
        std::fs::create_dir_all(p.agy_brain_dir.join("in-agy")).unwrap();
        assert_eq!(p.agy_brain_dirs(), [p.agy_brain_dir.clone()], "no app here");
        let app = gemini.join("antigravity").join("brain");
        for id in ["in-app", "in-agy"] {
            std::fs::create_dir_all(app.join(id)).unwrap();
        }
        assert_eq!(p.agy_brain_dirs(), [p.agy_brain_dir.clone(), app.clone()]);
        assert_eq!(p.agy_session_dir("in-app"), app.join("in-app"));
        assert_eq!(p.agy_session_dir("in-agy"), p.agy_brain_dir.join("in-agy"), "agy's own comes first");
        let app_has = ["in-app", "in-agy", "nowhere", "../brain/in-app", ""].map(|id| p.is_agy_app_session(id));
        assert_eq!(app_has, [true, false, false, false, false]);
        // A folder named by hand (HEARTH_AGY_BRAIN) stands alone.
        p.agy_brain_dir = tmp.path().join("elsewhere").join("brain");
        assert_eq!(p.agy_brain_dirs().len(), 1);
    }

    #[test]
    fn t3_antigravity_acp_conversations_are_discovered_under_agy_home_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut p = HearthPaths {
            agy_brain_dir: tmp.path().join(".gemini").join("antigravity-cli").join("brain"),
            claude_projects_dir: tmp.path().join("claude"),
            hearth_state_dir: tmp.path().join("hearth"),
            code_roots: Vec::new(),
        };
        let t3_root = tmp.path().join(".t3").join("userdata").join("providers").join("antigravity");
        let b1 = t3_root.join("aaa").join("antigravity-acp").join("brain");
        let b2 = t3_root.join("bbb").join("antigravity-acp").join("brain");
        std::fs::create_dir_all(p.agy_brain_dir.join("in-cli")).unwrap();
        std::fs::create_dir_all(b2.join("in-t3-b")).unwrap();
        std::fs::create_dir_all(b1.join("in-t3-a")).unwrap();
        std::fs::create_dir_all(t3_root.join("no-acp")).unwrap();

        assert_eq!(p.agy_brain_dirs(), [p.agy_brain_dir.clone(), b1.clone(), b2.clone()]);
        assert_eq!(p.agy_session_dir("in-t3-a"), b1.join("in-t3-a"));
        assert_eq!(p.agy_session_dir("in-t3-b"), b2.join("in-t3-b"));
        assert!(p.is_agy_app_session("in-t3-a"));
        assert!(!p.is_agy_app_session("in-cli"));
        assert!(!p.is_agy_app_session("../in-t3-a"));

        // A custom HEARTH_AGY_BRAIN stands alone and never walks ~/.t3.
        p.agy_brain_dir = tmp.path().join("elsewhere").join("brain");
        assert_eq!(p.agy_brain_dirs().len(), 1);
    }

    #[test]
    fn the_opencode_store_sits_under_the_home_of_the_claude_projects_folder() {
        let p = HearthPaths {
            agy_brain_dir: PathBuf::from("/u/.gemini/antigravity-cli/brain"),
            claude_projects_dir: PathBuf::from("/u/.claude/projects"),
            hearth_state_dir: PathBuf::from("/u/.hearth"),
            code_roots: Vec::new(),
        };
        if std::env::var_os(OPENCODE_DB_ENV).is_none() {
            assert_eq!(
                p.opencode_db_path(),
                PathBuf::from("/u").join(".local").join("share").join("opencode").join("opencode.db")
            );
        }
    }
}
