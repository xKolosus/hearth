//! Which projects a phone sees, as ticked on the desktop under "Add a phone".
//!
//! They are kept apart from `machine.projects` on purpose: free and local models may work on a project of that list, and a
//! tick for the phone must never allow that. What is private there stays private here, whatever is ticked.

use crate::config::HearthConfig;
use crate::machine::MachineProject;
use crate::path_key::{is_within, path_parts, project_for_path};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneConfig {
    /// `None`: nothing was ticked yet. Then a phone sees the projects of `machine` that are not private.
    pub projects: Option<Vec<PhoneProject>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneProject {
    pub name: String,
    pub path: String,
    /// Not ticked, and named here because its folder is inside one that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// How a project stands on the list of ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    On,
    Off,
    /// Nothing was ever ticked or listed on this PC.
    NotAsked,
    /// Private: no phone can be given it.
    Private,
}

/// One line of the list, as the person leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticked {
    pub name: String,
    pub path: String,
    pub on: bool,
}

impl HearthConfig {
    /// The projects as the gateway reads them: it shows none that is private.
    pub fn phone_projects(&self) -> Vec<MachineProject> {
        let Some(ticked) = &self.phone.projects else { return self.machine.projects.clone() };
        let private = self.machine.projects.iter().filter(|p| p.private).cloned();
        let ticked = ticked.iter().map(|t| {
            let listed = self.machine.projects.iter().find(|p| same_folder(&p.path, &t.path));
            MachineProject {
                path: t.path.clone(),
                name: Some(t.name.clone()),
                private: t.hidden || self.is_private_folder(&t.path),
                spawn: listed.map(|p| p.spawn).unwrap_or_default(),
            }
        });
        private.chain(ticked).collect()
    }

    pub fn phone_tick(&self, path: &str) -> Tick {
        if self.is_private_folder(path) {
            return Tick::Private;
        }
        let on = match &self.phone.projects {
            Some(ticked) => ticked.iter().any(|t| !t.hidden && same_folder(&t.path, path)),
            None if self.machine.projects.iter().all(|p| p.private) => return Tick::NotAsked,
            None => project_for_path(Path::new(path), &self.machine.projects).is_some(),
        };
        if on { Tick::On } else { Tick::Off }
    }

    /// Keeps the ticks. A project that is off but lies inside a ticked one is written down as hidden, or the phone would
    /// see it as a part of the other. Those hidden before stay so when `list` does not name them.
    pub fn set_phone_projects(&mut self, list: &[Ticked]) {
        let on: Vec<&Ticked> = list.iter().filter(|t| t.on && !self.is_private_folder(&t.path)).collect();
        let inside = |path: &str| on.iter().any(|t| holds(&t.path, path));
        let unseen = |t: &&PhoneProject| t.hidden && !list.iter().any(|l| same_folder(&l.path, &t.path)) && inside(&t.path);
        let before: Vec<PhoneProject> = self.phone.projects.iter().flatten().filter(unseen).cloned().collect();
        let new = |t: &Ticked, hidden| PhoneProject { name: t.name.clone(), path: t.path.clone(), hidden };
        let off = list.iter().filter(|t| !t.on && inside(&t.path)).map(|t| new(t, true));
        let kept = on.iter().map(|t| new(t, false)).chain(off).chain(before).collect();
        self.phone.projects = Some(kept);
    }

    /// Marks `list`'s projects private, or not. Taking a mark away never gives a project to the free models: it is then
    /// one nobody said anything about.
    pub fn set_private_projects(&mut self, list: &[Ticked]) {
        for t in list {
            let at = self.machine.projects.iter().position(|p| same_folder(&p.path, &t.path));
            match (at, t.on) {
                (Some(i), true) => self.machine.projects[i].private = true,
                (Some(i), false) if self.machine.projects[i].private => drop(self.machine.projects.remove(i)),
                (None, true) => self.machine.projects.push(MachineProject { path: t.path.clone(), private: true, ..Default::default() }),
                _ => {}
            }
        }
    }

    /// Whether `path` itself is marked private, or lies in a project that is.
    pub fn is_private_folder(&self, path: &str) -> bool {
        project_for_path(Path::new(path), &self.machine.projects).is_some_and(|p| p.private)
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    path_parts(Path::new(a)) == path_parts(Path::new(b))
}

/// Whether `inner` lies inside `outer` and is not that folder itself.
pub fn holds(outer: &str, inner: &str) -> bool {
    let (outer, inner) = (path_parts(Path::new(outer)), path_parts(Path::new(inner)));
    outer != inner && is_within(&inner, &outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(path: &str, private: bool) -> MachineProject {
        MachineProject { path: path.into(), private, ..MachineProject::default() }
    }

    fn row(path: &str, on: bool) -> Ticked {
        Ticked { name: path.rsplit('/').next().unwrap().into(), path: path.into(), on }
    }

    /// The name of the project a phone would see `path` under.
    fn seen(cfg: &HearthConfig, path: &str) -> Option<String> {
        let projects = cfg.phone_projects();
        project_for_path(Path::new(path), &projects).filter(|p| !p.private).map(|p| p.display_name())
    }

    #[test]
    fn before_any_tick_the_listed_projects_count_as_they_did() {
        let mut cfg = HearthConfig::default();
        assert_eq!((cfg.phone_tick("/code/shop"), seen(&cfg, "/code/shop")), (Tick::NotAsked, None));
        cfg.machine.projects = vec![listed("/code/vault", true)];
        assert_eq!((cfg.phone_tick("/code/shop"), cfg.phone_tick("/code/vault")), (Tick::NotAsked, Tick::Private));
        cfg.machine.projects.push(listed("/code/shop", false));
        assert_eq!((cfg.phone_tick("/code/shop"), cfg.phone_tick("/code/api")), (Tick::On, Tick::Off));
        assert_eq!(seen(&cfg, "/code/shop/till").as_deref(), Some("shop"));
    }

    #[test]
    fn a_tick_shows_a_project_to_the_phone_and_allows_nothing_else() {
        let mut cfg = HearthConfig::default();
        cfg.set_phone_projects(&[row("/code/shop", true), row("/code/api", false)]);
        assert_eq!((seen(&cfg, "/code/shop/till").as_deref(), seen(&cfg, "/code/api")), (Some("shop"), None));
        assert_eq!((cfg.phone_tick("/code/shop"), cfg.phone_tick("/code/api"), cfg.phone_tick("/code/new")), (Tick::On, Tick::Off, Tick::Off));
        assert!(cfg.machine.projects.is_empty(), "free models get no project by it");
        // Every tick taken away is a choice too: the listed projects do not come back.
        cfg.machine.projects.push(listed("/code/shop", false));
        cfg.set_phone_projects(&[row("/code/shop", false)]);
        assert_eq!((seen(&cfg, "/code/shop"), cfg.phone_tick("/code/shop")), (None, Tick::Off));
    }

    #[test]
    fn a_project_without_a_tick_inside_a_ticked_one_is_not_seen() {
        let mut cfg = HearthConfig::default();
        cfg.set_phone_projects(&[row("/home/ada", true), row("/home/ada/diary", false), row("/code/api", false)]);
        assert_eq!(seen(&cfg, "/home/ada/notes").as_deref(), Some("ada"));
        assert_eq!((seen(&cfg, "/home/ada/diary"), seen(&cfg, "/home/ada/diary/2026")), (None, None));
        assert_eq!(cfg.phone_tick("/home/ada/diary"), Tick::Off);
        // The next list no longer has it (its sessions are gone, say): it stays hidden.
        cfg.set_phone_projects(&[row("/home/ada", true)]);
        assert_eq!(seen(&cfg, "/home/ada/diary"), None);
        cfg.set_phone_projects(&[row("/home/ada", true), row("/home/ada/diary", true)]);
        assert_eq!(seen(&cfg, "/home/ada/diary").as_deref(), Some("diary"));
    }

    #[test]
    fn a_private_project_stays_private_whatever_is_ticked() {
        let mut cfg = HearthConfig::default();
        cfg.machine.projects = vec![listed("/code/vault", true)];
        cfg.set_phone_projects(&[row("/code", true), row("/code/vault", true), row("/code/vault/deep", true)]);
        assert_eq!((seen(&cfg, "/code/vault"), seen(&cfg, "/code/vault/deep/x")), (None, None));
        assert_eq!(seen(&cfg, "/code/shop").as_deref(), Some("code"));
        // Made private after it was ticked.
        cfg.machine.projects.push(listed("/code/shop", true));
        cfg.phone.projects.as_mut().unwrap().push(PhoneProject { name: "shop".into(), path: "/code/shop".into(), hidden: false });
        assert_eq!((seen(&cfg, "/code/shop"), cfg.phone_tick("/code/shop")), (None, Tick::Private));
    }

    #[test]
    fn the_ticks_are_kept_in_the_settings_file() {
        let mut cfg = HearthConfig::default();
        let read = |cfg: &HearthConfig| serde_json::from_str::<HearthConfig>(&serde_json::to_string(cfg).unwrap()).unwrap();
        assert_eq!(read(&cfg).phone, PhoneConfig::default());
        cfg.set_phone_projects(&[row("/home/ada", true), row("/home/ada/diary", false)]);
        assert_eq!(read(&cfg).phone, cfg.phone);
        assert_eq!(serde_json::from_str::<HearthConfig>("{}").unwrap().phone.projects, None);
    }

    #[test]
    fn a_private_mark_shuts_a_project_and_taking_it_away_opens_it_to_no_free_model() {
        let mut cfg = HearthConfig::default();
        cfg.machine.projects = vec![listed("/code/shop", false)];
        cfg.set_phone_projects(&[row("/code/shop", true), row("/code/api", true)]);
        cfg.set_private_projects(&[row("/code/shop", true), row("/code/api", true), row("/code/new", false)]);
        assert_eq!(cfg.machine.projects.iter().map(|p| (p.path.as_str(), p.private)).collect::<Vec<_>>(), [("/code/shop", true), ("/code/api", true)]);
        assert_eq!((seen(&cfg, "/code/shop"), cfg.phone_tick("/code/api")), (None, Tick::Private), "its tick for the phone does not count now");
        cfg.set_private_projects(&[row("/code/shop", false), row("/code/api", true)]);
        assert!(!cfg.is_private_folder("/code/shop") && cfg.is_private_folder("/code/api/src"));
        assert!(cfg.machine.projects.iter().all(|p| p.private), "no project is open to the free models by it");
        // One the free models may work on stays so while nobody marks it.
        cfg.machine.projects = vec![listed("/code/shop", false)];
        cfg.set_private_projects(&[row("/code/shop", false)]);
        assert_eq!(cfg.machine.projects.len(), 1);
    }
}
