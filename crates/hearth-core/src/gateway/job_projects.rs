//! Which project a job of Anvil's belongs to, for a phone. The one place where this is decided: the queue the phone sees
//! and its change stamp both ask here.

use crate::anvil::{Slot, SlotId};
use crate::machine::MachineProject;
use crate::path_key::{canonical_project_parts, path_parts, project_in};
use std::collections::HashMap;
use std::path::Path;

pub struct JobProjects<'a> {
    projects: &'a [MachineProject],
    /// Each project's real folder. A job's folder is a real one too, whatever link the settings name.
    real: Vec<(Vec<String>, &'a MachineProject)>,
    /// The main folder of the repository each job runs in, where known: the same from every worktree of it.
    folders: HashMap<SlotId, String>,
}

impl<'a> JobProjects<'a> {
    pub fn new(projects: &'a [MachineProject], folders: HashMap<SlotId, String>) -> JobProjects<'a> {
        JobProjects { projects, real: canonical_project_parts(projects), folders }
    }

    /// The job's project: by the folder it runs in, else by the folder or name it gave. `None` when that is unknown,
    /// and when either of the two leads to a private project.
    pub fn of(&self, job: &Slot) -> Option<&'a MachineProject> {
        let runs_in = self.folders.get(&job.id).and_then(|f| self.by_folder(f));
        let repo = job.repo.trim();
        let gave = if repo.contains(['/', '\\']) { self.by_folder(repo) } else { self.by_name(repo) };
        if [runs_in, gave].into_iter().flatten().any(|p| p.private) {
            return None;
        }
        runs_in.or(gave)
    }

    fn by_folder(&self, folder: &str) -> Option<&'a MachineProject> {
        project_in(&path_parts(Path::new(folder)), &self.real)
    }

    /// The project with that name, a private one before any other. A private one also by its folder's name, which is what
    /// a job is called that says nothing else.
    fn by_name(&self, name: &str) -> Option<&'a MachineProject> {
        let same = |other: &str| other.to_lowercase() == name.to_lowercase();
        let folder_name = |p: &MachineProject| Path::new(&p.path).file_name().is_some_and(|n| same(&n.to_string_lossy()));
        self.projects.iter().filter(|p| same(&p.display_name()) || (p.private && folder_name(p))).min_by_key(|p| !p.private)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{job, project};
    use super::*;
    use crate::anvil::SlotState;

    /// The name of the project of a job that runs in `folder` and gives `repo`.
    fn name(folder: Option<&str>, repo: &str, projects: &[MachineProject]) -> Option<String> {
        let mut slot = job(7, SlotState::Running, None).slot;
        slot.repo = repo.into();
        let folders = folder.map(|f| (7, f.to_string())).into_iter().collect();
        JobProjects::new(projects, folders).of(&slot).map(|p| p.display_name())
    }

    fn projects() -> [MachineProject; 3] {
        let mut vault = project("/code/vault", "Blue");
        vault.private = true;
        [project("/code/shop", "shop"), vault, project("/code/api", "api")]
    }

    #[test]
    fn a_job_in_a_worktree_has_the_name_of_its_repositorys_project() {
        assert_eq!(name(Some("/code/shop"), "agent-a1b2", &projects()).as_deref(), Some("shop"));
        assert_eq!(name(Some("/code/shop"), "api", &projects()).as_deref(), Some("shop"), "its folder comes first");
        assert_eq!(name(Some("/elsewhere"), "api", &projects()).as_deref(), Some("api"), "a folder of no project tells nothing");
        assert_eq!(name(None, "agent-a1b2", &projects()), None);
        assert_eq!(name(None, "/code/shop/till", &projects()).as_deref(), Some("shop"));
    }

    #[test]
    fn a_private_project_stays_private_whichever_of_the_two_names_it() {
        assert_eq!(name(Some("/code/vault"), "shop", &projects()), None, "a worktree job that gives an allowed name");
        assert_eq!(name(Some("/code/vault"), "/code/shop", &projects()), None);
        for repo in ["blue", "/code/vault/x", "vault"] {
            assert_eq!(name(Some("/code/shop"), repo, &projects()), None, "{repo}");
            assert_eq!(name(None, repo, &projects()), None, "{repo}");
        }
    }
}
