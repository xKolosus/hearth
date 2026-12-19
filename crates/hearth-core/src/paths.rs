use std::path::PathBuf;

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
            let d_code = PathBuf::from(r"D:\code");
            if d_code.exists() {
                code_roots.push(d_code);
            } else if let Ok(cwd) = std::env::current_dir() {
                if let Some(parent) = cwd.parent() {
                    code_roots.push(parent.to_path_buf());
                } else {
                    code_roots.push(cwd);
                }
            }
        }

        Self {
            agy_brain_dir,
            claude_projects_dir,
            hearth_state_dir,
            code_roots,
        }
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
}
