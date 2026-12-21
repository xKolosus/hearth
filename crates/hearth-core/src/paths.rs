use std::path::PathBuf;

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

/// Overrides [`HearthPaths::opencode_db_path`] (tests, unusual installs).
pub const OPENCODE_DB_ENV: &str = "HEARTH_OPENCODE_DB";

#[cfg(test)]
mod tests {
    use super::*;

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
