//! Platforms the person adds: any service with an OpenAI-compatible address (NaN, a server on this PC). `config.json`
//! keeps the name and the address; the key has its own `<id>.env` in the keys folder, like the other providers' keys.

use crate::config::{HearthConfig, ProviderConfig};
use crate::key_store::{self, SecretKey};
use crate::key_vault::{self, Vault};
use crate::model::Provider;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

/// Tells an added platform's id from a built-in provider's wherever one is written down.
const PREFIX: &str = "api-";
const MAX_ID: usize = 24;
const MAX_NAME: usize = 32;

/// What follows from an id alone, so a session of a platform since removed still reads as its own.
#[derive(PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Texts {
    db: String,
    env_file: String,
    env_vars: Vec<&'static str>,
}

/// An added platform, by its id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlatformId(&'static Texts);

impl std::fmt::Debug for PlatformId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.db)
    }
}

/// An added platform's name and address, as the config last gave them.
struct Known {
    name: String,
    tag: String,
    chat_url: Option<String>,
}

/// Each kept for as long as the process runs: a person adds a handful.
static TEXTS: Mutex<BTreeMap<String, &'static Texts>> = Mutex::new(BTreeMap::new());
static KNOWN: RwLock<BTreeMap<PlatformId, &'static Known>> = RwLock::new(BTreeMap::new());

fn is_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ID && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl PlatformId {
    fn new(id: &str) -> Option<PlatformId> {
        if !is_id(id) {
            return None;
        }
        let mut all = TEXTS.lock().unwrap_or_else(|e| e.into_inner());
        let texts = *all.entry(id.to_string()).or_insert_with(|| {
            let var: &'static str = Box::leak(format!("{}_API_KEY", id.replace('-', "_").to_ascii_uppercase()).into_boxed_str());
            Box::leak(Box::new(Texts { db: format!("{PREFIX}{id}"), env_file: format!("{id}.env"), env_vars: vec![var] }))
        });
        Some(PlatformId(texts))
    }

    /// Its text in hearth.db, in a session's folder name and on the command line: "api-nan".
    pub fn db_text(self) -> &'static str {
        &self.0.db
    }

    pub fn from_db_text(s: &str) -> Option<PlatformId> {
        PlatformId::new(s.strip_prefix(PREFIX)?)
    }

    /// Only one that was added here. For what comes from elsewhere: [`PlatformId::from_db_text`] keeps every id it is given.
    pub fn known_from_db_text(s: &str) -> Option<PlatformId> {
        KNOWN.read().unwrap_or_else(|e| e.into_inner()).keys().copied().find(|id| id.db_text() == s)
    }

    /// Also takes the bare id or the name of a platform the config has.
    pub fn parse(s: &str) -> Option<PlatformId> {
        let s = s.trim().to_ascii_lowercase();
        PlatformId::from_db_text(&s).or_else(|| {
            let known = KNOWN.read().unwrap_or_else(|e| e.into_inner());
            known.iter().find(|(p, k)| p.id() == s || k.name.to_ascii_lowercase() == s).map(|(p, _)| *p)
        })
    }

    fn id(self) -> &'static str {
        &self.0.db[PREFIX.len()..]
    }

    fn known(self) -> Option<&'static Known> {
        KNOWN.read().unwrap_or_else(|e| e.into_inner()).get(&self).copied()
    }

    /// The name it was given; its id once it is removed.
    pub fn name(self) -> &'static str {
        self.known().map_or(self.id(), |k| &k.name)
    }

    pub fn tag(self) -> &'static str {
        self.known().map_or(self.id(), |k| &k.tag)
    }

    pub fn chat_url(self) -> Option<&'static str> {
        self.known()?.chat_url.as_deref()
    }

    pub fn env_file(self) -> &'static str {
        &self.0.env_file
    }

    pub fn env_vars(self) -> &'static [&'static str] {
        &self.0.env_vars
    }

    /// Whether it runs on this PC, where a server usually asks for no key.
    pub fn is_local(self) -> bool {
        self.chat_url().and_then(host_of).is_some_and(is_loopback)
    }
}

/// A platform as `config.json` keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformConfig {
    pub id: String,
    pub name: String,
    /// Up to and without `/chat/completions`.
    pub url: String,
    #[serde(default = "in_use")]
    pub settings: ProviderConfig,
}

fn in_use() -> ProviderConfig {
    ProviderConfig {
        enabled: true,
        binary_path: String::new(),
        default_model: String::new(),
        default_effort: String::new(),
        skip_permissions_headless: false,
    }
}

/// What a platform no longer in the config has.
pub(crate) static REMOVED: ProviderConfig = ProviderConfig {
    enabled: false,
    binary_path: String::new(),
    default_model: String::new(),
    default_effort: String::new(),
    skip_permissions_headless: false,
};

impl PlatformConfig {
    /// A platform as the person typed it, or what is wrong with it.
    pub fn new(name: &str, url: &str, config: &HearthConfig) -> Result<PlatformConfig, String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(format!("Give it a name of up to {MAX_NAME} letters"));
        }
        let words: Vec<String> = name
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        let id: String = words.join("-").chars().take(MAX_ID).collect();
        let id = id.trim_matches('-').to_string();
        // Windows keeps these names for devices, whatever their extension.
        let device = ["con", "prn", "aux", "nul"].contains(&id.as_str())
            || (id.len() == 4 && (id.starts_with("com") || id.starts_with("lpt")) && id.ends_with(|c: char| c.is_ascii_digit()));
        if !is_id(&id) || device {
            return Err("Its name needs a few letters or digits".to_string());
        }
        let theirs = Provider::ALL.iter().find(|p| Provider::parse_cli(&id) == Some(**p) || key_store::default_env_filename(**p) == Some(&format!("{id}.env")));
        if let Some(p) = theirs {
            return Err(format!("Hearth already has {}. Give this one another name", p.label()));
        }
        if config.platforms.iter().any(|p| p.id == id) {
            return Err(format!("There is already a platform called {name}"));
        }
        Ok(PlatformConfig { id, name, url: clean_url(url)?, settings: in_use() })
    }

    pub fn provider(&self) -> Option<Provider> {
        PlatformId::new(&self.id).map(Provider::Added)
    }
}

/// The address without its last part. A key is only ever sent encrypted, or to this PC.
fn clean_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim().trim_end_matches('/');
    let raw = raw.strip_suffix("/chat/completions").unwrap_or(raw);
    // "https://" with nothing behind it is "https:" by now.
    if raw.is_empty() || raw.ends_with(':') {
        return Err("Give its address, such as https://api.example.com/v1".to_string());
    }
    let url = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let bad = || format!("\"{url}\" is not an address Hearth can use");
    if url.contains(|c: char| c.is_whitespace() || c.is_control() || "?#@\\\"".contains(c)) {
        return Err(bad());
    }
    let host = host_of(&url).filter(|h| !h.is_empty()).ok_or_else(bad)?;
    let scheme = url.split("://").next().unwrap_or_default().to_ascii_lowercase();
    match scheme.as_str() {
        "https" => Ok(url),
        "http" if is_loopback(host) => Ok(url),
        "http" => Err("Its address must start with https, so your key stays private".to_string()),
        _ => Err(bad()),
    }
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1.split('/').next()?;
    if let Some(v6) = rest.strip_prefix('[') {
        return v6.split_once(']').map(|(h, _)| h);
    }
    rest.split(':').next()
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Takes in the config's names and addresses, for `Provider`'s own methods. Called when a config is read or saved.
pub(crate) fn learn(platforms: &[PlatformConfig]) {
    for p in platforms {
        let Some(id) = PlatformId::new(&p.id) else { continue };
        let chat_url = clean_url(&p.url).ok().map(|u| format!("{u}/chat/completions"));
        let same = |k: &Known| k.name == p.name && k.chat_url == chat_url;
        if id.known().is_some_and(same) {
            continue;
        }
        let tag = p.name.to_uppercase().chars().take(12).collect::<String>().trim_end().to_string();
        let known: &'static Known = Box::leak(Box::new(Known { name: p.name.clone(), tag, chat_url }));
        KNOWN.write().unwrap_or_else(|e| e.into_inner()).insert(id, known);
    }
}

/// The key to send; `None` for a platform on this PC that was given none.
pub(crate) fn key_to_send(provider: Provider, keys_dir: Option<&Path>) -> Result<Option<SecretKey>, String> {
    if let Provider::Added(p) = provider {
        let has_key = key_store::key_status(provider, keys_dir).found;
        if p.is_local() && !has_key {
            return Ok(None);
        }
    }
    key_store::load_provider_key(provider, keys_dir).map(Some)
}

/// Keeps a key the person gave: in the operating system's encrypted store, in place of the one there, or as a file in the
/// keys folder on a system with no such store.
pub fn keep_key(provider: Provider, cfg: &crate::HearthConfig, key: &str) -> Result<(), String> {
    match key_vault::vault() {
        Some(vault) => keep_in(vault, provider, key),
        None => {
            let dir = cfg.keys_dir_to_write().ok_or("there is no folder to keep it in")?;
            save_key(provider, &dir, key).map(drop)
        }
    }
}

fn keep_in(vault: &Vault, provider: Provider, key: &str) -> Result<(), String> {
    vault.save(provider, looks_like_a_key(key)?)
}

/// Takes the key out of the encrypted store. A key file is the person's own and stays. Whether there was one. It can take
/// some seconds while the PC is busy, so never on a window's thread.
pub fn forget_key(provider: Provider) -> Result<bool, String> {
    key_vault::vault().map_or(Ok(false), |v| v.remove(provider))
}

fn looks_like_a_key(key: &str) -> Result<&str, String> {
    let key = key.trim();
    if key.is_empty() || key.contains(|c: char| c.is_whitespace() || c.is_control() || "\"'#".contains(c)) {
        return Err("that does not look like a key".to_string());
    }
    Ok(key)
}

/// Writes a provider's key into its own file. One that is there already is never replaced.
pub fn save_key(provider: Provider, keys_dir: &Path, key: &str) -> Result<PathBuf, String> {
    let (Some(env_file), Some(var)) = (key_store::default_env_filename(provider), key_store::expected_env_vars(provider).first()) else {
        return Err(format!("{} does not use an API key", provider.label()));
    };
    let key = looks_like_a_key(key)?;
    std::fs::create_dir_all(keys_dir).map_err(|e| format!("create {}: {e}", keys_dir.display()))?;
    let path = keys_dir.join(env_file);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} is already there, and was left as it is", path.display()),
        _ => format!("write {}: {e}", path.display()),
    })?;
    writeln!(file, "{var}={key}").map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::HearthPaths;

    fn add(name: &str, url: &str) -> Result<PlatformConfig, String> {
        PlatformConfig::new(name, url, &HearthConfig::default())
    }

    #[test]
    fn an_address_is_tidied_and_a_key_never_goes_out_in_the_open() {
        let url = |u: &str| add("Tidy", u).map(|p| p.url);
        assert_eq!(url(" https://api.nan.builders/v1/ ").unwrap(), "https://api.nan.builders/v1");
        assert_eq!(url("api.nan.builders/v1/chat/completions").unwrap(), "https://api.nan.builders/v1");
        for here in ["http://localhost:11434/v1", "http://127.0.0.1:1234/v1", "http://[::1]:8080/v1"] {
            assert_eq!(url(here).unwrap(), here);
        }
        assert!(url("http://api.example.com/v1").unwrap_err().contains("https"));
        assert!(url("http://localhost.example.com/v1").is_err());
        for bad in ["", "ftp://x/v1", "https://", "https://a b/v1", "https://me:pw@x.com/v1", "https://x.com/v1?key=1"] {
            assert!(url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_name_makes_an_id_that_is_no_other_providers() {
        let made = add("  My  Own (GPU) box ", "https://x.example/v1").unwrap();
        assert_eq!((made.name.as_str(), made.id.as_str()), ("My Own (GPU) box", "my-own-gpu-box"));
        assert_eq!(made.provider().unwrap().db_text(), "api-my-own-gpu-box");
        for taken in ["Groq", "claude", "Vercel", "OpenRouter", "google", "NUL", "com1", "!!", ""] {
            assert!(add(taken, "https://x.example/v1").is_err(), "{taken}");
        }
        let mut cfg = HearthConfig::default();
        cfg.platforms.push(made);
        assert!(PlatformConfig::new("my own gpu box", "https://y.example", &cfg).unwrap_err().contains("already"));
        let long = add(&"ab ".repeat(10), "https://x.example").unwrap();
        assert!(long.provider().is_some(), "{}", long.id);
    }

    #[test]
    fn a_platform_reads_the_same_everywhere_and_outlives_its_removal() {
        let dir = tempfile::tempdir().unwrap();
        let paths = HearthPaths { hearth_state_dir: dir.path().to_path_buf(), ..HearthPaths::discover() };
        let mut cfg = HearthConfig::default();
        cfg.platforms.push(add("Round Trip", "https://rt.example/v1").unwrap());
        cfg.save(&paths).unwrap();
        let cfg = HearthConfig::load_strict(&paths).unwrap();
        let p = *cfg.providers().last().unwrap();
        assert_eq!((p.label(), p.db_text(), p.short_tag()), ("Round Trip", "api-round-trip", "ROUND TRIP"));
        assert!(p.is_api_key() && cfg.provider(p).enabled);
        assert_eq!(serde_json::to_string(&p).unwrap(), "\"api-round-trip\"");
        assert_eq!(serde_json::from_str::<Provider>("\"api-round-trip\"").unwrap(), p);
        for text in ["api-round-trip", "round-trip", "Round Trip"] {
            assert_eq!(Provider::parse_cli(text), Some(p), "{text}");
        }
        let preset = crate::openai_compat::preset_for(p).unwrap();
        assert_eq!((preset.base_url, preset.models_url().as_str()), ("https://rt.example/v1/chat/completions", "https://rt.example/v1/models"));

        // One this config never had: its sessions keep their own name, and nothing can be sent.
        let gone = Provider::from_db_text("api-long-gone").unwrap();
        assert_eq!(gone.label(), "long-gone");
        assert!(!cfg.provider(gone).enabled && crate::openai_compat::preset_for(gone).is_none());
        assert_eq!(Provider::from_db_text("api-No Good"), None);
        assert!(serde_json::from_str::<Provider>("\"nope\"").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_kept_key_can_be_replaced_and_one_that_is_no_key_changes_nothing() {
        let vault = Vault::for_test("keep");
        let read = || vault.get(Provider::Groq).unwrap().map(|k| k.expose().to_string());
        let first = (keep_in(&vault, Provider::Groq, " sk-made-up "), read());
        let bad = (keep_in(&vault, Provider::Groq, "two words"), read());
        let second = (keep_in(&vault, Provider::Groq, "sk-newer"), read());
        vault.clear().unwrap();
        assert_eq!(first, (Ok(()), Some("sk-made-up".to_string())));
        assert!(bad.0.is_err() && bad.1.as_deref() == Some("sk-made-up"));
        assert_eq!(second, (Ok(()), Some("sk-newer".to_string())));
    }

    #[test]
    fn its_key_has_its_own_file_and_a_server_here_needs_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = HearthConfig { keys_dir: Some(dir.path().display().to_string()), ..HearthConfig::default() };
        cfg.platforms.push(add("Key Test Far", "https://far.example/v1").unwrap());
        cfg.platforms.push(add("Key Test Here", "http://localhost:9/v1").unwrap());
        learn(&cfg.platforms);
        let ids: Vec<PlatformId> = cfg.platforms.iter().map(|p| PlatformId::new(&p.id).unwrap()).collect();
        let (far, here) = (ids[0], ids[1]);
        let found = |cfg: &HearthConfig, p| key_store::key_statuses(cfg).into_iter().find(|k| k.provider == Provider::Added(p)).unwrap().found;
        assert!(!found(&cfg, far));
        assert!(key_to_send(Provider::Added(far), Some(dir.path())).is_err());
        assert!(key_to_send(Provider::Added(here), Some(dir.path())).unwrap().is_none());

        assert!(save_key(Provider::Added(far), dir.path(), "two words").is_err());
        let path = save_key(Provider::Added(far), dir.path(), " sk-made-up ").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "KEY_TEST_FAR_API_KEY=sk-made-up\n");
        assert!(save_key(Provider::Added(far), dir.path(), "sk-other").unwrap_err().contains("already there"));
        assert!(found(&cfg, far));
        assert_eq!(key_to_send(Provider::Added(far), Some(dir.path())).unwrap().unwrap().expose(), "sk-made-up");
        save_key(Provider::Added(here), dir.path(), "sk-local").unwrap();
        assert_eq!(key_to_send(Provider::Added(here), Some(dir.path())).unwrap().unwrap().expose(), "sk-local");
    }
}
