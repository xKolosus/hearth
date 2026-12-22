//! Claude Code and Antigravity on this PC: whether they are here, how many sessions they have, and Hearth's tools in
//! their settings, always through their own commands.

use crate::payload::PROGRAMS;
use crate::place::Place;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Antigravity,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::ClaudeCode, Agent::Antigravity];

    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Antigravity => "Antigravity",
        }
    }

    /// How the registry entry names it, for the uninstall.
    pub fn id(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude",
            Agent::Antigravity => "agy",
        }
    }

    fn program(self, place: &Place) -> Option<&Path> {
        match self {
            Agent::ClaudeCode => place.claude.as_deref(),
            Agent::Antigravity => place.agy.as_deref(),
        }
    }

    fn sessions(self, place: &Place) -> usize {
        match self {
            Agent::ClaudeCode => claude_sessions(&place.paths.claude_projects_dir),
            Agent::Antigravity => place.paths.agy_brain_dirs().iter().map(|dir| agy_sessions(dir)).sum(),
        }
    }

    /// Adds Hearth's tools to it. `Ok(false)`: it has them already, from someone else.
    pub fn add_tools(self, place: &Place, folder: &Path) -> Result<bool, String> {
        let Some(program) = self.program(place) else { return Err(format!("{} is not on this PC", self.name())) };
        let mcp = folder.join(PROGRAMS[3]).to_string_lossy().to_string();
        let args: &[&str] = match self {
            Agent::ClaudeCode => &["mcp", "add", "--scope", "user", "hearth", "--", &mcp],
            Agent::Antigravity => &["mcp", "add", "hearth", &mcp],
        };
        match place.outside.run(program, args) {
            Ok(()) => Ok(true),
            Err(why) if why.contains("already exists") => Ok(false),
            Err(why) => Err(why),
        }
    }

    pub fn remove_tools(self, place: &Place) -> Result<(), String> {
        let Some(program) = self.program(place) else { return Ok(()) };
        let args: &[&str] = match self {
            Agent::ClaudeCode => &["mcp", "remove", "--scope", "user", "hearth"],
            Agent::Antigravity => &["mcp", "remove", "hearth"],
        };
        place.outside.run(program, args)
    }
}

/// The agents that are here, with how many sessions each has. Only file names are looked at.
pub fn found(place: &Place) -> Vec<(Agent, usize)> {
    Agent::ALL
        .into_iter()
        .map(|a| (a, a.sessions(place)))
        .filter(|&(a, sessions)| sessions > 0 || a.program(place).is_some())
        .collect()
}

/// One transcript per session in each project's folder; `agent-*` ones are subagents'.
fn claude_sessions(projects: &Path) -> usize {
    let is_session = |name: &str| name.ends_with(".jsonl") && !name.starts_with("agent-");
    entries(projects).iter().map(|project| entries(project).iter().filter(|f| is_session(&file_name(f))).count()).sum()
}

fn agy_sessions(brain: &Path) -> usize {
    entries(brain).iter().filter(|s| s.join(r".system_generated\logs\transcript.jsonl").is_file()).count()
}

fn entries(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::tests::TestPlace;
    use std::fs;

    #[test]
    fn sessions_are_counted_by_their_transcripts() {
        let t = TestPlace::with(|p| p.agy = None);
        assert_eq!(found(&t.place), [(Agent::ClaudeCode, 0)], "installed, not used yet");
        let project = t.place.paths.claude_projects_dir.join("D--code-orchard");
        fs::create_dir_all(project.join("1111")).unwrap();
        for name in ["1111.jsonl", "2222.jsonl", "agent-3.jsonl", "notes.txt"] {
            fs::write(project.join(name), "").unwrap();
        }
        let logs = t.place.paths.agy_brain_dir.join(r"abc\.system_generated\logs");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(t.place.paths.agy_brain_dir.join("empty")).unwrap();
        fs::write(logs.join("transcript.jsonl"), "").unwrap();
        assert_eq!(found(&t.place), [(Agent::ClaudeCode, 2), (Agent::Antigravity, 1)]);
    }

    #[test]
    fn tools_are_added_and_removed_with_the_agents_own_commands() {
        let t = TestPlace::new();
        let folder = Path::new(r"C:\H");
        for a in Agent::ALL {
            assert_eq!(a.add_tools(&t.place, folder), Ok(true));
            a.remove_tools(&t.place).unwrap();
        }
        assert_eq!(
            t.said(),
            [
                r"run claude.exe mcp add --scope user hearth -- C:\H\hearth-mcp.exe",
                "run claude.exe mcp remove --scope user hearth",
                r"run agy.exe mcp add hearth C:\H\hearth-mcp.exe",
                "run agy.exe mcp remove hearth",
            ]
        );
    }
}
