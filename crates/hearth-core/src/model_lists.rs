//! Each provider's models as the provider itself lists them, so no model name is typed in the code and a new release
//! shows without an update: Claude Code's list comes with its `initialize` answer (no prompt, no quota), agy and
//! OpenCode have a `models` command, and the API providers a `/models` address. The last answer is kept in
//! `~/.hearth/models.json`, for the pickers before a new one comes and for picking a role's model.

use crate::config::HearthConfig;
use crate::model::{hide_console_window, normalize_model_name, truncate_clean, Provider};
use crate::model_catalog::{parse_agy_models, parse_opencode_models, Effort, ModelOption};
use crate::os::{wait_capped, JobMeter, Waited};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

const FILE: &str = "models.json";
/// How long a list counts as new.
pub const MODELS_FRESH_HOURS: i64 = 24;
/// How long a provider gets to answer. A second or less as a rule, but `agy models` took 11 s on a PC busy building.
const ASK_CAP: Duration = Duration::from_secs(45);
/// The reasoning tier meant when a role names none: what Settings starts with too.
const USUAL_TIER: &str = "high";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedList {
    fetched_at: DateTime<Utc>,
    models: Vec<ModelOption>,
}

type Saved = BTreeMap<String, SavedList>;

fn read(state_dir: &Path) -> Saved {
    std::fs::read_to_string(state_dir.join(FILE)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// The models `provider` last listed; empty when it was never asked.
pub fn saved_models(state_dir: &Path, provider: Provider) -> Vec<ModelOption> {
    read(state_dir).remove(provider.cli_name()).map(|l| l.models).unwrap_or_default()
}

/// Whether `provider`'s list is missing or more than a day old.
pub fn models_are_old(state_dir: &Path, provider: Provider, now: DateTime<Utc>) -> bool {
    read(state_dir)
        .get(provider.cli_name())
        .is_none_or(|l| now - l.fetched_at > chrono::Duration::hours(MODELS_FRESH_HOURS) || l.models.is_empty())
}

pub fn save_models(state_dir: &Path, provider: Provider, models: &[ModelOption], now: DateTime<Utc>) -> Result<(), String> {
    // Several providers may answer at once, each on its own thread.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read(state_dir);
    all.insert(provider.cli_name().to_string(), SavedList { fetched_at: now, models: models.to_vec() });
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    let tmp = state_dir.join(format!("{FILE}.{}.tmp", std::process::id()));
    std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, state_dir.join(FILE)).map_err(|e| format!("rename {}: {e}", tmp.display()))
}

/// Asks `provider` for its models. Takes a second or more: never on the UI thread.
pub fn fetch_models(provider: Provider, config: &HearthConfig) -> Result<Vec<ModelOption>, String> {
    let models = match provider {
        Provider::Anthropic => ask_claude(&binary(&config.anthropic.binary_path, "claude"))?,
        Provider::Google => parse_agy_models(&ask_cli(&binary(&config.google.binary_path, "agy"))?),
        Provider::OpenCode => {
            match crate::opencode::resolve_opencode_binary() {
                Some(bin) => parse_opencode_models(&output_of(crate::opencode::command_for_script_or_bin(&bin), "models")?),
                None => ask_opencode(config)?,
            }
        }
        api => ask_api(api, config)?,
    };
    if models.is_empty() {
        return Err(format!("{} listed no models", provider.label()));
    }
    Ok(models)
}

pub(crate) fn binary(set: &str, name: &str) -> String {
    crate::config::resolve_binary(set).or_else(|| crate::config::resolve_binary(name)).unwrap_or_else(|| name.to_string())
}

fn ask_cli(bin: &str) -> Result<String, String> {
    output_of(Command::new(bin), "models")
}

/// Whether agy lists any model: signed out, it lists none.
pub(crate) fn agy_lists_models(bin: &str) -> Result<bool, String> {
    ask_cli(bin).map(|text| !parse_agy_models(&text).is_empty())
}

/// Whether agy is signed in, as it says itself; `None` from a version that cannot say.
pub(crate) fn agy_signed_in(bin: &str) -> Option<bool> {
    let mut cmd = Command::new(bin);
    cmd.args(["login", "--status"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let meter = JobMeter::new().ok().filter(|m| m.assign(&child).is_ok());
    let Waited::Exited(status) = wait_capped(&mut child, meter.as_ref(), Some(ASK_CAP)).ok()? else { return None };
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// What `<cmd> <what>` prints, in the time a CLI gets to answer.
pub(crate) fn output_of(mut cmd: Command, what: &str) -> Result<String, String> {
    cmd.arg(what).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("could not start the CLI: {e}"))?;
    let meter = JobMeter::new().ok().filter(|m| m.assign(&child).is_ok());
    let out = child.stdout.take().ok_or("no output")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(std::io::read_to_string(out).unwrap_or_default());
    });
    // Ends it, with whatever it started, when it takes too long.
    wait_capped(&mut child, meter.as_ref(), Some(ASK_CAP)).map_err(|e| e.to_string())?;
    drop(meter);
    rx.recv_timeout(Duration::from_secs(2)).map_err(|_| "the CLI did not answer in time".to_string())
}

/// Claude Code sends its model list with the answer to `initialize`, before any prompt.
fn ask_claude(bin: &str) -> Result<Vec<ModelOption>, String> {
    let hello = json!({ "subtype": "initialize" });
    ask_claude_program(bin, &[("hearth-models", hello)], claude_models_in)?.ok_or_else(|| "Claude Code did not list its models".to_string())
}

/// Sends Claude Code control requests, each with its id, and returns what `pick` finds in a line of its output;
/// `None` when it found nothing in time. No prompt is sent, so no tokens are used; hooks are off and nothing is saved:
/// these are questions to the program, not a session.
pub(crate) fn ask_claude_program<T: Send + 'static>(
    bin: &str,
    requests: &[(&str, Value)],
    pick: impl Fn(&str) -> Option<T> + Send + 'static,
) -> Result<Option<T>, String> {
    let mut cmd = Command::new(bin);
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .args(["--no-session-persistence", "--strict-mcp-config", "--setting-sources", "user"])
        .args(["--settings", r#"{"disableAllHooks":true}"#])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hide_console_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("could not start Claude Code: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no input")?;
    let asked = requests
        .iter()
        .try_for_each(|(id, request)| writeln!(stdin, "{}", json!({ "type": "control_request", "request_id": id, "request": request })))
        .and_then(|()| stdin.flush());
    let out = child.stdout.take().ok_or("no output")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let answer = BufReader::new(out).lines().map_while(Result::ok).find_map(|l| pick(&l));
        let _ = tx.send(answer);
    });
    let answer = rx.recv_timeout(ASK_CAP);
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    asked.map_err(|e| format!("could not ask Claude Code: {e}"))?;
    Ok(answer.ok().flatten())
}

/// The models in one line of Claude Code's output, if it is the answer to `initialize`.
fn claude_models_in(line: &str) -> Option<Vec<ModelOption>> {
    let v: Value = serde_json::from_str(line).ok()?;
    let list = v.get("response")?.get("response")?.get("models")?.as_array()?;
    let text = |m: &Value, k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
    Some(
        list.iter()
            .filter_map(|m| {
                let id = text(m, "value")?;
                let mut o = ModelOption::new(&id, &text(m, "displayName").unwrap_or_else(|| id.clone()));
                o.resolved = text(m, "resolvedModel");
                o.efforts = Some(match m.get("supportedEffortLevels").and_then(Value::as_array) {
                    Some(levels) => levels.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                    None => Vec::new(),
                });
                o.older = m.get("overflow").and_then(Value::as_bool).unwrap_or(false);
                Some(o)
            })
            .collect(),
    )
}

fn ask_api(provider: Provider, config: &HearthConfig) -> Result<Vec<ModelOption>, String> {
    let preset = crate::openai_compat::preset_for(provider).ok_or("no API")?;
    let key = crate::platforms::key_to_send(provider, config.effective_keys_dir().as_deref())?;
    ask_address(provider, &preset.models_url(), key.as_ref()).map(|v| api_models(&v))
}

/// OpenCode without its program: what the key alone can use, named as the program names it. The Go plan comes first.
fn ask_opencode(config: &HearthConfig) -> Result<Vec<ModelOption>, String> {
    use crate::openai_compat::{OPENCODE_GO, OPENCODE_ZEN};
    let key = crate::platforms::key_to_send(Provider::OpenCode, config.effective_keys_dir().as_deref())?.ok_or("OpenCode needs a key")?;
    let ask = |(before, base): (&str, &str)| {
        let list = ask_address(Provider::OpenCode, &format!("{base}/models"), Some(&key))?;
        Ok::<_, String>(opencode_models(&list, before))
    };
    let mut models = if crate::provider_limits::has_go_plan(&key) { ask(OPENCODE_GO)? } else { Vec::new() };
    match ask(OPENCODE_ZEN) {
        Ok(more) => models.extend(more),
        Err(e) if models.is_empty() => return Err(e),
        Err(_) => {}
    }
    Ok(models)
}

/// One of OpenCode's lists. The Go plan answers for every model in the one way Hearth asks; of the others only those
/// that list it do.
fn opencode_models(list: &Value, before: &str) -> Vec<ModelOption> {
    let go = before == crate::openai_compat::OPENCODE_GO.0;
    let answers = |m: &&Value| m.get("type").is_none_or(|t| t == "chat") && (go || m.pointer("/api/chat-completions").is_some());
    let kept: Vec<Value> = list.get("data").and_then(Value::as_array).into_iter().flatten().filter(answers).cloned().collect();
    let mut models = api_models(&json!({ "data": kept }));
    for m in &mut models {
        m.id = format!("{before}{}", m.id);
        if go {
            m.label.push_str(" (Go)");
        }
    }
    models
}

fn ask_address(provider: Provider, url: &str, key: Option<&crate::key_store::SecretKey>) -> Result<Value, String> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(ASK_CAP)).http_status_as_error(false).build().new_agent();
    let mut ask = agent.get(url);
    if let Some(key) = key {
        ask = ask.header("Authorization", &format!("Bearer {}", key.expose()));
    }
    let mut resp = ask
        .call()
        .map_err(|e| format!("{} did not list its models: {e}", provider.label()))?;
    let status = resp.status();
    let body = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("{} did not list its models: HTTP {} {}", provider.label(), status.as_u16(), truncate_clean(&body, 120)));
    }
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

/// Whether the list prices both what is sent and what is answered at nothing.
fn costs_nothing(m: &Value) -> bool {
    let price = |keys: [&str; 2]| {
        let p = keys.iter().find_map(|k| m.get("pricing")?.get(k))?;
        p.as_f64().or_else(|| p.as_str()?.trim().parse().ok())
    };
    // OpenCode's own way of writing it.
    let cost = |what: &str| m.pointer(&format!("/cost/text/{what}/price")).and_then(Value::as_f64);
    let nothing = |a: Option<f64>, b: Option<f64>| a == Some(0.0) && b == Some(0.0);
    nothing(price(["input", "prompt"]), price(["output", "completion"])) || nothing(cost("input"), cost("output"))
}

/// The models in an OpenAI-style `/models` answer, without the ones the provider says cannot chat.
fn api_models(v: &Value) -> Vec<ModelOption> {
    let yes = |v: Option<&Value>| v.and_then(Value::as_bool);
    let writes_text = |m: &Value| {
        let outputs = m.pointer("/architecture/output_modalities").or_else(|| m.pointer("/modalities/output"));
        outputs.and_then(Value::as_array).is_none_or(|o| o.iter().any(|x| x == "text"))
    };
    let mut out: Vec<ModelOption> = Vec::new();
    for m in v.get("data").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = m.get("id").and_then(Value::as_str) else { continue };
        // Google's ids come as "models/<id>".
        let id = id.strip_prefix("models/").unwrap_or(id);
        // What Vercel calls the models that cannot hold a conversation; no other provider's list has these types.
        let other_kind = ["image", "video", "speech", "transcription", "realtime", "embedding", "reranking", "extraction", "evaluation"];
        let chats = yes(m.pointer("/capabilities/completion_chat")) != Some(false)
            && yes(m.get("active")) != Some(false)
            && !m.get("type").and_then(Value::as_str).is_some_and(|t| other_kind.contains(&t));
        if !chats || !writes_text(m) || out.iter().any(|o| o.id == id) {
            continue;
        }
        let name = ["display_name", "name"].iter().find_map(|k| m.get(*k)?.as_str()).filter(|n| !n.trim().is_empty());
        let mut name = name.map_or_else(|| normalize_model_name(id), str::to_string);
        if costs_nothing(m) && !name.to_ascii_lowercase().contains("free") {
            name.push_str(" (free)");
        }
        out.push(ModelOption::new(id, &name));
    }
    out
}

/// The id on `models` that `name` stands for: a listed id or display name as it is, else the newest model whose id has
/// every word of `name` ("Claude Opus" is `claude-opus-5-5-high`). What else the id says may only be its maker, a
/// version or a reasoning tier, so "Gemini Pro" is not some other model that has "pro" in its name.
pub fn newest_model(models: &[ModelOption], name: &str, effort: Option<&str>) -> Option<String> {
    if let Some(m) = models.iter().find(|m| m.id == name || m.label == name) {
        return Some(m.id.clone());
    }
    let words = words_of(name);
    if words.is_empty() {
        return None;
    }
    let tier = effort.unwrap_or(USUAL_TIER);
    let is_number = |w: &str| w.chars().all(|c| c.is_ascii_digit());
    let mut best: Option<((Vec<u32>, bool), &ModelOption)> = None;
    for m in models {
        let id = words_of(&m.id);
        let fits = words.iter().all(|w| id.contains(w))
            && id.iter().enumerate().all(|(i, w)| i == 0 || words.contains(w) || is_number(w) || Effort::is_level(w));
        if !fits {
            continue;
        }
        let version = id.iter().filter_map(|w| w.parse().ok()).collect();
        let rank = (version, id.iter().any(|w| w == tier));
        // The first listed wins a tie.
        if best.as_ref().is_none_or(|(b, _)| rank > *b) {
            best = Some((rank, m));
        }
    }
    best.map(|(_, m)| m.id.clone())
}

/// What to write down for the listed model `id` so that a newer version takes its place by itself: its family and tier
/// ("Claude Opus (High)"). The id as it is when it is not the newest, or [`newest_model`] would read it as another.
pub fn name_to_follow(models: &[ModelOption], id: &str) -> String {
    let title = |w: &String| w[..1].to_ascii_uppercase() + &w[1..];
    let (tier, family): (Vec<String>, Vec<String>) =
        words_of(id).into_iter().filter(|w| !w.chars().all(|c| c.is_ascii_digit())).partition(|w| Effort::is_level(w));
    let mut name = family.iter().map(title).collect::<Vec<_>>().join(" ");
    if let Some(tier) = tier.first() {
        name += &format!(" ({})", title(tier));
    }
    if newest_model(models, &name, None).as_deref() == Some(id) { name } else { id.to_string() }
}

fn words_of(s: &str) -> Vec<String> {
    s.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_of_a_family_is_written_down_by_name_and_an_older_one_by_id() {
        let models = agy();
        for (id, name) in [
            ("claude-opus-5-6-high", "Claude Opus (High)"),
            ("claude-opus-5-6-low", "Claude Opus (Low)"),
            ("claude-opus-5-5-high", "claude-opus-5-5-high"),
            ("gemini-helium-xhigh", "Gemini Helium (Xhigh)"),
            ("gemini-pro-orchestrator", "Gemini Pro Orchestrator"),
        ] {
            assert_eq!(name_to_follow(&models, id), name);
        }
        for m in &models {
            assert_eq!(newest_model(&models, &name_to_follow(&models, &m.id), None).as_ref(), Some(&m.id), "it stands for the same model today");
        }
        assert_eq!(name_to_follow(&[], "g-9"), "g-9");
    }

    fn agy() -> Vec<ModelOption> {
        ["gemini-4-neon-high", "gemini-4-neon-low", "gemini-helium-high", "gemini-helium-xhigh", "gemini-pro-orchestrator",
         "claude-opus-5-5-low", "claude-opus-5-5-high", "claude-opus-5-6-low", "claude-opus-5-6-high", "claude-sonnet-5-5-medium"]
            .iter()
            .map(|id| ModelOption::new(id, id))
            .collect()
    }

    #[test]
    fn a_name_means_the_newest_model_that_has_all_its_words() {
        let newest = |name: &str, effort| newest_model(&agy(), name, effort);
        assert_eq!(newest("Claude Opus", None).as_deref(), Some("claude-opus-5-6-high"));
        assert_eq!(newest("opus", Some("low")).as_deref(), Some("claude-opus-5-6-low"));
        assert_eq!(newest("Claude Opus (Low)", None).as_deref(), Some("claude-opus-5-6-low"), "as agy writes it, less the version");
        assert_eq!(newest("Helium", None).as_deref(), Some("gemini-helium-high"));
        assert_eq!(newest("Claude Sonnet", None).as_deref(), Some("claude-sonnet-5-5-medium"), "the only tier it has");
        assert_eq!(newest("claude-opus-5-5-high", None).as_deref(), Some("claude-opus-5-5-high"), "an exact id stays");
        for unknown in ["Gemini Pro", "Claude Haiku", "", "claude-opus-4-1-high"] {
            assert_eq!(newest(unknown, None), None, "{unknown}");
        }
    }

    #[test]
    fn claude_codes_answer_is_read_with_its_levels_and_older_models() {
        assert!(claude_models_in(r#"{"type":"system","subtype":"init"}"#).is_none());
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"hearth-models","response":{"models":[
            {"value":"default","resolvedModel":"claude-opus-9-1","displayName":"Default (recommended)","supportedEffortLevels":["low","max"]},
            {"value":"opus","resolvedModel":"claude-opus-9-1","displayName":"Opus 9.1","supportedEffortLevels":["low","max"]},
            {"value":"claude-haiku-8","displayName":"Haiku 8","overflow":true}]}}}"#.replace('\n', "");
        let models = claude_models_in(&line).expect("models");
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["default", "opus", "claude-haiku-8"]);
        assert_eq!(models[1].resolved.as_deref(), Some("claude-opus-9-1"));
        assert_eq!(models[1].efforts.as_deref(), Some(&["low".to_string(), "max".to_string()][..]));
        assert!(models[2].older && models[2].efforts.as_deref() == Some(&[]), "no effort levels: none offered");
    }

    #[test]
    fn an_api_list_leaves_out_what_cannot_chat() {
        let v = json!({ "data": [
            { "id": "models/gemini-9-flash" },
            { "id": "a/b", "name": "Maker: B", "architecture": { "output_modalities": ["text"] } },
            { "id": "a/picture", "architecture": { "output_modalities": ["image"] } },
            { "id": "embed", "capabilities": { "completion_chat": false } },
            { "id": "gone", "active": false },
            { "id": "a/b" },
            { "object": "no id" },
        ]});
        let ids: Vec<(String, String)> = api_models(&v).into_iter().map(|m| (m.id, m.label)).collect();
        assert_eq!(ids, [("gemini-9-flash".to_string(), "Gemini 9 Flash".to_string()), ("a/b".into(), "Maker: B".into())]);
        assert!(api_models(&json!({ "error": "no" })).is_empty());

        // Vercel's: only its language models, and the free ones say so once.
        let nothing = json!({ "input": "0", "output": "0" });
        let vercel = json!({ "data": [
            { "id": "maker/chat", "name": "Chat 9", "type": "language", "pricing": { "input": "0.0000006", "output": "0.000003" } },
            { "id": "maker/open", "name": "Open 2", "type": "language", "pricing": nothing },
            { "id": "maker/lite-free", "name": "Lite Free", "type": "language", "pricing": nothing },
            { "id": "maker/ears", "name": "Ears", "type": "transcription", "modalities": { "output": ["text"] }, "pricing": nothing },
            { "id": "maker/film", "name": "Film", "type": "video" },
        ] });
        let names: Vec<String> = api_models(&vercel).into_iter().map(|m| m.label).collect();
        assert_eq!(names, ["Chat 9", "Open 2 (free)", "Lite Free"]);
    }

    #[test]
    fn an_opencode_model_goes_to_its_own_address_under_its_own_name() {
        use crate::openai_compat::{preset_for, route};
        let oc = preset_for(Provider::OpenCode).unwrap();
        assert_eq!(route(&oc, "opencode-go/kimi-k3"), ("https://opencode.ai/inference/go/v1/chat/completions".to_string(), "kimi-k3"));
        assert_eq!(route(&oc, "opencode/big-pickle"), ("https://opencode.ai/zen/v1/chat/completions".to_string(), "big-pickle"));
        let router = preset_for(Provider::OpenRouter).unwrap();
        assert_eq!(route(&router, "opencode/x"), (router.base_url.to_string(), "opencode/x"), "only OpenCode's own names are cut");
    }

    #[test]
    fn opencodes_lists_need_no_program() {
        let model = |id: &str, name: &str, api: &str, kind: &str, price: f64| {
            json!({ "id": id, "name": name, "type": kind, "api": { api: {} },
                "cost": { "text": { "input": { "price": price }, "output": { "price": price } } } })
        };
        let list = json!({ "data": [
            model("big-pickle", "Big Pickle", "chat-completions", "chat", 0.0),
            model("flash", "Flash 2", "chat-completions", "chat", 0.1),
            model("other-way", "Other Way", "messages", "chat", 1.0),
            model("words-to-numbers", "Embed", "embeddings", "embedding", 0.1),
        ] });
        let said = |before| opencode_models(&list, before).into_iter().map(|m| (m.id, m.label)).collect::<Vec<_>>();
        let want = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(said("opencode/"), want(&[("opencode/big-pickle", "Big Pickle (free)"), ("opencode/flash", "Flash 2")]));
        assert_eq!(said("opencode-go/")[1..], want(&[("opencode-go/flash", "Flash 2 (Go)"), ("opencode-go/other-way", "Other Way (Go)")]));
    }

    #[test]
    fn a_list_is_kept_for_a_day_beside_the_other_providers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (dir, now) = (tmp.path(), Utc::now());
        assert!(models_are_old(dir, Provider::Google, now), "never asked");
        save_models(dir, Provider::Google, &agy(), now).unwrap();
        save_models(dir, Provider::Anthropic, &[ModelOption::new("opus", "Opus 9")], now).unwrap();
        assert_eq!(saved_models(dir, Provider::Google), agy());
        assert_eq!(saved_models(dir, Provider::Anthropic).len(), 1);
        assert!(saved_models(dir, Provider::Groq).is_empty());
        assert!(!models_are_old(dir, Provider::Google, now + chrono::Duration::hours(23)));
        assert!(models_are_old(dir, Provider::Google, now + chrono::Duration::hours(25)));
        std::fs::write(dir.join(FILE), "{ broken").unwrap();
        assert!(saved_models(dir, Provider::Google).is_empty(), "a broken file is asked again, not an error");
    }
}
