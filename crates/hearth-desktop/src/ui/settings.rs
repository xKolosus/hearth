#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn populate_settings_form(&mut self, ui: &mut Ui, ids: &Ids) {
        let cfg = &self.config;
        ui.set_toggle(ids.set_g_enabled, cfg.google.enabled);
        ui.set_field_text(ids.set_g_binary, &cfg.google.binary_path);
        ui.set_field_text(ids.set_g_model, &cfg.google.default_model);
        let g_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.google.default_effort))
            .unwrap_or(2);
        self.pickers.set_selected(ui, ids.set_g_effort, g_eff);
        ui.set_toggle(ids.set_g_skip_perms, cfg.google.skip_permissions_headless);

        ui.set_toggle(ids.set_a_enabled, cfg.anthropic.enabled);
        ui.set_field_text(ids.set_a_binary, &cfg.anthropic.binary_path);
        ui.set_field_text(ids.set_a_model, &cfg.anthropic.default_model);
        let a_eff = EFFORT_LEVELS
            .iter()
            .position(|e| e.eq_ignore_ascii_case(&cfg.anthropic.default_effort))
            .unwrap_or(2);
        self.pickers.set_selected(ui, ids.set_a_effort, a_eff);
        ui.set_toggle(ids.set_a_skip_perms, cfg.anthropic.skip_permissions_headless);

        ui.set_field_text(ids.set_code_roots, &cfg.code_roots.join("; "));
        let poll_idx = POLL_INTERVAL_SECS
            .iter()
            .position(|&s| s == cfg.poll_interval_secs)
            .unwrap_or(1);
        self.pickers.set_selected(ui, ids.set_poll_choice, poll_idx);
        self.pickers.set_selected(ui, ids.set_default_view_choice, cfg.default_view.as_index());
        self.pickers.set_selected(ui, ids.set_ui_zoom, crate::theme::zoom_index(cfg.ui_zoom));
        ui.set_toggle(ids.set_auto_quota, cfg.auto_refresh_quota_on_startup);
        ui.set_toggle(ids.set_check_websites, cfg.check_websites);
        ui.set_toggle(ids.set_show_aux_default, cfg.show_aux_pane_by_default);

        self.pickers.set_selected(ui, ids.set_terminal_choice, cfg.terminal.as_index());
        ui.set_field_text(ids.set_wezterm_path, &cfg.wezterm_path);
        ui.set_field_text(
            ids.set_keys_dir,
            cfg.keys_dir.as_deref().unwrap_or(""),
        );
    }

    pub fn set_config_parse_error(&mut self, ui: &mut Ui, ids: &Ids, err: Option<String>) {
        self.config_parse_error = err;
        ui.set_visible(ids.set_config_error_banner, self.config_parse_error.is_some());
        if let Some(msg) = &self.config_parse_error {
            ui.set_text(
                ids.set_config_error_text,
                &format!("Config parse error — saving disabled until fixed: {msg}"),
            );
        } else {
            ui.set_text(ids.set_config_error_text, "");
        }
        ui.damage_all();
    }

    pub fn apply_settings_form_to(&self, ui: &Ui, ids: &Ids, target: &mut HearthConfig) {
        target.google.enabled = ui.toggle_on(ids.set_g_enabled);
        target.google.binary_path = ui.field_text(ids.set_g_binary).trim().to_string();
        target.google.default_model = ui.field_text(ids.set_g_model).trim().to_string();
        target.google.default_effort = EFFORT_LEVELS
            .get(self.pickers.selected(ids.set_g_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        target.google.skip_permissions_headless = ui.toggle_on(ids.set_g_skip_perms);

        target.anthropic.enabled = ui.toggle_on(ids.set_a_enabled);
        target.anthropic.binary_path = ui.field_text(ids.set_a_binary).trim().to_string();
        target.anthropic.default_model = ui.field_text(ids.set_a_model).trim().to_string();
        target.anthropic.default_effort = EFFORT_LEVELS
            .get(self.pickers.selected(ids.set_a_effort))
            .copied()
            .unwrap_or("high")
            .to_string();
        target.anthropic.skip_permissions_headless = ui.toggle_on(ids.set_a_skip_perms);

        target.code_roots = ui
            .field_text(ids.set_code_roots)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        target.poll_interval_secs = POLL_INTERVAL_SECS
            .get(self.pickers.selected(ids.set_poll_choice))
            .copied()
            .unwrap_or(3);
        target.default_view = DefaultView::from_index(self.pickers.selected(ids.set_default_view_choice));
        target.ui_zoom = crate::theme::ZOOM_LEVELS
            .get(self.pickers.selected(ids.set_ui_zoom))
            .copied()
            .unwrap_or(1.0);
        target.auto_refresh_quota_on_startup = ui.toggle_on(ids.set_auto_quota);
        target.check_websites = ui.toggle_on(ids.set_check_websites);
        target.show_aux_pane_by_default = ui.toggle_on(ids.set_show_aux_default);

        target.terminal = TerminalPreference::from_index(self.pickers.selected(ids.set_terminal_choice));
        target.wezterm_path = ui.field_text(ids.set_wezterm_path).trim().to_string();
        let kd = ui.field_text(ids.set_keys_dir).trim().to_string();
        target.keys_dir = (!kd.is_empty()).then_some(kd);
    }

    pub fn read_settings_form(&self, ui: &Ui, ids: &Ids) -> HearthConfig {
        let mut cfg = self.config.clone();
        self.apply_settings_form_to(ui, ids, &mut cfg);
        cfg
    }

    pub fn apply_diagnostics(&mut self, ui: &mut Ui, ids: &Ids, diagnostics: SystemDiagnostics) {
        // Said once per check, in the bottom bar too, so it is seen before a send fails.
        if let Some(problem) = diagnostics.anthropic.login.as_ref().and_then(|l| l.problem(chrono::Utc::now())) {
            self.toast = Some(format!("Claude Code: {problem}. Settings \u{2192} Claude \u{2192} Sign In."));
            self.refresh_banner(ui, ids);
        }
        self.diagnostics = diagnostics;
        self.diagnostics_loaded = true;
        self.refresh_settings_diagnostics(ui, ids);
        ui.damage_all();
    }

    pub fn toggle_settings_details(&mut self, ui: &mut Ui, ids: &Ids) {
        self.settings_details = !self.settings_details;
        for id in &ids.set_details {
            ui.set_visible(*id, self.settings_details);
        }
        ui.set_text(ids.btn_set_details, if self.settings_details { "Hide details" } else { "Show details" });
        self.refresh_settings_diagnostics(ui, ids);
        ui.damage_all();
    }

    /// One line on an assistant's program: whether it is here and signed in. With details, which file and version too.
    fn program_line(&self, set: &str, found: Option<&str>, version: Option<&str>, login: &str) -> String {
        if !self.diagnostics_loaded {
            return "Checking\u{2026}".into();
        }
        let Some(file) = found else {
            return if self.settings_details { format!("Not installed: there is no '{set}' on this PC") } else { "Not installed on this PC".into() };
        };
        let parts = if self.settings_details { [file, version.unwrap_or_default(), login] } else { ["", "", if login.is_empty() { "Installed" } else { login }] };
        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  \u{b7}  ")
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
            set_pill(ui, ids.set_g_status_badge, Tone::Amber, "Checking…", p);
        } else if d.google.login.as_ref().is_some_and(|l| !l.signed_in) {
            ui.set_fill(ids.aside_agy_pip, Some(p.red));
            set_pill(ui, ids.set_g_status_badge, Tone::Red, "Signed out", p);
        } else if d.google.binary_found {
            ui.set_fill(ids.aside_agy_pip, Some(p.green));
            set_pill(ui, ids.set_g_status_badge, Tone::Green, "Connected", p);
        } else {
            ui.set_fill(ids.aside_agy_pip, Some(p.red));
            set_pill(ui, ids.set_g_status_badge, Tone::Red, "Not found", p);
        }

        match d.google.mcp_registered {
            Some(true) => {
                set_pill(ui, ids.set_g_mcp_badge, Tone::Green, "MCP linked", p);
            }
            Some(false) => {
                set_pill(ui, ids.set_g_mcp_badge, Tone::Amber, "MCP not linked", p);
            }
            None => {
                set_pill(ui, ids.set_g_mcp_badge, Tone::Idle, "MCP unknown", p);
            }
        }

        let g_bin_txt = self.program_line(&self.config.google.binary_path, d.google.resolved_binary.as_deref(), d.google.version_line.as_deref(), signed_out(&d.google));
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
            set_pill(ui, ids.set_a_status_badge, Tone::Amber, "Checking…", p);
        } else if let Some(problem) = d.anthropic.login.as_ref().and_then(|l| l.problem(chrono::Utc::now())) {
            // The CLI is there but cannot work for long, or at all: Sign In fixes it.
            let ended = !problem.starts_with("sign-in ends");
            ui.set_fill(ids.aside_claude_pip, Some(if ended { p.red } else { p.amber }));
            set_pill(ui, ids.set_a_status_badge, if ended { Tone::Red } else { Tone::Amber }, if ended { "Signed out" } else { "Sign-in ending" }, p);
        } else if d.anthropic.binary_found {
            ui.set_fill(ids.aside_claude_pip, Some(p.green));
            set_pill(ui, ids.set_a_status_badge, Tone::Green, "Connected", p);
        } else {
            ui.set_fill(ids.aside_claude_pip, Some(p.red));
            set_pill(ui, ids.set_a_status_badge, Tone::Red, "Not found", p);
        }

        let login = match &d.anthropic.login {
            Some(l) if !l.signed_in => signed_out(&d.anthropic).to_string(),
            Some(hearth_core::CliLogin { expires: Some(at), .. }) => format!("Signed in until {}", at.with_timezone(&chrono::Local).format("%-d %b")),
            _ => String::new(),
        };
        let a_bin_txt = self.program_line(&self.config.anthropic.binary_path, d.anthropic.resolved_binary.as_deref(), d.anthropic.version_line.as_deref(), &login);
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
            set_pill(ui, ids.set_wezterm_badge, Tone::Green, "Found", p);
        } else {
            set_pill(ui, ids.set_wezterm_badge, Tone::Idle, "Not found", p);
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
            .unwrap_or_else(|| "none".to_string());
        // Keys are never shown, only where each one is.
        let info = match hearth_core::key_vault::vault() {
            Some(_) => format!("Keys you add here are encrypted by {}. Key files are read from: {effective_dir}", hearth_core::key_vault::NAME),
            None => format!("Key files are read from: {effective_dir}"),
        };
        ui.set_text(ids.set_keys_dir_info, &info);

        // OpenCode CLI health badge
        if !self.diagnostics_loaded {
            set_pill(ui, ids.set_opencode_status_badge, Tone::Amber, "Checking…", p);
        } else if d.opencode.binary_found {
            set_pill(ui, ids.set_opencode_status_badge, Tone::Green, "Found", p);
        } else {
            set_pill(ui, ids.set_opencode_status_badge, Tone::Idle, "Not found", p);
        }
        let mut oc_bin_txt = self.program_line(&self.config.opencode.binary_path, d.opencode.resolved_binary.as_deref(), d.opencode.version_line.as_deref(), "");
        if self.diagnostics_loaded && d.opencode.resolved_binary.is_none() {
            oc_bin_txt.push_str(". With a key its models still chat");
        }
        ui.set_text(ids.set_opencode_bin_info, &oc_bin_txt);

        // Lore memory status badge (truthful live reachability + MCP config)
        let lore = &d.lore_status;
        let lore_badge = sentence_case(&lore.summary_badge());
        let lore_linked = lore.claude_mcp_linked || lore.agy_mcp_linked;
        let lore_tone = match (lore.is_connected(), lore_linked) {
            (true, true) => Tone::Green,
            (false, false) if lore.binary_path.is_none() => Tone::Idle,
            _ => Tone::Amber,
        };
        set_pill(ui, ids.set_lore_status_badge, lore_tone, &lore_badge, p);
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
        let mut lore_detail = match (lore_parts.is_empty(), &lore.binary_path) {
            (false, _) => format!("Linked: {}", lore_parts.join(" · ")),
            (true, Some(bin)) => format!("CLI: {}", bin.display()),
            (true, None) => "Lore CLI & MCP not detected".to_string(),
        };
        // A stdio-only Lore has no server to report; a configured one that is down is worth saying.
        match (lore.server_online, lore.server_url_configured) {
            (true, _) => lore_detail.push_str(&format!(" · server online ({})", lore.server_addr)),
            (false, true) => lore_detail.push_str(&format!(" · server offline ({})", lore.server_addr)),
            (false, false) => {}
        }
        ui.set_text(ids.set_lore_detail_info, &lore_detail);

        self.refresh_hooks_diagnostics(ui, ids);

        // Compact provider rows: ONLY default model, where the key is, and a Key found pill or "Add key"!
        for &(prov, model_id, env_file_id, pill_id) in &ids.set_api_provider_rows {
            let model_str = self.config.provider(prov).default_model.as_str();
            ui.set_text(
                model_id,
                if model_str.is_empty() { "chosen per session" } else { model_str },
            );
            let found = d.key_statuses.iter().find(|k| k.provider == prov && k.found);
            ui.set_text(env_file_id, &found.map_or("—".to_string(), |k| k.place().to_string()));
            let (tone, said) = if found.is_some() { (Tone::Green, "Key found") } else { (Tone::Idle, "Missing") };
            set_pill(ui, pill_id, tone, said, p);
            // With no key, the button says it.
            ui.set_visible(pill_id, found.is_some());
            if let Some((add, _)) = ids.set_key_buttons.iter().find(|(_, of)| *of == prov) {
                ui.set_text(*add, if found.is_some() { "Change" } else { "Add key" });
                ui.set_name(*add, &format!("{} key for {}", if found.is_some() { "Change the" } else { "Add a" }, prov.label()));
            }
        }
    }

    /// Updates the Agent Inbox Hooks health card using a fast read-only check of
    /// `~/.gemini/config/hooks.json` and `~/.claude/settings.json` for `"hearth"` entries.
    /// Never panics and never reads any secret keys.
    pub fn refresh_hooks_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let (badge, detail, tone) = detect_agent_hooks();
        let tone = match tone {
            HookTone::Active => Tone::Green,
            HookTone::Partial => Tone::Amber,
            HookTone::Missing => Tone::Idle,
        };
        set_pill(ui, ids.set_hooks_status_badge, tone, badge, p);
        ui.set_text(ids.set_hooks_detail_info, &detail);
    }
}

enum HookTone {
    Active,
    Partial,
    Missing,
}

/// What a card says of an assistant that is known to be signed out.
fn signed_out(health: &hearth_core::config::ProviderHealth) -> &'static str {
    match &health.login {
        Some(l) if !l.signed_in => "Not signed in: use Sign in",
        _ => "",
    }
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
            "Not set",
            "AGY hooks.json: home dir unset · Claude settings.json: home dir unset".to_string(),
            HookTone::Missing,
        );
    };

    let agy_path = home.join(".gemini").join("config").join("hooks.json");
    let claude_path = home.join(".claude").join("settings.json");
    let (agy_linked, agy_label) = probe_hook_file(&agy_path);
    let (claude_linked, claude_label) = probe_hook_file(&claude_path);

    let (badge, tone) = match (agy_linked, claude_linked) {
        (true, true) => ("Hooks active", HookTone::Active),
        (true, false) => ("Only agy", HookTone::Partial),
        (false, true) => ("Only Claude", HookTone::Partial),
        (false, false) => ("Not set", HookTone::Missing),
    };
    let detail = format!("AGY hooks.json: {agy_label} · Claude settings.json: {claude_label}");
    (badge, detail, tone)
}

/// "LORE: ONLINE (UNLINKED)" → "Lore online (unlinked)": pills are sentence case (see docs/design-system.md).
fn sentence_case(s: &str) -> String {
    let lower = s.replace(": ", " ").to_lowercase();
    let mut c = lower.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
