//! The API keys a person gives Hearth, and the gateway's own key, in the operating system's encrypted store
//! ([`crate::os::vault`]).
//!
//! It is off until a program turns it on with [`open`], in its `main`: tests never see the person's own keys. It keeps
//! keys from other accounts, copied files and backups. A program that runs as the same person can still ask for them.

use crate::key_store::{default_env_filename, SecretKey};
use crate::model::Provider;
use crate::os::vault as store;
use std::ffi::OsStr;
use std::sync::OnceLock;

pub use crate::os::vault::NAME;

/// The gateway's entry. No provider's key file has this name.
const GATEWAY: &str = "gateway-certificate";

static OPEN: OnceLock<Vault> = OnceLock::new();

/// Hearth's entries in the store: those whose name starts with this.
#[derive(Debug)]
pub struct Vault(String);

/// Turns the store on for this program, on a system that has one.
pub fn open() {
    if store::AVAILABLE {
        OPEN.get_or_init(|| Vault::of(std::env::var_os("HEARTH_STATE_DIR").as_deref()));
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
            "" => Vault("Hearth/".to_string()),
            dir => Vault(format!("Hearth ({dir})/")),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(name: &str) -> Vault {
        Vault(format!("Hearth-test-{name}-{}/", std::process::id()))
    }

    /// Named as the provider's key file is, without its ending.
    fn entry(&self, provider: Provider) -> Result<String, String> {
        let file = default_env_filename(provider).ok_or_else(|| format!("{} does not use an API key", provider.label()))?;
        Ok(format!("{}{}", self.0, file.trim_end_matches(".env")))
    }

    pub fn has(&self, provider: Provider) -> bool {
        matches!(self.get(provider), Ok(Some(_)))
    }

    pub fn get(&self, provider: Provider) -> Result<Option<SecretKey>, String> {
        Ok(store::get(&self.entry(provider)?)?.map(SecretKey::new))
    }

    /// Takes the place of one that is there.
    pub fn save(&self, provider: Provider, key: &str) -> Result<(), String> {
        store::put(&self.entry(provider)?, key)
    }

    /// Whether there was one.
    pub fn remove(&self, provider: Provider) -> Result<bool, String> {
        store::delete(&self.entry(provider)?)
    }

    /// The gateway's certificate with its private key, as `gateway::certificate` writes them.
    pub(crate) fn gateway_certificate(&self) -> Result<Option<SecretKey>, String> {
        Ok(store::get(&format!("{}{GATEWAY}", self.0))?.map(SecretKey::new))
    }

    pub(crate) fn save_gateway_certificate(&self, text: &str) -> Result<(), String> {
        store::put(&format!("{}{GATEWAY}", self.0), text)
    }

    /// Removes every key of this Hearth's.
    pub fn clear(&self) -> Result<(), String> {
        for name in store::names(&self.0)? {
            store::delete(&name)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hearth_with_its_own_folder_has_its_own_keys() {
        let of = |d: Option<&str>| Vault::of(d.map(OsStr::new)).0;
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
}
