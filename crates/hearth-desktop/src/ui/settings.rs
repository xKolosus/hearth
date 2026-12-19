#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn populate_settings_form(&self, ui: &mut Ui, ids: &Ids) {
        let cfg = &self.config;
        ui.set_toggle(ids.set_g_enabled, cfg.google.enabled);
        ui.set_field_text(ids.set_g_binary, &cfg.google.binary_path);
        ui.set_field_text(ids.set_g_model, &cfg.google.default_model);
        let g_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.google.default_effort))
            .unwrap_or(2);
        ui.set_choice_selected(ids.set_g_effort, g_eff);
        ui.set_toggle(ids.set_g_skip_perms, cfg.google.skip_permissions_headless);

        ui.set_toggle(ids.set_a_enabled, cfg.anthropic.enabled);
        ui.set_field_text(ids.set_a_binary, &cfg.anthropic.binary_path);
        ui.set_field_text(ids.set_a_model, &cfg.anthropic.default_model);
        let a_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.anthropic.default_effort))
            .unwrap_or(2);
        ui.set_choice_selected(ids.set_a_effort, a_eff);
        ui.set_toggle(ids.set_a_skip_perms, cfg.anthropic.skip_permissions_headless);

        ui.set_field_text(ids.set_code_roots, &cfg.code_roots.join("; "));
        let poll_idx = POLL_INTERVAL_SECS
            .iter()
            .position(|&s| s == cfg.poll_interval_secs)
            .unwrap_or(1);
        ui.set_choice_selected(ids.set_poll_choice, poll_idx);
        ui.set_choice_selected(ids.set_default_view_choice, cfg.default_view.as_index());
        let max_idx = MAX_SESSIONS_VALS
            .iter()
            .position(|&v| v == cfg.max_sessions_per_provider)
            .unwrap_or(1);
        ui.set_choice_selected(ids.set_max_sessions_choice, max_idx);
        ui.set_toggle(ids.set_auto_quota, cfg.auto_refresh_quota_on_startup);
        ui.set_toggle(ids.set_show_aux_default, cfg.show_aux_pane_by_default);

        ui.set_choice_selected(ids.set_terminal_choice, cfg.terminal.as_index());
        ui.set_field_text(ids.set_wezterm_path, &cfg.wezterm_path);
        ui.set_field_text(
            ids.set_keys_dir,
            cfg.keys_dir.as_deref().unwrap_or(""),
        );
    }

    pub fn read_settings_form(&self, ui: &Ui, ids: &Ids) -> HearthConfig {
        let mut cfg = self.config.clone();
        cfg.google.enabled = ui.toggle_on(ids.set_g_enabled);
        cfg.google.binary_path = ui.field_text(ids.set_g_binary).trim().to_string();
        cfg.google.default_model = ui.field_text(ids.set_g_model).trim().to_string();
        cfg.google.default_effort = EFFORT_LEVELS
            .get(ui.choice_selected(ids.set_g_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        cfg.google.skip_permissions_headless = ui.toggle_on(ids.set_g_skip_perms);

        cfg.anthropic.enabled = ui.toggle_on(ids.set_a_enabled);
        cfg.anthropic.binary_path = ui.field_text(ids.set_a_binary).trim().to_string();
        cfg.anthropic.default_model = ui.field_text(ids.set_a_model).trim().to_string();
        cfg.anthropic.default_effort = EFFORT_LEVELS
            .get(ui.choice_selected(ids.set_a_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        cfg.anthropic.skip_permissions_headless = ui.toggle_on(ids.set_a_skip_perms);

        cfg.code_roots = ui
            .field_text(ids.set_code_roots)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        cfg.poll_interval_secs = POLL_INTERVAL_SECS
            .get(ui.choice_selected(ids.set_poll_choice))
            .copied()
            .unwrap_or(3);
        cfg.default_view = DefaultView::from_index(ui.choice_selected(ids.set_default_view_choice));
        cfg.max_sessions_per_provider = MAX_SESSIONS_VALS
            .get(ui.choice_selected(ids.set_max_sessions_choice))
            .copied()
            .unwrap_or(80);
        cfg.auto_refresh_quota_on_startup = ui.toggle_on(ids.set_auto_quota);
        cfg.show_aux_pane_by_default = ui.toggle_on(ids.set_show_aux_default);

        cfg.terminal = TerminalPreference::from_index(ui.choice_selected(ids.set_terminal_choice));
        cfg.wezterm_path = ui.field_text(ids.set_wezterm_path).trim().to_string();
        let kd = ui.field_text(ids.set_keys_dir).trim().to_string();
        cfg.keys_dir = (!kd.is_empty()).then_some(kd);
        cfg
    }

    pub fn apply_diagnostics(&mut self, ui: &mut Ui, ids: &Ids, diagnostics: SystemDiagnostics) {
        self.diagnostics = diagnostics;
        self.diagnostics_loaded = true;
        self.refresh_settings_diagnostics(ui, ids);
        ui.damage_all();
    }

    pub fn refresh_settings_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let d = &self.diagnostics;

        // Config path subtitle in Settings header
        let cfg_path_str = if d.config_path.as_os_str().is_empty() {
            "~/.hearth/config.json".to_string()
        } else {
            d.config_path.display().to_string()
        };
        let cfg_status = if d.config_exists { "saved" } else { "using defaults" };
        ui.set_text(
            ids.set_config_path_label,
            &format!("Config: {cfg_path_str} ({cfg_status})"),
        );

        // Google diagnostics + pinned aside pip
        if !self.diagnostics_loaded {
            ui.set_fill(ids.aside_agy_pip, Some(p.amber));
            ui.set_text(ids.set_g_status_badge, "PROBING…");
            ui.set_color(ids.set_g_status_badge, p.amber);
            ui.set_fill(ids.set_g_status_badge, Some(p.amber_bg));
        } else if d.google.binary_found {
            ui.set_fill(ids.aside_agy_pip, Some(p.green));
            ui.set_text(ids.set_g_status_badge, "CONNECTED");
            ui.set_color(ids.set_g_status_badge, p.green);
            ui.set_fill(ids.set_g_status_badge, Some(p.green_bg));
        } else {
            ui.set_fill(ids.aside_agy_pip, Some(p.red));
            ui.set_text(ids.set_g_status_badge, "NOT FOUND");
            ui.set_color(ids.set_g_status_badge, p.red);
            ui.set_fill(ids.set_g_status_badge, Some(p.red_bg));
        }

        match d.google.mcp_registered {
            Some(true) => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: LINKED");
                ui.set_color(ids.set_g_mcp_badge, p.green);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.green_bg));
            }
            Some(false) => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: NOT LINKED");
                ui.set_color(ids.set_g_mcp_badge, p.amber);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.amber_bg));
            }
            None => {
                ui.set_text(ids.set_g_mcp_badge, "MCP: --");
                ui.set_color(ids.set_g_mcp_badge, p.muted);
                ui.set_fill(ids.set_g_mcp_badge, Some(p.idle_bg));
            }
        }

        let g_bin_txt = if !self.diagnostics_loaded {
            format!("Binary: probing {}…", self.config.google.binary_path)
        } else if let Some(bin) = &d.google.resolved_binary {
            match &d.google.version_line {
                Some(ver) => format!("Binary: {bin}  ·  {ver}"),
                None => format!("Binary: {bin}"),
            }
        } else {
            format!("Binary: '{}' not found on PATH", self.config.google.binary_path)
        };
        ui.set_text(ids.set_g_bin_info, &g_bin_txt);
        let g_dir_str = if d.google.data_dir.as_os_str().is_empty() {
            "~/.gemini/antigravity/brain".to_string()
        } else {
            d.google.data_dir.display().to_string()
        };
        ui.set_text(
            ids.set_g_dir_info,
            &format!(
                "Brain dir: {g_dir_str} ({})",
                if d.google.data_dir_exists { "found" } else { "missing" }
            ),
        );

        // Anthropic diagnostics + pinned aside pip
        if !self.diagnostics_loaded {
            ui.set_fill(ids.aside_claude_pip, Some(p.amber));
            ui.set_text(ids.set_a_status_badge, "PROBING…");
            ui.set_color(ids.set_a_status_badge, p.amber);
            ui.set_fill(ids.set_a_status_badge, Some(p.amber_bg));
        } else if d.anthropic.binary_found {
            ui.set_fill(ids.aside_claude_pip, Some(p.green));
            ui.set_text(ids.set_a_status_badge, "CONNECTED");
            ui.set_color(ids.set_a_status_badge, p.green);
            ui.set_fill(ids.set_a_status_badge, Some(p.green_bg));
        } else {
            ui.set_fill(ids.aside_claude_pip, Some(p.red));
            ui.set_text(ids.set_a_status_badge, "NOT FOUND");
            ui.set_color(ids.set_a_status_badge, p.red);
            ui.set_fill(ids.set_a_status_badge, Some(p.red_bg));
        }

        let a_bin_txt = if !self.diagnostics_loaded {
            format!("Binary: probing {}…", self.config.anthropic.binary_path)
        } else if let Some(bin) = &d.anthropic.resolved_binary {
            match &d.anthropic.version_line {
                Some(ver) => format!("Binary: {bin}  ·  {ver}"),
                None => format!("Binary: {bin}"),
            }
        } else {
            format!(
                "Binary: '{}' not found on PATH",
                self.config.anthropic.binary_path
            )
        };
        ui.set_text(ids.set_a_bin_info, &a_bin_txt);
        let a_active = self.snapshot.active_count(Provider::Anthropic);
        let a_total = self.snapshot.total_count(Provider::Anthropic);
        let a_dir_str = if d.anthropic.data_dir.as_os_str().is_empty() {
            "~/.claude/projects".to_string()
        } else {
            d.anthropic.data_dir.display().to_string()
        };
        ui.set_text(
            ids.set_a_dir_info,
            &format!(
                "Projects dir: {a_dir_str} ({}) · {a_active} active / {a_total} sessions",
                if d.anthropic.data_dir_exists { "found" } else { "missing" }
            ),
        );

        // Terminal & state dir diagnostics
        if d.wezterm_found {
            ui.set_text(ids.set_wezterm_badge, "FOUND");
            ui.set_color(ids.set_wezterm_badge, p.green);
            ui.set_fill(ids.set_wezterm_badge, Some(p.green_bg));
        } else {
            ui.set_text(ids.set_wezterm_badge, "NOT FOUND");
            ui.set_color(ids.set_wezterm_badge, p.amber);
            ui.set_fill(ids.set_wezterm_badge, Some(p.amber_bg));
        }

        let state_dir_str = d
            .config_path
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/.hearth".to_string());
        let mcp_part = match &d.hearth_mcp_bin {
            Some(b) => format!("hearth-mcp: {}", b.display()),
            None => "hearth-mcp: not on PATH".to_string(),
        };
        ui.set_text(
            ids.set_state_dir_label,
            &format!("State Directory: {state_dir_str}  ·  {mcp_part}"),
        );

        self.refresh_api_and_lore_diagnostics(ui, ids);
    }

    /// Updates the API & OpenCode Providers card and Lore memory badge.
    /// Strictly NEVER reads or displays any secret values from `.env` files!
    pub fn refresh_api_and_lore_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let d = &self.diagnostics;

        let effective_dir = self
            .config
            .effective_keys_dir()
            .map(|pb| pb.display().to_string())
            .unwrap_or_else(|| "not detected".to_string());
        ui.set_text(
            ids.set_keys_dir_info,
            &format!(
                "Resolved keys folder: {effective_dir}  ·  filenames & KEY FOUND / MISSING only"
            ),
        );

        // OpenCode CLI health badge
        if !self.diagnostics_loaded {
            ui.set_text(ids.set_opencode_status_badge, "PROBING…");
            ui.set_color(ids.set_opencode_status_badge, p.amber);
            ui.set_fill(ids.set_opencode_status_badge, Some(p.amber_bg));
        } else if d.opencode.binary_found {
            ui.set_text(ids.set_opencode_status_badge, "FOUND");
            ui.set_color(ids.set_opencode_status_badge, p.green);
            ui.set_fill(ids.set_opencode_status_badge, Some(p.green_bg));
        } else {
            ui.set_text(ids.set_opencode_status_badge, "NOT FOUND");
            ui.set_color(ids.set_opencode_status_badge, p.muted);
            ui.set_fill(ids.set_opencode_status_badge, Some(p.idle_bg));
        }
        let oc_bin_txt = if !self.diagnostics_loaded {
            format!("Binary: probing {}…", self.config.opencode.binary_path)
        } else if let Some(bin) = &d.opencode.resolved_binary {
            match &d.opencode.version_line {
                Some(ver) => format!("Binary: {bin}  ·  {ver}"),
                None => format!("Binary: {bin}"),
            }
        } else {
            format!(
                "Binary: '{}' not found on PATH",
                self.config.opencode.binary_path
            )
        };
        ui.set_text(ids.set_opencode_bin_info, &oc_bin_txt);

        // Lore memory status badge (truthful live reachability + MCP config)
        let lore = &d.lore_status;
        let lore_badge = lore.summary_badge();
        ui.set_text(ids.set_lore_status_badge, &lore_badge);
        let lore_linked = lore.claude_mcp_linked || lore.agy_mcp_linked;
        if lore.server_online && lore_linked {
            ui.set_color(ids.set_lore_status_badge, p.green);
            ui.set_fill(ids.set_lore_status_badge, Some(p.green_bg));
        } else if lore.server_online || lore_linked || lore.binary_path.is_some() {
            ui.set_color(ids.set_lore_status_badge, p.amber);
            ui.set_fill(ids.set_lore_status_badge, Some(p.amber_bg));
        } else {
            ui.set_color(ids.set_lore_status_badge, p.muted);
            ui.set_fill(ids.set_lore_status_badge, Some(p.idle_bg));
        }
        let mut lore_parts: Vec<String> = Vec::new();
        if lore.claude_mcp_linked {
            lore_parts.push("Claude MCP".to_string());
        }
        if lore.agy_mcp_linked {
            lore_parts.push("AGY MCP".to_string());
        }
        if lore.skills_installed > 0 {
            lore_parts.push(format!("{} skill(s)", lore.skills_installed));
        }
        let addr = if lore.server_addr.is_empty() {
            "127.0.0.1:7433"
        } else {
            lore.server_addr.as_str()
        };
        let srv_note = if lore.server_online {
            format!("online ({addr})")
        } else {
            format!("server offline ({addr})")
        };
        let lore_detail = if lore_parts.is_empty() {
            if let Some(bin) = &lore.binary_path {
                format!("CLI: {} · {srv_note}", bin.display())
            } else {
                "Lore CLI & MCP not detected".to_string()
            }
        } else {
            format!("Linked: {} · {srv_note}", lore_parts.join(" · "))
        };
        ui.set_text(ids.set_lore_detail_info, &lore_detail);

        self.refresh_hooks_diagnostics(ui, ids);

        // Compact provider rows: ONLY default model, .env filename, and KEY FOUND / MISSING pill!
        for &(prov, model_id, env_file_id, pill_id) in &ids.set_api_provider_rows {
            let model_str = self.config.provider(prov).default_model.as_str();
            ui.set_text(
                model_id,
                if model_str.is_empty() { "default" } else { model_str },
            );
            if let Some(ks) = d.key_statuses.iter().find(|k| k.provider == prov) {
                ui.set_text(env_file_id, &ks.env_file);
                if ks.found {
                    ui.set_text(pill_id, "KEY FOUND");
                    ui.set_color(pill_id, p.green);
                    ui.set_fill(pill_id, Some(p.green_bg));
                } else {
                    ui.set_text(pill_id, "MISSING");
                    ui.set_color(pill_id, p.muted);
                    ui.set_fill(pill_id, Some(p.idle_bg));
                }
            } else {
                ui.set_text(env_file_id, "—");
                ui.set_text(pill_id, "MISSING");
                ui.set_color(pill_id, p.muted);
                ui.set_fill(pill_id, Some(p.idle_bg));
            }
        }
    }

    /// Updates the Agent Inbox Hooks health card using a fast read-only check of
    /// `~/.gemini/config/hooks.json` and `~/.claude/settings.json` for `"hearth"` entries.
    /// Never panics and never reads any secret keys.
    pub fn refresh_hooks_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let (badge, detail, tone) = detect_agent_hooks();
        ui.set_text(ids.set_hooks_status_badge, badge);
        match tone {
            HookTone::Active => {
                ui.set_color(ids.set_hooks_status_badge, p.green);
                ui.set_fill(ids.set_hooks_status_badge, Some(p.green_bg));
            }
            HookTone::Partial => {
                ui.set_color(ids.set_hooks_status_badge, p.amber);
                ui.set_fill(ids.set_hooks_status_badge, Some(p.amber_bg));
            }
            HookTone::Missing => {
                ui.set_color(ids.set_hooks_status_badge, p.muted);
                ui.set_fill(ids.set_hooks_status_badge, Some(p.idle_bg));
            }
        }
        ui.set_text(ids.set_hooks_detail_info, &detail);
    }
}

enum HookTone {
    Active,
    Partial,
    Missing,
}

fn probe_hook_file(path: &Path) -> (bool, &'static str) {
    const MAX_HOOK_CONFIG_BYTES: u64 = 1_048_576;
    let Ok(meta) = std::fs::metadata(path) else {
        return (false, "not found");
    };
    if !meta.is_file() || meta.len() > MAX_HOOK_CONFIG_BYTES {
        return (false, "not readable");
    }
    let Ok(content) = std::fs::read_to_string(path) else {
        return (false, "not readable");
    };
    if content.to_ascii_lowercase().contains("hearth") {
        (true, "linked")
    } else {
        (false, "no hearth entry")
    }
}

fn detect_agent_hooks() -> (&'static str, String, HookTone) {
    let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    else {
        return (
            "NOT SET",
            "AGY hooks.json: home dir unset · Claude settings.json: home dir unset".to_string(),
            HookTone::Missing,
        );
    };

    let agy_path = home.join(".gemini").join("config").join("hooks.json");
    let claude_path = home.join(".claude").join("settings.json");
    let (agy_linked, agy_label) = probe_hook_file(&agy_path);
    let (claude_linked, claude_label) = probe_hook_file(&claude_path);

    let (badge, tone) = match (agy_linked, claude_linked) {
        (true, true) => ("HOOKS: ACTIVE", HookTone::Active),
        (true, false) => ("AGY ONLY", HookTone::Partial),
        (false, true) => ("CLAUDE ONLY", HookTone::Partial),
        (false, false) => ("NOT SET", HookTone::Missing),
    };
    let detail = format!("AGY hooks.json: {agy_label} · Claude settings.json: {claude_label}");
    (badge, detail, tone)
}
