//! The API keys a person gives Hearth, the gateway's own key and the ones to other PCs, in the operating system's encrypted store
//! ([`crate::os::vault`]).
//!
//! It is off until a program turns it on with [`open`], in its `main`: tests never see the person's own keys. It keeps
//! keys from other accounts, copied files and backups. A program that runs as the same person can still ask for them.
//!
//! While the PC is busy, Windows can say for some seconds that an entry it has is not there. So a mark, an empty file
//! named as the entry, says that a key was saved: only a marked key that seems gone is asked for again. Whoever needs
//! the key itself waits up to [`PATIENCE`] for it, never on a window's thread; [`Vault::has`] goes by the mark at once.

use crate::key_store::{default_env_filename, SecretKey};
use crate::model::Provider;
use crate::os::vault as store;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub use crate::os::vault::NAME;

/// The gateway's entry. No provider's key file has this name.
const GATEWAY: &str = "gateway-certificate";

/// How long an entry that is known may seem gone before that is believed. The longest seen was 5.6 s.
pub(crate) const PATIENCE: Duration = Duration::from_secs(8);

static OPEN: OnceLock<Vault> = OnceLock::new();

/// Hearth's entries in the store.
#[derive(Debug)]
pub struct Vault {
    /// What their names start with.
    prefix: String,
    /// The folder of the marks.
    marks: Option<PathBuf>,
    patience: Duration,
    #[cfg(test)]
    stand_in: Option<stand_in::Store>,
}

/// Turns the store on for this program, on a system that has one.
pub fn open() {
    if store::AVAILABLE {
        OPEN.get_or_init(|| Vault {
            marks: Some(crate::HearthPaths::discover().hearth_state_dir.join("saved-keys")),
            ..Vault::of(std::env::var_os("HEARTH_STATE_DIR").as_deref())
        });
    }
}

/// The store, where it is on.
pub fn vault() -> Option<&'static Vault> {
    OPEN.get()
}

impl Vault {
    /// The entries of the Hearth that `HEARTH_STATE_DIR` names; one with a folder of its own has keys of its own too.
    pub fn of(state_dir: Option<&OsStr>) -> Vault {
        let dir = state_dir.map(|d| d.to_string_lossy().trim().to_lowercase().replace('\\', "/")).unwrap_or_default();
        match dir.trim_end_matches('/') {
            "" => Vault::named("Hearth/".to_string()),
            dir => Vault::named(format!("Hearth ({dir})/")),
        }
    }

    fn named(prefix: String) -> Vault {
        Vault {
            prefix,
            marks: None,
            patience: PATIENCE,
            #[cfg(test)]
            stand_in: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(name: &str) -> Vault {
        Vault::named(format!("Hearth-test-{name}-{}/", std::process::id()))
    }

    /// One whose entries are in memory only, and that can say one is not there as a busy Windows does.
    #[cfg(test)]
    pub(crate) fn for_test_in_memory(marks: PathBuf, patience: Duration) -> Vault {
        Vault { marks: Some(marks), patience, stand_in: Some(stand_in::Store::default()), ..Vault::named("Hearth-stand-in/".to_string()) }
    }

    /// The next `times` looks find nothing, whatever is there.
    #[cfg(test)]
    pub(crate) fn busy_for(&self, times: u32) {
        self.stand_in.as_ref().unwrap().misses.store(times, std::sync::atomic::Ordering::SeqCst);
    }

    fn read(&self, id: &str) -> Result<Option<SecretKey>, String> {
        let name = format!("{}{id}", self.prefix);
        #[cfg(test)]
        if let Some(made) = &self.stand_in {
            return Ok(made.get(&name).map(SecretKey::new));
        }
        Ok(store::get(&name)?.map(SecretKey::new))
    }

    fn write(&self, id: &str, text: &str) -> Result<(), String> {
        let name = format!("{}{id}", self.prefix);
        #[cfg(test)]
        if let Some(made) = &self.stand_in {
            return made.put(name, text);
        }
        store::put(&name, text)
    }

    fn delete(&self, id: &str) -> Result<bool, String> {
        let name = format!("{}{id}", self.prefix);
        #[cfg(test)]
        if let Some(made) = &self.stand_in {
            return Ok(made.delete(&name));
        }
        store::delete(&name)
    }

    fn ids(&self) -> Result<Vec<String>, String> {
        #[cfg(test)]
        if let Some(made) = &self.stand_in {
            return Ok(made.names().iter().filter_map(|n| n.strip_prefix(&self.prefix)).map(str::to_string).collect());
        }
        Ok(store::names(&self.prefix)?.iter().filter_map(|n| n.strip_prefix(&self.prefix)).map(str::to_string).collect())
    }

    /// An entry is named as the provider's key file is, without its ending.
    fn id(provider: Provider) -> Result<&'static str, String> {
        let file = default_env_filename(provider).ok_or_else(|| format!("{} does not use an API key", provider.label()))?;
        Ok(file.trim_end_matches(".env"))
    }

    fn is_marked(&self, id: &str) -> bool {
        self.marks.as_ref().is_some_and(|dir| dir.join(id).is_file())
    }

    /// A mark that cannot be written costs only the patience.
    fn mark(&self, id: &str, there: bool) {
        let Some(dir) = &self.marks else { return };
        if there == self.is_marked(id) {
            return;
        }
        let _ = match there {
            true => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(id), "")),
            false => std::fs::remove_file(dir.join(id)),
        };
    }

    /// Looks until something is there, no longer than the patience, and only once for an entry nobody knows.
    fn patiently<T>(&self, id: &str, mut look: impl FnMut() -> Result<Option<T>, String>) -> Result<Option<T>, String> {
        let until = Instant::now() + self.patience;
        loop {
            if let Some(found) = look()? {
                return Ok(Some(found));
            }
            if !self.is_marked(id) || Instant::now() >= until {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(100).min(self.patience / 10));
        }
    }

    /// Whether a key is saved, as far as is known now. Never waits.
    pub fn has(&self, provider: Provider) -> bool {
        let Ok(id) = Self::id(provider) else { return false };
        self.is_marked(id) || {
            // One saved before there were marks gets its mark here.
            let there = matches!(self.read(id), Ok(Some(_)));
            if there {
                self.mark(id, true);
            }
            there
        }
    }

    /// The key. It can take [`PATIENCE`] to say that a known one is gone.
    pub fn get(&self, provider: Provider) -> Result<Option<SecretKey>, String> {
        let id = Self::id(provider)?;
        let key = self.patiently(id, || self.read(id))?;
        self.mark(id, key.is_some());
        Ok(key)
    }

    /// Takes the place of one that is there. An error when it reads back as something else.
    pub fn save(&self, provider: Provider, key: &str) -> Result<(), String> {
        let id = Self::id(provider)?;
        self.write(id, key)?;
        self.mark(id, true);
        match self.read(id)? {
            Some(kept) if kept.expose() != key => Err("it did not read back the same".to_string()),
            // Not there a moment after it was saved: the store is busy, and said that it has it.
            _ => Ok(()),
        }
    }

    /// Whether there was one. It can take [`PATIENCE`] when a known one seems gone.
    pub fn remove(&self, provider: Provider) -> Result<bool, String> {
        let id = Self::id(provider)?;
        let gone = self.patiently(id, || Ok(self.delete(id)?.then_some(())))?;
        self.mark(id, false);
        Ok(gone.is_some())
    }

    /// The gateway's certificate with its private key, as `gateway::certificate` writes them.
    pub(crate) fn gateway_certificate(&self) -> Result<Option<SecretKey>, String> {
        self.read(GATEWAY)
    }

    pub(crate) fn save_gateway_certificate(&self, text: &str) -> Result<(), String> {
        self.write(GATEWAY, text)
    }

    /// The entry of another PC, by its certificate's fingerprint.
    fn other_pc_id(fingerprint: &str) -> String {
        format!("other-pc-{fingerprint}")
    }

    /// What proves this PC to another one. It can take [`PATIENCE`] to say that a known one is gone.
    pub(crate) fn other_pc(&self, fingerprint: &str) -> Result<Option<SecretKey>, String> {
        let id = Self::other_pc_id(fingerprint);
        self.patiently(&id, || self.read(&id))
    }

    pub(crate) fn save_other_pc(&self, fingerprint: &str, token: &str) -> Result<(), String> {
        let id = Self::other_pc_id(fingerprint);
        self.write(&id, token)?;
        self.mark(&id, true);
        Ok(())
    }

    pub(crate) fn remove_other_pc(&self, fingerprint: &str) -> Result<(), String> {
        let id = Self::other_pc_id(fingerprint);
        self.patiently(&id, || Ok(self.delete(&id)?.then_some(())))?;
        self.mark(&id, false);
        Ok(())
    }

    /// Removes every key of this Hearth's, also the known ones that seem gone at first.
    pub fn clear(&self) -> Result<(), String> {
        let until = Instant::now() + self.patience;
        loop {
            for id in self.ids()? {
                self.delete(&id)?;
                self.mark(&id, false);
            }
            let known = self.marks.as_ref().and_then(|dir| std::fs::read_dir(dir).ok()).is_some_and(|mut left| left.next().is_some());
            if !known || Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(100).min(self.patience / 10));
        }
        if let Some(dir) = &self.marks {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }
}

#[cfg(test)]
mod stand_in {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::sync::Mutex;

    #[derive(Debug, Default)]
    pub struct Store {
        entries: Mutex<BTreeMap<String, String>>,
        pub misses: AtomicU32,
    }

    impl Store {
        fn misses(&self) -> bool {
            self.misses.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok()
        }
        pub fn get(&self, name: &str) -> Option<String> {
            if self.misses() { None } else { self.entries.lock().unwrap().get(name).cloned() }
        }
        pub fn put(&self, name: String, text: &str) -> Result<(), String> {
            self.entries.lock().unwrap().insert(name, text.to_string());
            Ok(())
        }
        pub fn delete(&self, name: &str) -> bool {
            !self.misses() && self.entries.lock().unwrap().remove(name).is_some()
        }
        pub fn names(&self) -> Vec<String> {
            if self.misses() { Vec::new() } else { self.entries.lock().unwrap().keys().cloned().collect() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hearth_with_its_own_folder_has_its_own_keys() {
        let of = |d: Option<&str>| Vault::of(d.map(OsStr::new)).prefix;
        assert_eq!(of(None), "Hearth/");
        assert_eq!(of(Some("  ")), "Hearth/");
        assert_eq!(of(Some(r"C:\Temp\Second\")), "Hearth (c:/temp/second)/");
        assert!(!of(Some("x")).starts_with(&of(None)), "clearing one leaves the other");
        assert!(vault().is_none(), "a test never opens the person's own store");
    }

    #[cfg(windows)]
    #[test]
    fn clearing_removes_only_its_own() {
        let (mine, other) = (Vault::for_test("clear-a"), Vault::for_test("clear-b"));
        mine.save(Provider::Groq, "made-up-1").unwrap();
        mine.save(Provider::Mistral, "made-up-2").unwrap();
        other.save(Provider::Groq, "made-up-3").unwrap();
        let cleared = mine.clear();
        let left = (mine.has(Provider::Groq), mine.has(Provider::Mistral), other.has(Provider::Groq));
        other.clear().unwrap();
        cleared.unwrap();
        assert_eq!(left, (false, false, true));
        assert!(mine.save(Provider::Anthropic, "made-up").is_err(), "Claude takes no key here");
    }

    /// A store in memory with a patience of `ms`, and the folder of its marks.
    fn made(ms: u64) -> (tempfile::TempDir, Vault) {
        let tmp = tempfile::tempdir().unwrap();
        let vault = Vault::for_test_in_memory(tmp.path().join("saved-keys"), Duration::from_millis(ms));
        (tmp, vault)
    }

    fn read(vault: &Vault, provider: Provider) -> Option<String> {
        vault.get(provider).unwrap().map(|k| k.expose().to_string())
    }

    #[test]
    fn a_saved_key_a_busy_store_calls_missing_is_waited_for_and_never_said_to_be_missing() {
        let (tmp, vault) = made(60_000);
        vault.save(Provider::Groq, "made-up").unwrap();
        vault.busy_for(3);
        let t = Instant::now();
        assert!(vault.has(Provider::Groq) && t.elapsed() < Duration::from_secs(5), "a page is told at once");
        assert_eq!(read(&vault, Provider::Groq).as_deref(), Some("made-up"));
        // Nobody waits for a key nobody saved.
        vault.busy_for(1);
        let t = Instant::now();
        assert!(!vault.has(Provider::Mistral) && read(&vault, Provider::Mistral).is_none() && t.elapsed() < Duration::from_secs(5));
        // Saving while it is busy is no error, and the mark holds the name only.
        vault.busy_for(1);
        vault.save(Provider::Vercel, "made-up-too").unwrap();
        for mark in std::fs::read_dir(tmp.path().join("saved-keys")).unwrap() {
            assert_eq!(std::fs::read(mark.unwrap().path()).unwrap(), b"");
        }
    }

    #[test]
    fn a_key_saved_before_there_were_marks_gets_one_when_it_is_first_seen() {
        let (tmp, vault) = made(60_000);
        vault.save(Provider::Groq, "made-up").unwrap();
        std::fs::remove_dir_all(tmp.path().join("saved-keys")).unwrap();
        assert!(vault.has(Provider::Groq));
        vault.busy_for(2);
        assert_eq!(read(&vault, Provider::Groq).as_deref(), Some("made-up"));
    }

    #[test]
    fn a_key_taken_away_outside_hearth_is_missing_once_the_patience_is_over() {
        let (_tmp, vault) = made(50);
        vault.save(Provider::Groq, "made-up").unwrap();
        assert!(vault.delete("groq").unwrap());
        assert!(vault.has(Provider::Groq), "not known yet");
        assert!(read(&vault, Provider::Groq).is_none());
        assert!(!vault.has(Provider::Groq));
    }

    #[test]
    fn a_busy_store_does_not_keep_a_key_that_was_to_be_removed() {
        let (tmp, vault) = made(60_000);
        for provider in [Provider::Groq, Provider::Mistral] {
            vault.save(provider, "made-up").unwrap();
        }
        vault.busy_for(2);
        assert_eq!((vault.remove(Provider::Groq), vault.has(Provider::Groq)), (Ok(true), false));
        assert_eq!(vault.remove(Provider::Groq), Ok(false), "there is none now");
        // As the uninstaller does.
        vault.busy_for(2);
        vault.clear().unwrap();
        assert!(vault.ids().unwrap().is_empty() && !tmp.path().join("saved-keys").exists());
    }
}
