use hearth_core::config::resolve_binary;
use hearth_core::{key_store, HearthConfig, HearthEngine, KeyFileStatus, Provider};
use serde_json::json;
use std::io::Write;

/// Human-readable mode label for a provider.
fn provider_mode(provider: Provider) -> &'static str {
    match provider {
        Provider::Google | Provider::Anthropic => "Subscription CLI",
        Provider::OpenCode => "CLI + ACP",
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel => {
            "Direct SSE API"
        }
    }
}

/// Computes a secret-free status label plus optional key filename/presence metadata.
/// NEVER reads or prints any file contents or API key values.
fn provider_status(
    provider: Provider,
    engine: &HearthEngine,
    cfg: &HearthConfig,
    key_statuses: &[KeyFileStatus],
) -> (String, Option<String>, Option<bool>) {
    let pcfg = cfg.provider(provider);
    let key_entry = key_statuses.iter().find(|k| k.provider == provider);

    match provider {
        Provider::Google => {
            let found = engine
                .paths
                .agy_bin
                .as_ref()
                .is_some_and(|p| p.is_file())
                || resolve_binary(&pcfg.binary_path).is_some();
            (if found { "READY" } else { "MISSING" }.to_string(), None, None)
        }
        Provider::Anthropic => {
            let found = engine
                .paths
                .claude_bin
                .as_ref()
                .is_some_and(|p| p.is_file())
                || resolve_binary(&pcfg.binary_path).is_some();
            (if found { "READY" } else { "MISSING" }.to_string(), None, None)
        }
        Provider::OpenCode => {
            let bin_found = resolve_binary(&pcfg.binary_path).is_some();
            let (key_file, key_found) = match key_entry {
                Some(ks) => (Some(ks.env_file.clone()), Some(ks.found)),
                None => (None, None),
            };
            let status = match (bin_found, key_entry) {
                (true, Some(ks)) if ks.found => format!("READY (KEY FOUND: {})", ks.env_file),
                (true, _) => "READY".to_string(),
                (false, Some(ks)) if ks.found => format!("KEY FOUND ({})", ks.env_file),
                (false, _) => "MISSING".to_string(),
            };
            (status, key_file, key_found)
        }
        Provider::OpenRouter | Provider::Mistral | Provider::Groq | Provider::GoogleApi | Provider::Vercel => {
            match key_entry {
                Some(ks) if ks.found => (
                    format!("KEY FOUND ({})", ks.env_file),
                    Some(ks.env_file.clone()),
                    Some(true),
                ),
                Some(ks) => (
                    "MISSING".to_string(),
                    Some(ks.env_file.clone()),
                    Some(false),
                ),
                None => ("MISSING".to_string(), None, Some(false)),
            }
        }
    }
}

pub(super) fn cmd_providers(
    engine: &HearthEngine,
    json_mode: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let cfg = HearthConfig::load(&engine.paths.raw);
    let keys_dir = cfg.effective_keys_dir();
    let key_statuses = key_store::scan_key_statuses(keys_dir.as_deref());

    let mut rows = Vec::with_capacity(Provider::ALL.len());
    for &p in Provider::ALL {
        let pcfg = cfg.provider(p);
        let mode = provider_mode(p);
        let (status, key_file, key_found) = provider_status(p, engine, &cfg, &key_statuses);
        rows.push((p, mode, pcfg.default_model.as_str(), pcfg.enabled, status, key_file, key_found));
    }

    if json_mode {
        let entries: Vec<_> = rows
            .iter()
            .map(|(p, mode, model, enabled, status, key_file, key_found)| {
                json!({
                    "provider": p.cli_name(),
                    "name": p.label(),
                    "slug": p.cli_name(),
                    "short_tag": p.short_tag(),
                    "mode": mode,
                    "default_model": model,
                    "enabled": enabled,
                    "is_subscription": p.is_subscription(),
                    "is_api_key": p.is_api_key(),
                    "status": status,
                    "key_file": key_file,
                    "key_found": key_found,
                })
            })
            .collect();
        let payload = json!({
            "keys_dir": keys_dir.as_ref().map(|p| p.display().to_string()),
            "key_files_found": key_statuses.iter().filter(|k| k.found).count(),
            "key_files_total": key_statuses.len(),
            "providers": entries,
        });
        return writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
        )
        .map_err(|e| e.to_string());
    }

    let keys_dir_label = keys_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "none".into());
    writeln!(
        out,
        "HEARTH PROVIDERS ({}) · keys dir: {keys_dir_label}",
        Provider::ALL.len()
    )
    .map_err(|e| e.to_string())?;
    writeln!(
        out,
        "{:<25} {:<12} {:<18} {:<26} {}",
        "PROVIDER", "SLUG", "MODE", "DEFAULT MODEL", "STATUS"
    )
    .map_err(|e| e.to_string())?;
    writeln!(out, "{}", "-".repeat(104)).map_err(|e| e.to_string())?;
    for (p, mode, model, _enabled, status, _key_file, _key_found) in &rows {
        let model_cut: String = model.chars().take(25).collect();
        writeln!(
            out,
            "{:<25} {:<12} {:<18} {:<26} {}",
            p.label(),
            p.cli_name(),
            mode,
            model_cut,
            status
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
