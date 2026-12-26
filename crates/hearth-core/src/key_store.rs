//! Zero-secret key store for API-key providers (`OpenCode`, `OpenRouter`, `Mistral`, `Groq`, `GoogleApi`, `Vercel`).
//!
//! Security guarantees:
//! - [`SecretKey`] never derives `Serialize` or `Deserialize`, redacts in `Debug`, and clears/overwrites
//!   its buffer in `Drop`.
//! - [`scan_key_statuses`] checks only filesystem existence (`is_file()`), non-empty env var presence and whether the
//!   encrypted store ([`crate::key_vault`]) has an entry — it NEVER reads file contents.
//! - [`load_provider_key`] reads key files lazily in memory at execution time only, and error messages
//!   never include secret material.

use crate::key_vault::{self, Vault};
use crate::model::Provider;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Providers managed by the zero-secret API key store.
pub const API_KEY_PROVIDERS: &[Provider] = &[
    Provider::OpenCode,
    Provider::OpenRouter,
    Provider::Mistral,
    Provider::Groq,
    Provider::GoogleApi,
    Provider::Vercel,
];

/// An in-memory API key wrapper that redacts debug output, cannot be serialized,
/// and overwrites its buffer on drop.
pub struct SecretKey(String);

impl SecretKey {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// Exposes the underlying secret strictly for outbound request headers or child-process env injection.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([REDACTED])")
    }
}

impl Drop for SecretKey {
    fn drop(&mut self) {
        let len = self.0.len();
        if len > 0 {
            self.0.clear();
            for _ in 0..len {
                self.0.push('\0');
            }
            std::hint::black_box(self.0.as_bytes());
        }
        self.0.clear();
    }
}

/// Non-secret availability status for a provider's API key source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFileStatus {
    pub provider: Provider,
    pub env_file: String,
    pub path: PathBuf,
    pub found: bool,
    pub env_var_hint: String,
    /// It is in the operating system's encrypted store.
    #[serde(default)]
    pub in_vault: bool,
}

impl KeyFileStatus {
    /// Where the key is, in a word or two: the store, its file or its variable. The file to make when there is none.
    pub fn place(&self) -> String {
        if self.in_vault {
            return key_vault::NAME.to_string();
        }
        if self.found && !self.path.is_file() { self.env_var_hint.clone() } else { self.env_file.clone() }
    }
}

/// Resolves the default directory where Hearth looks for `<provider>.env` key files.
pub fn default_keys_dir() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("HEARTH_KEYS_DIR") {
        let trimmed = raw.to_string_lossy();
        let trimmed = trimmed.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home_keys = PathBuf::from(home).join(".hearth").join("keys");
        if home_keys.is_dir() {
            return Some(home_keys);
        }
    }
    None
}

/// Default `.env` filename for an API-key provider inside the keys directory.
pub fn default_env_filename(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::OpenCode => Some("opencode.env"),
        Provider::OpenRouter => Some("openrouter.env"),
        Provider::Mistral => Some("mistral.env"),
        Provider::Groq => Some("groq.env"),
        Provider::GoogleApi => Some("google.env"),
        Provider::Vercel => Some("vercel.env"),
        Provider::Added(p) => Some(p.env_file()),
        Provider::Google | Provider::Anthropic => None,
    }
}

/// Where a provider's key is in `dir`: `<name>.env`, or `<name>.txt` or `<name>.env.txt` as Notepad saves it. The `.env`
/// when none is there. Checks only that a file exists.
fn key_file(dir: &Path, env_file: &str) -> PathBuf {
    let env = dir.join(env_file);
    if env.is_file() {
        return env;
    }
    let as_text = [env.with_extension("txt"), dir.join(format!("{env_file}.txt"))];
    as_text.into_iter().find(|p| p.is_file()).unwrap_or(env)
}

/// Environment variable names recognized for each API-key provider, in priority order.
pub fn expected_env_vars(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::OpenCode => &["OPENCODE_API_KEY", "API_KEY"],
        Provider::OpenRouter => &["OPENROUTER_API_KEY", "API_KEY"],
        Provider::Mistral => &["MISTRAL_API_KEY", "API_KEY"],
        Provider::Groq => &["GROQ_API_KEY", "API_KEY"],
        Provider::Vercel => &["AI_GATEWAY_API_KEY", "API_KEY"],
        Provider::Added(p) => p.env_vars(),
        Provider::GoogleApi => &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GENERATIVE_AI_API_KEY",
            "API_KEY",
        ],
        Provider::Google | Provider::Anthropic => &[],
    }
}

/// Checks ONLY file existence (`is_file()`) and non-empty env var presence. Never reads key files.
pub fn scan_key_statuses(keys_dir: Option<&Path>) -> Vec<KeyFileStatus> {
    API_KEY_PROVIDERS.iter().map(|p| key_status(*p, keys_dir)).collect()
}

/// [`scan_key_statuses`] for every provider `cfg` has, the added platforms too.
pub fn key_statuses(cfg: &crate::HearthConfig) -> Vec<KeyFileStatus> {
    let dir = cfg.effective_keys_dir();
    let added = cfg.platforms.iter().filter_map(|p| p.provider());
    API_KEY_PROVIDERS.iter().copied().chain(added).map(|p| key_status(p, dir.as_deref())).collect()
}

/// Whether `provider`'s key is there. Never reads the file.
pub fn key_status(provider: Provider, keys_dir: Option<&Path>) -> KeyFileStatus {
    key_status_in(provider, keys_dir, key_vault::vault())
}

fn key_status_in(provider: Provider, keys_dir: Option<&Path>, vault: Option<&Vault>) -> KeyFileStatus {
    let expected = default_env_filename(provider).unwrap_or("");
    let path = keys_dir.map_or_else(|| PathBuf::from(expected), |dir| key_file(dir, expected));
    let env_file = path.file_name().map_or_else(|| expected.to_string(), |n| n.to_string_lossy().into_owned());
    let env_vars = expected_env_vars(provider);
    let env_found = env_vars.iter().any(|var| {
        std::env::var(var)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .is_some()
    });
    let file_found = keys_dir.is_some() && path.is_file();
    let env_var_hint = env_vars.first().copied().unwrap_or("").to_string();
    let in_vault = vault.is_some_and(|v| v.has(provider));
    KeyFileStatus {
        provider,
        env_file,
        path,
        found: env_found || file_found || in_vault,
        env_var_hint,
        in_vault,
    }
}

/// Parses an `.env` file body into a [`SecretKey`].
///
/// Supports:
/// - skipping blank lines and `#` comments
/// - optional leading `export ` prefix
/// - `KEY=value` pairs with matching single/double quotes or unquoted inline `#` comments stripped
/// - case-insensitive lookup of `preferred_vars` in priority order
/// - fallback to any `*_API_KEY`, `*_KEY`, or `*_TOKEN` entry
/// - fallback to a single bare non-empty non-comment line without `=`
pub fn parse_env_key(content: &str, preferred_vars: &[&str]) -> Option<SecretKey> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut bare_lines: Vec<String> = Vec::new();

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = strip_export_prefix(trimmed);
        if let Some((raw_key, raw_val)) = body.split_once('=') {
            let key = raw_key.trim();
            if key.is_empty() {
                continue;
            }
            let val = clean_env_value(raw_val);
            if !val.is_empty() {
                pairs.push((key.to_string(), val));
            }
        } else {
            let val = clean_env_value(body);
            if !val.is_empty() {
                bare_lines.push(val);
            }
        }
    }

    for pref in preferred_vars {
        if let Some((_, val)) = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(pref)) {
            return Some(SecretKey::new(val.clone()));
        }
    }

    if let Some((_, val)) = pairs.iter().find(|(k, _)| {
        let upper = k.to_ascii_uppercase();
        upper.ends_with("_API_KEY") || upper.ends_with("_KEY") || upper.ends_with("_TOKEN")
    }) {
        return Some(SecretKey::new(val.clone()));
    }

    if pairs.is_empty() && bare_lines.len() == 1 {
        return Some(SecretKey::new(bare_lines.remove(0)));
    }

    None
}

fn strip_export_prefix(line: &str) -> &str {
    match line.split_at_checked(7) {
        Some((export, rest)) if export.eq_ignore_ascii_case("export ") && !rest.is_empty() => rest.trim_start(),
        _ => line,
    }
}

fn clean_env_value(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let first = s.as_bytes()[0];
    if first == b'"' || first == b'\'' {
        let quote = first as char;
        if let Some(end) = s[1..].find(quote) {
            return s[1..1 + end].trim().to_string();
        }
        return s[1..].trim().to_string();
    }
    // Unquoted value: strip inline `#` comment when preceded by whitespace or at start.
    let mut out = s;
    for (idx, ch) in s.char_indices() {
        if ch == '#' && (idx == 0 || s[..idx].ends_with(|c: char| c.is_whitespace())) {
            out = &s[..idx];
            break;
        }
    }
    out.trim().to_string()
}

/// Loads a provider's API key lazily: checks process environment variables first, then the encrypted store, then
/// reads `<keys_dir>/<env_file>`. Error messages never include secret values.
pub fn load_provider_key(provider: Provider, keys_dir: Option<&Path>) -> Result<SecretKey, String> {
    load_key_in(provider, keys_dir, key_vault::vault())
}

fn load_key_in(provider: Provider, keys_dir: Option<&Path>, vault: Option<&Vault>) -> Result<SecretKey, String> {
    let env_vars = expected_env_vars(provider);
    if env_vars.is_empty() {
        return Err(format!("{} does not use an API key", provider.label()));
    }
    for var in env_vars {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(SecretKey::new(trimmed.to_string()));
            }
        }
    }
    match vault.map(|v| v.get(provider)) {
        Some(Ok(Some(key))) => Ok(key),
        // A store that does not answer is the reason to give, unless the folder has the key.
        Some(Err(why)) => load_key_file(provider, keys_dir).map_err(|_| why),
        _ => load_key_file(provider, keys_dir),
    }
}

/// The key in the keys folder's file, whatever the environment or the store has.
pub fn load_key_file(provider: Provider, keys_dir: Option<&Path>) -> Result<SecretKey, String> {
    let env_vars = expected_env_vars(provider);
    let filename = default_env_filename(provider)
        .ok_or_else(|| format!("{} does not use an API key", provider.label()))?;
    let Some(dir) = keys_dir else {
        return Err(format!(
            "No API key found for {} (add it in Settings, set {}, or put {filename} in a keys folder)",
            provider.label(),
            env_vars[0]
        ));
    };
    let path = key_file(dir, filename);
    if !path.is_file() {
        return Err(format!(
            "API key file missing for {}: expected {} (or set {})",
            provider.label(),
            path.display(),
            env_vars[0]
        ));
    }
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("failed to read key file {}: {e}", path.display()))?;
    // Notepad can put a byte-order mark first, which is no part of the key.
    parse_env_key(content.trim_start_matches('\u{feff}'), env_vars).ok_or_else(|| {
        format!(
            "no usable API key entry found in {} (expected {})",
            path.display(),
            env_vars[0]
        )
    })
}

/// The keys an `opencode` run is given: OpenCode's own, and the one of the provider that `model` ("groq/…") is called at.
/// Whatever it runs can read them, so no other goes along.
pub fn keys_for_opencode(keys_dir: Option<&Path>, model: Option<&str>) -> Vec<(&'static str, SecretKey)> {
    let provider: Option<(Provider, &[&'static str])> = match model.and_then(|m| m.split_once('/')).map(|(p, _)| p) {
        Some("openrouter") => Some((Provider::OpenRouter, &["OPENROUTER_API_KEY"])),
        Some("mistral") => Some((Provider::Mistral, &["MISTRAL_API_KEY"])),
        Some("groq") => Some((Provider::Groq, &["GROQ_API_KEY"])),
        Some("vercel") => Some((Provider::Vercel, &["AI_GATEWAY_API_KEY"])),
        Some("google") => Some((Provider::GoogleApi, &["GEMINI_API_KEY", "GOOGLE_GENERATIVE_AI_API_KEY"])),
        _ => None,
    };
    let own: (Provider, &[&'static str]) = (Provider::OpenCode, &["OPENCODE_API_KEY"]);
    let mut out = Vec::new();
    for (provider, names) in std::iter::once(own).chain(provider) {
        if let Ok(key) = load_provider_key(provider, keys_dir) {
            out.extend(names.iter().map(|n| (*n, SecretKey::new(key.expose().to_string()))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn secret_key_redacts_in_debug() {
        let key = SecretKey::new("sk-test-dummy-123");
        assert_eq!(format!("{key:?}"), "SecretKey([REDACTED])");
        assert_eq!(key.expose(), "sk-test-dummy-123");
    }

    #[test]
    fn opencode_gets_its_own_key_and_the_one_its_model_needs() {
        let tmp = TempDir::new().unwrap();
        for (file, var) in [("groq.env", "GROQ_API_KEY"), ("mistral.env", "MISTRAL_API_KEY"), ("opencode.env", "OPENCODE_API_KEY")] {
            std::fs::write(tmp.path().join(file), format!("{var}=made-up\n")).unwrap();
        }
        // Only the made-up ones: this PC may have keys of its own in its variables.
        let given = |model: Option<&str>| {
            let all = keys_for_opencode(Some(tmp.path()), model);
            all.iter().filter(|(_, k)| k.expose() == "made-up").map(|(n, _)| *n).collect::<Vec<_>>()
        };
        assert_eq!(given(Some("opencode/some-model")), ["OPENCODE_API_KEY"]);
        assert_eq!(given(Some("groq/some-model")), ["OPENCODE_API_KEY", "GROQ_API_KEY"]);
        assert_eq!(given(None), ["OPENCODE_API_KEY"]);
    }

    #[test]
    fn a_line_with_an_accent_is_read_like_any_other() {
        assert!(parse_env_key("clave_\u{f1}=abc\n", &["X"]).is_none());
        assert_eq!(parse_env_key("export X=abc\n", &["X"]).unwrap().expose(), "abc");
    }

    #[test]
    fn parse_env_key_handles_export_quotes_comments_and_priority() {
        let sample = "\
            # comment line\n\
            \n\
            OTHER_SETTING=hello\n\
            export API_KEY='sk-fallback-000'\n\
            OPENROUTER_API_KEY=\"sk-preferred-999\" # inline comment\n\
        ";
        let key = parse_env_key(sample, &["OPENROUTER_API_KEY", "API_KEY"]).expect("key");
        assert_eq!(key.expose(), "sk-preferred-999");

        let unquoted = "GROQ_API_KEY=gsk-dummy-42 # trailing note\n";
        let key2 = parse_env_key(unquoted, &["GROQ_API_KEY"]).expect("groq key");
        assert_eq!(key2.expose(), "gsk-dummy-42");

        let generic = "MY_PROVIDER_TOKEN=tok-dummy-77\n";
        let key3 = parse_env_key(generic, &["MISSING_VAR"]).expect("generic token");
        assert_eq!(key3.expose(), "tok-dummy-77");
    }

    #[test]
    fn parse_env_key_supports_bare_single_line_key() {
        let bare = "# header\nsk-test-dummy-123\n\n";
        let key = parse_env_key(bare, &["MISTRAL_API_KEY"]).expect("bare key");
        assert_eq!(key.expose(), "sk-test-dummy-123");
    }

    #[test]
    fn parse_env_key_rejects_empty_or_multiple_bare_lines() {
        assert!(parse_env_key("# only comments\n   \n", &["API_KEY"]).is_none());
        assert!(parse_env_key("line1\nline2\n", &["API_KEY"]).is_none());
        assert!(parse_env_key("API_KEY=\"\" # empty\n", &["API_KEY"]).is_none());
    }

    #[test]
    fn a_key_saved_as_text_is_found_and_the_env_file_comes_first() {
        let tmp = TempDir::new().unwrap();
        let provider = Provider::Vercel;
        let unset = expected_env_vars(provider).iter().all(|v| std::env::var_os(v).is_none());
        let read = || load_provider_key(provider, Some(tmp.path())).map(|k| k.expose().to_string());
        assert_eq!(key_status(provider, Some(tmp.path())).env_file, "vercel.env", "what to make when there is none");
        for (name, text, key) in [
            ("vercel.env.txt", "AI_GATEWAY_API_KEY=made-up-1\r\n", "made-up-1"),
            ("vercel.txt", "\u{feff}made-up-2", "made-up-2"),
            ("vercel.env", "AI_GATEWAY_API_KEY=made-up-3", "made-up-3"),
        ] {
            fs::write(tmp.path().join(name), text).unwrap();
            assert_eq!(key_status(provider, Some(tmp.path())).env_file, name);
            if unset {
                assert_eq!(read().as_deref(), Ok(key));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_encrypted_store_comes_before_the_folder_and_the_folder_still_works() {
        let tmp = TempDir::new().unwrap();
        let (dir, provider, vault) = (Some(tmp.path()), Provider::Vercel, Vault::for_test("order"));
        let unset = expected_env_vars(provider).iter().all(|v| std::env::var_os(v).is_none());
        let read = || load_key_in(provider, dir, Some(&vault)).map(|k| k.expose().to_string());
        fs::write(tmp.path().join("vercel.txt"), "made-up-file").unwrap();
        let before = (key_status_in(provider, dir, Some(&vault)), read());
        vault.save(provider, "made-up-kept").unwrap();
        let with_both = (key_status_in(provider, dir, Some(&vault)), read());
        let no_folder = key_status_in(provider, None, Some(&vault));
        let file = load_key_file(provider, dir).map(|k| k.expose().to_string());
        vault.clear().unwrap();
        assert!(before.0.found && !before.0.in_vault);
        assert!(with_both.0.in_vault && no_folder.found);
        assert_eq!((before.0.place().as_str(), with_both.0.place().as_str()), ("vercel.txt", "Windows"));
        assert_eq!(file.as_deref(), Ok("made-up-file"));
        if unset {
            assert_eq!((before.1.as_deref(), with_both.1.as_deref()), (Ok("made-up-file"), Ok("made-up-kept")));
        }
    }

    #[test]
    fn scan_key_statuses_checks_existence_only_and_load_reads_lazily() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("mistral.env");
        fs::write(&file, "MISTRAL_API_KEY=sk-test-dummy-123\n").unwrap();

        let statuses = scan_key_statuses(Some(tmp.path()));
        assert_eq!(statuses.len(), API_KEY_PROVIDERS.len());
        let mistral = statuses.iter().find(|s| s.provider == Provider::Mistral).unwrap();
        assert!(mistral.found);
        assert_eq!(mistral.env_file, "mistral.env");
        assert_eq!(mistral.path, file);

        // Only check file load when env var is not set in test environment.
        if std::env::var_os("MISTRAL_API_KEY").is_none() && std::env::var_os("API_KEY").is_none() {
            let loaded = load_provider_key(Provider::Mistral, Some(tmp.path())).expect("load key");
            assert_eq!(loaded.expose(), "sk-test-dummy-123");
        }
    }
}
