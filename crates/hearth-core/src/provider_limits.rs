//! What is left at the providers reached with an API key, from what each of them says itself:
//! - OpenRouter: `GET /api/v1/key`, the key's own spending limit and the day's free requests.
//! - OpenCode Go: `GET /inference/go/v1/usage`, the subscription's 5-hour, weekly and monthly share used.
//! - Vercel: `GET /v1/credits`, the credit left and, with a Token Pass, what is left of it.
//! - NaN, once added: `GET /v1/usage`, the credits of the billing period.
//! - Groq and Mistral: the rate limit headers of the last answer. Only daily and longer windows are kept: what was left
//!   of a minute says nothing by the time anyone looks.
//!
//! Google AI Studio says nothing of the kind, so there is no reading for it, and none is made up.
//! `refresh_all` asks these together with the two subscriptions, agy and Claude Code, through their own programs.
//! Readings live in `provider-limits.json`, apart from agy's `quota-cache.json`, which its refresh replaces whole.

use crate::config::HearthConfig;
use crate::key_store::{key_statuses, load_provider_key, SecretKey};
use crate::model::{Provider, QuotaBucket};
use crate::os::{lock_path_for, FileLock};
use crate::paths::HearthPaths;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

const OPENROUTER_KEY_URL: &str = "https://openrouter.ai/api/v1/key";
const OPENROUTER_CREDITS_URL: &str = "https://openrouter.ai/api/v1/credits";
const VERCEL_URL: &str = "https://ai-gateway.vercel.sh/v1/credits";
const NAN_URL: &str = "https://api.nan.builders/v1/usage";
const OPENCODE_GO_URL: &str = "https://opencode.ai/inference/go/v1/usage";
const ASK_CAP: std::time::Duration = std::time::Duration::from_secs(15);
/// A reading older than this is dropped: it no longer says what is left.
const KEPT_HOURS: i64 = 24;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Reading {
    at: DateTime<Utc>,
    #[serde(default)]
    buckets: Vec<QuotaBucket>,
    /// What to say in place of a number.
    #[serde(default)]
    note: Option<String>,
}

type Readings = BTreeMap<String, Reading>;

fn file(paths: &HearthPaths) -> PathBuf {
    paths.hearth_state_dir.join("provider-limits.json")
}

fn load(paths: &HearthPaths) -> Readings {
    std::fs::read_to_string(file(paths)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The readings that still hold: not too old, and no window that has started over since.
pub fn read(paths: &HearthPaths, now: DateTime<Utc>) -> Vec<QuotaBucket> {
    load(paths)
        .into_values()
        .filter(|r| now - r.at < Duration::hours(KEPT_HOURS))
        .flat_map(|r| r.buckets)
        .filter(|b| b.reset_time.is_none_or(|t| t > now))
        .collect()
}

/// The API-key providers in use that have no number, each with why. In use means it has a key, or, for OpenCode, that
/// its program has been used here. Whether a key is there is all it checks of it.
pub fn silent(paths: &HearthPaths, cfg: &HearthConfig, now: DateTime<Utc>) -> Vec<(Provider, String)> {
    let mut saved = load(paths);
    let with_number: Vec<Provider> = read(paths, now).into_iter().map(|b| b.provider).collect();
    key_statuses(cfg)
        .into_iter()
        .filter(|k| cfg.provider(k.provider).enabled && !with_number.contains(&k.provider))
        .filter(|k| k.found || (k.provider == Provider::OpenCode && paths.opencode_db_path().is_file()))
        .map(|k| {
            let note = saved.remove(k.provider.db_text()).filter(|r| now - r.at < Duration::hours(KEPT_HOURS)).and_then(|r| r.note);
            let why = match k.provider {
                _ if !k.found => "Needs an OpenCode Go key".to_string(),
                Provider::GoogleApi => "Google doesn't publish it".to_string(),
                Provider::Added(p) if !is_nan(p) => note.unwrap_or_else(|| "Shown if its answers say".to_string()),
                Provider::Groq | Provider::Mistral => note.unwrap_or_else(|| "Comes with its next answer".to_string()),
                _ => note.unwrap_or_else(|| "Not read yet".to_string()),
            };
            (k.provider, why)
        })
        .collect()
}

/// The files a reading may arrive in, whoever writes it.
pub(crate) fn reading_files(paths: &HearthPaths) -> [PathBuf; 4] {
    let state = &paths.hearth_state_dir;
    [paths.quota_cache_path(), file(paths), state.join(crate::claude::STATUSLINE_READING_FILE), state.join(crate::claude::PLAN_READING_FILE)]
}

/// When `provider` last said what is left.
pub fn read_at(paths: &HearthPaths, provider: Provider, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match provider {
        Provider::Google => std::fs::metadata(paths.quota_cache_path()).and_then(|m| m.modified()).ok().map(DateTime::from),
        Provider::Anthropic => crate::route::live::read_claude(&paths.hearth_state_dir, now).map(|r| r.captured),
        _ => load(paths).get(provider.db_text()).map(|r| r.at),
    }
}

/// Keeps what `provider` last said: its windows, or why there are none.
fn keep(paths: &HearthPaths, provider: Provider, buckets: Vec<QuotaBucket>, note: Option<String>, now: DateTime<Utc>) -> Result<(), String> {
    let path = file(paths);
    let _lock = FileLock::exclusive(&lock_path_for(&path))?;
    let mut all = load(paths);
    all.insert(provider.db_text().to_string(), Reading { at: now, buckets, note });
    crate::ledger::write_json_atomic(&path, &all)
}

/// What each subscription's own program answered; `None` when that provider is turned off.
pub struct Refreshed {
    pub agy: Option<Result<Vec<QuotaBucket>, String>>,
    pub claude: Option<Result<(), String>>,
}

/// Asks every provider in use what is left, all at once, and keeps what they say. Takes up to a quarter of a minute:
/// never on the UI thread.
pub fn refresh_all(paths: &HearthPaths) -> Refreshed {
    let cfg = HearthConfig::load(paths);
    std::thread::scope(|s| {
        let claude = cfg.anthropic.enabled.then(|| {
            s.spawn(|| {
                let bin = crate::model_lists::binary(&cfg.anthropic.binary_path, "claude");
                crate::claude::refresh_claude_quota(&paths.hearth_state_dir, &bin)
            })
        });
        s.spawn(|| refresh_keyed(paths, &cfg));
        let agy = cfg.google.enabled.then(|| {
            crate::agy::fetch_agy_usage().inspect(|buckets| drop(crate::ledger::Ledger::new(paths.clone()).write_cached_quota(buckets)))
        });
        let claude = claude.map(|h| h.join().unwrap_or_else(|_| Err("asking Claude Code failed".to_string())));
        Refreshed { agy: agy.and_then(unless_absent), claude: claude.and_then(unless_absent) }
    })
}

/// An assistant that is not on this PC has no quota to read, which is no trouble to tell anyone about.
fn unless_absent<T>(said: Result<T, String>) -> Option<Result<T, String>> {
    let absent = said.as_ref().is_err_and(|why| why.contains("program not found"));
    (!absent).then_some(said)
}

/// Asks the API-key providers that answer for themselves. One that cannot be reached keeps its last reading.
fn refresh_keyed(paths: &HearthPaths, cfg: &HearthConfig) {
    let keys = cfg.effective_keys_dir();
    if cfg.provider(Provider::OpenRouter).enabled {
        if let Ok(key) = load_provider_key(Provider::OpenRouter, keys.as_deref()) {
            let (buckets, note) = match ask(OPENROUTER_KEY_URL, &key) {
                Ok(Some(v)) => {
                    let credits = ask(OPENROUTER_CREDITS_URL, &key).ok().flatten();
                    (openrouter_with_credits(&v, credits.as_ref()), Some(openrouter_spend_with_credits(&v, credits.as_ref())))
                }
                Ok(None) => (Vec::new(), Some("The key was refused".to_string())),
                Err(_) => (Vec::new(), None),
            };
            if !buckets.is_empty() || note.is_some() {
                let _ = keep(paths, Provider::OpenRouter, buckets, note, Utc::now());
            }
        }
    }
    type Parse = fn(&Value) -> Vec<QuotaBucket>;
    type Say = fn(&Value) -> Option<String>;
    let asked: [(Provider, &str, Parse, Say); 2] = [
        (Provider::OpenCode, OPENCODE_GO_URL, opencode_go, |_| None),
        (Provider::Vercel, VERCEL_URL, vercel, |v| Some(vercel_credit(v))),
    ];
    for (provider, url, parse, say) in asked {
        if !cfg.provider(provider).enabled {
            continue;
        }
        let Ok(key) = load_provider_key(provider, keys.as_deref()) else { continue };
        let (buckets, note) = match ask(url, &key) {
            Ok(Some(v)) => (parse(&v), say(&v)),
            Ok(None) if provider == Provider::OpenCode => (Vec::new(), Some("No OpenCode Go plan on this key".to_string())),
            Ok(None) => (Vec::new(), Some("The key was refused".to_string())),
            Err(_) => continue,
        };
        let _ = keep(paths, provider, buckets, note, Utc::now());
    }
    for provider in cfg.providers() {
        let Provider::Added(id) = provider else { continue };
        if !is_nan(id) || !cfg.provider(provider).enabled {
            continue;
        }
        let Ok(key) = load_provider_key(provider, keys.as_deref()) else { continue };
        let (buckets, note) = match ask(NAN_URL, &key) {
            Ok(Some(v)) => nan_credits(provider, &v),
            Ok(None) => (Vec::new(), Some("The key was refused".to_string())),
            Err(_) => continue,
        };
        let _ = keep(paths, provider, buckets, note, Utc::now());
    }
}

/// Sends `key` once to an address of `provider`'s that needs it, and says what came back in a few words. Uses no tokens.
/// The model lists of OpenRouter and Vercel answer anyone, so those two are asked about the key itself.
pub fn test_key(provider: Provider, key: &SecretKey) -> Result<String, String> {
    type Say = fn(&Value) -> String;
    let (url, say): (String, Say) = match provider {
        Provider::OpenRouter => (OPENROUTER_KEY_URL.to_string(), openrouter_spend),
        Provider::Vercel => (VERCEL_URL.to_string(), vercel_key),
        Provider::Added(p) if is_nan(p) => (NAN_URL.to_string(), |_| "The key works".to_string()),
        // Whether an added platform checks the key for its list is not known.
        Provider::Added(_) => (crate::openai_compat::preset_for(provider).ok_or("It has no address")?.models_url(), |_| "It answers".to_string()),
        _ => (crate::openai_compat::preset_for(provider).ok_or("It takes no key")?.models_url(), |_| "The key works".to_string()),
    };
    let said = key_answer(provider, ask(&url, key)).map(|v| say(&v))?;
    if provider == Provider::OpenCode {
        // Its list refuses a wrong key; the plan is an extra a good key may not have.
        return Ok(opencode_key(&ask(OPENCODE_GO_URL, key)));
    }
    Ok(said)
}

/// Whether this OpenCode key has a Go plan; unknown counts as no.
pub(crate) fn has_go_plan(key: &SecretKey) -> bool {
    matches!(ask(OPENCODE_GO_URL, key), Ok(Some(_)))
}

fn opencode_key(plan: &Result<Option<Value>, Option<u16>>) -> String {
    match plan {
        Ok(Some(_)) => "OpenCode Go plan found",
        Ok(None) => "The key works, with no Go plan",
        Err(_) => "The key works",
    }
    .to_string()
}

fn key_answer(provider: Provider, answer: Result<Option<Value>, Option<u16>>) -> Result<Value, String> {
    match (answer, provider) {
        (Ok(Some(v)), _) => Ok(v),
        // Google calls a wrong key a bad request.
        (Ok(None), _) | (Err(Some(400)), Provider::GoogleApi) => Err("The key was refused".to_string()),
        (Err(Some(status)), _) => Err(format!("It answered with error {status}. Try again later")),
        (Err(None), _) => Err("No answer. Check the connection and try again".to_string()),
    }
}

/// NaN is the one added platform known to say what is left, whatever name it was given.
fn is_nan(p: crate::platforms::PlatformId) -> bool {
    p.chat_url().is_some_and(|u| u.starts_with("https://api.nan.builders/"))
}

/// NaN's credits: the share left of the period's allowance, or, with no plan, the credits of its packs in words.
fn nan_credits(provider: Provider, v: &Value) -> (Vec<QuotaBucket>, Option<String>) {
    let Some(c) = v.get("credits").filter(|c| c.is_object()) else {
        return (Vec::new(), Some("No credits on this account".to_string()));
    };
    let num = |k: &str| c.get(k).and_then(Value::as_f64);
    let packs = num("pack_credits").filter(|n| *n > 0.0);
    match (num("allowance").filter(|a| *a > 0.0), num("remaining")) {
        (Some(allowance), Some(left)) => {
            let mut b = bucket(provider, "credits", "Credits", "month", left / allowance);
            let extra = packs.map_or(String::new(), |n| format!(", {n:.0} more in packs"));
            b.description = Some(format!("{:.0} of {allowance:.0} credits left{extra}", left.max(0.0)));
            let ends = c.get("period_end").and_then(Value::as_str).and_then(|t| DateTime::parse_from_rfc3339(t).ok());
            b.reset_time = ends.map(|t| t.with_timezone(&Utc));
            (vec![b], None)
        }
        _ => (Vec::new(), Some(packs.map_or("No credits left".to_string(), |n| format!("{n:.0} credits left in packs")))),
    }
}

/// The answer; `None` when the provider says this key has nothing to tell (HTTP 401 or 403). The error is its HTTP
/// status, if it answered at all.
fn ask(url: &str, key: &SecretKey) -> Result<Option<Value>, Option<u16>> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(ASK_CAP)).http_status_as_error(false).build().new_agent();
    let mut resp = agent.get(url).header("Authorization", &format!("Bearer {}", key.expose())).call().map_err(|_| None)?;
    match resp.status().as_u16() {
        200..=299 => resp.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).map(Some).ok_or(None),
        401 | 403 => Ok(None),
        status => Err(Some(status)),
    }
}

fn bucket(provider: Provider, id: &str, name: &str, window: &str, left: f64) -> QuotaBucket {
    QuotaBucket {
        provider,
        group: String::new(),
        id: format!("{}-{id}", provider.db_text()),
        name: name.to_string(),
        window: window.to_string(),
        remaining_fraction: left.clamp(0.0, 1.0),
        reset_time: None,
        description: None,
    }
}

const CREDIT_EMPTY_ID: &str = "credit-empty";

fn credit_empty_bucket_id(provider: Provider) -> String {
    format!("{}-{CREDIT_EMPTY_ID}", provider.db_text())
}

/// Records that an API provider refused a request for insufficient credits (e.g. HTTP 402), so the top bar does not
/// keep showing a misleading 100% (such as OpenRouter's free-model daily counter) when paid credit is empty.
pub fn note_credit_exhausted(paths: &HearthPaths, provider: Provider) {
    let path = file(paths);
    let Ok(_lock) = FileLock::exclusive(&lock_path_for(&path)) else { return };
    let mut all = load(paths);
    let key = provider.db_text().to_string();
    let empty_id = credit_empty_bucket_id(provider);
    let mut buckets = all.get(&key).map(|r| r.buckets.clone()).unwrap_or_default();
    buckets.retain(|b| b.id != empty_id);
    let mut empty = bucket(provider, CREDIT_EMPTY_ID, "Account credit", "credit", 0.0);
    empty.description = Some("Credit used up".to_string());
    buckets.insert(0, empty);
    all.insert(key, Reading { at: Utc::now(), buckets, note: Some("Credit used up".to_string()) });
    let _ = crate::ledger::write_json_atomic(&path, &all);
}

/// Clears a synthetic 402 credit-exhausted marker once a request succeeds again (e.g. after topping up).
pub fn clear_credit_exhausted(paths: &HearthPaths, provider: Provider) {
    let path = file(paths);
    let Ok(_lock) = FileLock::exclusive(&lock_path_for(&path)) else { return };
    let mut all = load(paths);
    let key = provider.db_text().to_string();
    let Some(r) = all.get_mut(&key) else { return };
    let empty_id = credit_empty_bucket_id(provider);
    let had = r.buckets.iter().any(|b| b.id == empty_id);
    if !had {
        return;
    }
    r.buckets.retain(|b| b.id != empty_id);
    if r.note.as_deref() == Some("Credit used up") {
        r.note = None;
    }
    let _ = crate::ledger::write_json_atomic(&path, &all);
}

/// The key's spending limit, when it has one, and the free models' requests of the day.
#[cfg(test)]
fn openrouter(v: &Value) -> Vec<QuotaBucket> {
    openrouter_with_credits(v, None)
}

/// Combines OpenRouter's `/api/v1/key` with optional `/api/v1/credits` so accounts without a per-key cap still show
/// their real remaining balance instead of only the free-model daily request counter.
fn openrouter_with_credits(v: &Value, credits: Option<&Value>) -> Vec<QuotaBucket> {
    let mut out = Vec::new();
    let Some(data) = v.get("data") else { return out };
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
    let mut key_left: Option<f64> = None;
    if let (Some(limit), Some(left)) = (num(data, "limit"), num(data, "limit_remaining")) {
        if limit > 0.0 {
            let window = match data.get("limit_reset").and_then(Value::as_str) {
                Some("daily") => "day",
                Some("weekly") => "weekly",
                Some("monthly") => "month",
                _ => "credit",
            };
            let mut b = bucket(Provider::OpenRouter, "key", "Key limit", window, left / limit);
            b.description = Some(format!("${:.2} of ${limit:.2} left", left.max(0.0)));
            out.push(b);
            key_left = Some(left.max(0.0));
        }
    }
    if let Some((total, left)) = openrouter_account_credits(credits) {
        if key_left.is_none_or(|k| left < k) {
            let mut b = bucket(Provider::OpenRouter, "credits", "Account credit", "credit", left / total);
            b.description = Some(format!("${left:.2} of ${total:.2} left"));
            out.push(b);
        }
    }
    if let Some(free) = data.get("free_model_daily_requests") {
        if let (Some(limit), Some(left)) = (num(free, "limit"), num(free, "remaining")) {
            if limit > 0.0 {
                let mut b = bucket(Provider::OpenRouter, "free", "Free models", "free/day", left / limit);
                b.description = Some(format!("{left:.0} of {limit:.0} free requests left today"));
                out.push(b);
            }
        }
    }
    out
}

fn openrouter_account_credits(credits: Option<&Value>) -> Option<(f64, f64)> {
    let data = credits?.get("data")?;
    let total = data.get("total_credits").and_then(Value::as_f64)?;
    let used = data.get("total_usage").and_then(Value::as_f64)?;
    (total > 0.0).then(|| (total, (total - used).max(0.0)))
}

/// What to say of a key without a limit.
fn openrouter_spend(v: &Value) -> String {
    match v.get("data").and_then(|d| d.get("usage_monthly")).and_then(Value::as_f64) {
        Some(spent) => format!("No limit, ${spent:.2} this month"),
        None => "No limit on this key".to_string(),
    }
}

fn openrouter_spend_with_credits(v: &Value, credits: Option<&Value>) -> String {
    if let Some((total, left)) = openrouter_account_credits(credits) {
        return format!("${left:.2} of ${total:.2} credit left");
    }
    openrouter_spend(v)
}

/// A dollar amount, which Vercel writes as text.
fn dollars(v: &Value, key: &str) -> Option<f64> {
    let v = v.get(key)?;
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// The Token Pass's 5-hour window. The month's allowance is not stated, so what is left of it is said in words.
fn vercel(v: &Value) -> Vec<QuotaBucket> {
    let window = v.get("token_pass").and_then(|p| p.get("window"));
    let Some((w, limit, used)) = window.and_then(|w| Some((w, dollars(w, "limit")?, dollars(w, "used")?))) else { return Vec::new() };
    if limit <= 0.0 {
        return Vec::new();
    }
    let mut b = bucket(Provider::Vercel, "pass", "Token Pass", "5h", 1.0 - used / limit);
    let resets = w.get("resets_at").and_then(Value::as_str).and_then(|t| DateTime::parse_from_rfc3339(t).ok());
    b.reset_time = resets.map(|t| t.with_timezone(&Utc));
    b.description = Some(vercel_credit(v));
    vec![b]
}

/// The key works, and whether it can be used: with nothing on it, Vercel answers no question, not even of a free model,
/// until the account has a card.
fn vercel_key(v: &Value) -> String {
    let empty = dollars(v, "balance").is_some_and(|left| left <= 0.0) && v.get("token_pass").is_none_or(Value::is_null);
    if empty { "Key works, but no credit: Vercel wants a card first".to_string() } else { vercel_credit(v) }
}

/// "$12.34 of the pass left, $5.00 credit".
fn vercel_credit(v: &Value) -> String {
    let pass = v.get("token_pass").and_then(|p| dollars(p, "remaining")).map(|left| format!("${left:.2} of the pass left"));
    let credit = dollars(v, "balance").map(|left| match pass {
        Some(_) => format!("${left:.2} credit"),
        None => format!("${left:.2} credit left"),
    });
    let said: Vec<String> = pass.into_iter().chain(credit).collect();
    if said.is_empty() { "No credit stated".to_string() } else { said.join(", ") }
}

/// OpenCode Go's three windows; `percent` is the share used.
fn opencode_go(v: &Value) -> Vec<QuotaBucket> {
    let Some(usage) = v.get("usage") else { return Vec::new() };
    [("rolling", "5h"), ("weekly", "weekly"), ("monthly", "month")]
        .into_iter()
        .filter_map(|(key, window)| {
            let w = usage.get(key)?;
            let used = w.get("percent").and_then(Value::as_f64)?;
            let mut b = bucket(Provider::OpenCode, key, "OpenCode Go", window, 1.0 - used / 100.0);
            let resets = w.get("resetsAt").and_then(Value::as_str).and_then(|t| DateTime::parse_from_rfc3339(t).ok());
            b.reset_time = resets.map(|t| t.with_timezone(&Utc));
            Some(b)
        })
        .collect()
}

/// Keeps what an answer's headers say is left of `model`'s day, week or month.
pub fn note_headers<'a>(paths: &HearthPaths, provider: Provider, model: &str, headers: impl Iterator<Item = (&'a str, &'a str)>) {
    let now = Utc::now();
    let buckets = from_headers(provider, model, headers, now);
    if !buckets.is_empty() {
        let _ = keep(paths, provider, buckets, None, now);
    } else if matches!(provider, Provider::Groq | Provider::Mistral) && read(paths, now).iter().all(|b| b.provider != provider) {
        let _ = keep(paths, provider, buckets, Some("Its answers don't say".to_string()), now);
    }
}

fn from_headers<'a>(
    provider: Provider,
    model: &str,
    headers: impl Iterator<Item = (&'a str, &'a str)>,
    now: DateTime<Utc>,
) -> Vec<QuotaBucket> {
    let all: BTreeMap<String, &str> = headers.map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    let mut out = Vec::new();
    for (name, value) in all.iter().filter(|(k, _)| k.starts_with("x-ratelimit") && k.contains("-remaining-")) {
        let what = name.rsplit("-remaining-").next().unwrap_or_default();
        let window = match what {
            // Groq's requests are the day's; its tokens are the minute's.
            "requests" if provider == Provider::Groq => "day",
            w if w.ends_with("day") => "day",
            w if w.ends_with("week") => "weekly",
            w if w.ends_with("month") => "month",
            _ => continue,
        };
        let limit = all.get(&name.replace("-remaining-", "-limit-")).and_then(|v| v.trim().parse::<f64>().ok());
        let (Some(limit), Ok(left)) = (limit.filter(|l| *l > 0.0), value.trim().parse::<f64>()) else { continue };
        let mut b = bucket(provider, what, model, window, left / limit);
        b.description = Some(format!("{left:.0} of {limit:.0} left for {model}"));
        b.reset_time = all.get(&name.replace("-remaining-", "-reset-")).and_then(|v| span(v)).map(|d| now + d);
        out.push(b);
    }
    out
}

/// A span as Groq writes it: "2m59.56s", "14h12m", "7.66s", "120ms".
fn span(text: &str) -> Option<Duration> {
    let (mut ms, mut number, mut rest) = (0.0f64, String::new(), text.trim());
    if rest.is_empty() {
        return None;
    }
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() || c == '.' {
            number.push(c);
            rest = &rest[1..];
            continue;
        }
        let (unit, len) = match c {
            'm' if rest.starts_with("ms") => (1.0, 2),
            'd' => (86_400_000.0, 1),
            'h' => (3_600_000.0, 1),
            'm' => (60_000.0, 1),
            's' => (1_000.0, 1),
            _ => return None,
        };
        ms += number.parse::<f64>().ok()? * unit;
        number.clear();
        rest = &rest[len..];
    }
    // A number without a unit is seconds, as in `retry-after`.
    if !number.is_empty() {
        ms += number.parse::<f64>().ok()? * 1_000.0;
    }
    // No limit starts again in ten years: with a number like that nothing is known.
    (ms < 3.2e11).then(|| Duration::milliseconds(ms as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_that_is_not_on_this_pc_is_no_trouble() {
        // As Windows really says it.
        let why = std::process::Command::new("hearth-no-such-assistant").spawn().unwrap_err();
        assert_eq!(unless_absent::<()>(Err(format!("failed to run agy usage --json: {why}"))), None);
        assert_eq!(unless_absent::<()>(Err("not signed in".into())), Some(Err("not signed in".into())));
        assert_eq!(unless_absent(Ok(3)), Some(Ok(3)));
    }

    #[test]
    fn an_opencode_key_with_no_plan_is_still_a_good_key() {
        assert_eq!(opencode_key(&Ok(Some(Value::Null))), "OpenCode Go plan found");
        assert_eq!(opencode_key(&Ok(None)), "The key works, with no Go plan");
        assert_eq!(opencode_key(&Err(Some(500))), "The key works");
        assert_eq!(key_answer(Provider::OpenCode, Ok(None)), Err("The key was refused".to_string()));
    }
    use serde_json::json;

    fn paths(root: &std::path::Path) -> HearthPaths {
        HearthPaths {
            agy_brain_dir: root.join("agy"),
            claude_projects_dir: root.join("claude"),
            hearth_state_dir: root.join("hearth"),
            code_roots: Vec::new(),
        }
    }

    fn seen(b: &[QuotaBucket]) -> Vec<(String, i64)> {
        b.iter().map(|b| (b.window.clone(), (b.remaining_fraction * 100.0).round() as i64)).collect()
    }

    #[test]
    fn openrouter_says_the_keys_limit_and_the_free_requests() {
        let free = json!({ "used": 12, "limit": 50, "remaining": 38 });
        let v = json!({ "data": { "limit": 20.0, "limit_remaining": 5.0, "limit_reset": "monthly", "free_model_daily_requests": free } });
        let b = openrouter(&v);
        assert_eq!(seen(&b), [("month".into(), 25), ("free/day".into(), 76)]);
        assert_eq!(b[0].description.as_deref(), Some("$5.00 of $20.00 left"));
        // A key without a limit has no share left to show.
        assert!(openrouter(&json!({ "data": { "limit": null, "limit_remaining": null, "usage": 3.2 } })).is_empty());
        assert_eq!(seen(&openrouter(&json!({ "data": { "limit": 10, "limit_remaining": -2, "limit_reset": null } }))), [("credit".into(), 0)]);
        assert!(openrouter(&json!({ "error": "no" })).is_empty());
        assert_eq!(openrouter_spend(&json!({ "data": { "limit": null, "usage_monthly": 3.2 } })), "No limit, $3.20 this month");

        // Account credits show real remaining balance when the key has no per-key cap.
        let unlimited = json!({ "data": { "limit": null, "limit_remaining": null, "free_model_daily_requests": { "limit": 50, "remaining": 50 } } });
        let credits = json!({ "data": { "total_credits": 5.0, "total_usage": 4.99 } });
        let b = openrouter_with_credits(&unlimited, Some(&credits));
        assert_eq!(seen(&b), [("credit".into(), 0), ("free/day".into(), 100)]);
        assert_eq!(b[0].description.as_deref(), Some("$0.01 of $5.00 left"));
        assert_eq!(openrouter_spend_with_credits(&unlimited, Some(&credits)), "$0.01 of $5.00 credit left");
    }

    #[test]
    fn credit_exhausted_marker_drops_openrouter_bar_to_zero_and_clears_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let free = bucket(Provider::OpenRouter, "free", "Free models", "free/day", 1.0);
        keep(&p, Provider::OpenRouter, vec![free], None, Utc::now()).unwrap();
        note_credit_exhausted(&p, Provider::OpenRouter);
        note_credit_exhausted(&p, Provider::OpenRouter);
        let after = read(&p, Utc::now());
        assert_eq!(seen(&after), [("credit".into(), 0), ("free/day".into(), 100)]);
        clear_credit_exhausted(&p, Provider::OpenRouter);
        let recovered = read(&p, Utc::now());
        assert_eq!(seen(&recovered), [("free/day".into(), 100)]);
    }

    #[test]
    fn opencode_go_reports_used_and_hearth_shows_left() {
        let v = json!({ "usage": {
            "rolling": { "status": "ok", "percent": 30, "resetsAt": "2026-11-21T15:00:00.000Z" },
            "weekly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-11-23T00:00:00.000Z" },
        } });
        let b = opencode_go(&v);
        assert_eq!(seen(&b), [("5h".into(), 70), ("weekly".into(), 0)]);
        assert_eq!(b[0].reset_time.unwrap().to_rfc3339(), "2026-11-21T15:00:00+00:00");
    }

    #[test]
    fn vercel_says_the_credit_and_what_is_left_of_a_pass() {
        let free = json!({ "balance": "4.50", "token_pass": null, "total_used": "0.50" });
        assert!(vercel(&free).is_empty());
        assert_eq!(vercel_credit(&free), "$4.50 credit left");
        let window = json!({ "limit": "4.00", "used": "1.00", "resets_at": "2026-12-01T05:00:00.000Z" });
        let mut v = json!({ "balance": "0", "token_pass": { "remaining": "12.34", "resets_at": "2027-01-01T00:00:00.000Z", "window": window } });
        let b = vercel(&v);
        assert_eq!(seen(&b), [("5h".into(), 75)]);
        assert_eq!(b[0].description.as_deref(), Some("$12.34 of the pass left, $0.00 credit"));
        assert!(b[0].reset_time.is_some());
        // The larger pass has no 5-hour window.
        v["token_pass"]["window"] = Value::Null;
        assert!(vercel(&v).is_empty());
        assert_eq!(vercel_credit(&json!({})), "No credit stated");
        assert_eq!(vercel_key(&free), "$4.50 credit left");
        assert!(vercel_key(&json!({ "balance": "0" })).contains("wants a card"));
    }

    #[test]
    fn nan_says_the_credits_of_the_period() {
        let p = Provider::from_db_text("api-credits-test").unwrap();
        let v = json!({ "credits": { "period_end": "2027-01-10T00:00:00Z", "allowance": 14000, "used": 3500, "remaining": 10500, "pack_credits": 200 } });
        let (b, note) = nan_credits(p, &v);
        assert_eq!((seen(&b), note), (vec![("month".into(), 75)], None));
        assert_eq!(b[0].description.as_deref(), Some("10500 of 14000 credits left, 200 more in packs"));
        assert!(b[0].reset_time.is_some() && b[0].provider == p);
        let only_packs = nan_credits(p, &json!({ "credits": { "allowance": 0, "used": 0, "remaining": 0, "pack_credits": 950 } }));
        assert!(only_packs.0.is_empty());
        assert_eq!(only_packs.1.as_deref(), Some("950 credits left in packs"));
        assert_eq!(nan_credits(p, &json!({ "credits": null })).1.as_deref(), Some("No credits on this account"));
    }

    #[test]
    fn headers_keep_the_day_and_the_month_and_leave_the_minute() {
        let now = Utc::now();
        let groq = [
            ("X-RateLimit-Limit-Requests", "14400"),
            ("x-ratelimit-remaining-requests", "3600"),
            ("x-ratelimit-reset-requests", "2m59.56s"),
            ("x-ratelimit-limit-tokens", "18000"),
            ("x-ratelimit-remaining-tokens", "17997"),
        ];
        let b = from_headers(Provider::Groq, "some-model", groq.into_iter(), now);
        assert_eq!(seen(&b), [("day".into(), 25)]);
        assert_eq!((b[0].reset_time.unwrap() - now).num_seconds(), 179);
        let mistral = [
            ("x-ratelimit-limit-req-minute", "60"),
            ("x-ratelimit-remaining-req-minute", "59"),
            ("x-ratelimit-limit-tokens-month", "1000"),
            ("x-ratelimit-remaining-tokens-month", "400"),
            ("x-ratelimit-remaining-tokens-day", "7"),
        ];
        assert_eq!(seen(&from_headers(Provider::Mistral, "m", mistral.into_iter(), now)), [("month".into(), 40)], "no limit, no share");
        assert!(from_headers(Provider::GoogleApi, "g", [("content-type", "text/event-stream")].into_iter(), now).is_empty());
    }

    #[test]
    fn spans_are_read_as_they_are_written() {
        for (text, ms) in [("2m59.56s", 179_560), ("14h12m", 51_120_000), ("7.66s", 7_660), ("120ms", 120), ("30", 30_000)] {
            assert_eq!(span(text).map(|d| d.num_milliseconds()), Some(ms), "{text}");
        }
        assert!(span("soon").is_none() && span("").is_none() && span("5é").is_none() && span("99999999999d").is_none());
    }

    #[test]
    fn readings_stay_beside_agys_and_go_when_they_no_longer_hold() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        std::fs::create_dir_all(&p.hearth_state_dir).unwrap();
        let ledger = crate::ledger::Ledger::new(p.clone());
        ledger.write_cached_quota(&[bucket(Provider::Google, "g", "Gemini", "5h", 0.5)]).unwrap();
        let now = Utc::now();
        let mut short = bucket(Provider::Groq, "requests", "m", "day", 0.4);
        short.reset_time = Some(now + Duration::hours(1));
        keep(&p, Provider::Groq, vec![short], None, now).unwrap();
        keep(&p, Provider::OpenRouter, vec![bucket(Provider::OpenRouter, "key", "Key limit", "month", 0.2)], None, now).unwrap();

        let with = |b: Vec<QuotaBucket>| b.iter().map(|b| b.provider).collect::<Vec<_>>();
        assert_eq!(with(ledger.read_cached_quota()), [Provider::Google, Provider::Groq, Provider::OpenRouter]);
        // agy's refresh replaces its own file only.
        ledger.write_cached_quota(&[]).unwrap();
        assert_eq!(with(ledger.read_cached_quota()).len(), 2);
        assert_eq!(with(read(&p, now + Duration::hours(2))), [Provider::OpenRouter], "Groq's day has started over");
        assert!(read(&p, now + Duration::hours(25)).is_empty());
        keep(&p, Provider::OpenRouter, Vec::new(), Some("No limit, $3.20 this month".into()), now).unwrap();
        assert_eq!(with(read(&p, now)), [Provider::Groq]);

        // Those without a number say why, but not one that is turned off, or that has a number.
        let keys = dir.path().join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        for name in ["openrouter.env", "groq.env", "google.env", "mistral.env"] {
            std::fs::write(keys.join(name), "").unwrap();
        }
        let mut cfg = HearthConfig { keys_dir: Some(keys.to_string_lossy().into_owned()), ..HearthConfig::default() };
        cfg.mistral.enabled = false;
        cfg.openrouter.enabled = true;
        cfg.google_api.enabled = true;
        let said = silent(&p, &cfg, now);
        assert!(said.contains(&(Provider::OpenRouter, "No limit, $3.20 this month".into())), "{said:?}");
        assert!(said.contains(&(Provider::GoogleApi, "Google doesn't publish it".into())), "{said:?}");
        assert!(said.iter().all(|(p, _)| !matches!(p, Provider::Groq | Provider::Mistral)), "{said:?}");
    }
}
