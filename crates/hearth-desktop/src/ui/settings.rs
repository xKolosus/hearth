//! Settings on screen: the values in their controls, which section or search results are shown, and how the assistants,
//! keys and tools are doing.

use super::build_settings::{CellIds, RESET, RESET_SURE};
use super::settings_table::{read, usual, Key, Page, Part, Val};
#[allow(unused_imports)]
use super::*;
use hearth_core::config::ProviderHealth;

/// What a section's line on the left says.
#[derive(Clone, Copy, PartialEq)]
pub enum PageMark {
    None,
    Well,
    Look,
}

impl RelayUiState {
    /// Puts the config's values into every control.
    pub fn populate_settings_form(&mut self, ui: &mut Ui, ids: &Ids) {
        for opt in &ids.set.opts {
            self.show_setting(ui, ids, opt.key);
        }
    }

    /// What `key` is set to, wherever that is kept.
    pub fn setting(&self, key: Key) -> Val {
        match key {
            Key::StartUp => Val::On(self.settings.starts_up),
            Key::ShortFirst => Val::On(self.settings.short_first),
            _ => read(key, &self.config),
        }
    }

    /// Puts one setting's value into its control, and the arrow beside it if it is not the usual one.
    pub fn show_setting(&mut self, ui: &mut Ui, ids: &Ids, key: Key) {
        let val = self.setting(key);
        let opt = ids.set.opt(key);
        let mut changed = val != usual(key);
        match (&val, opt.sides) {
            (Val::On(on), _) => {
                ui.set_toggle(opt.control, *on);
                // Turning it over again is as quick.
                changed = false;
            }
            (Val::Pick(i), Some(sides)) => {
                let p = &self.palette;
                for (n, side) in sides.into_iter().enumerate() {
                    ui.set_fill(side, (n == *i).then_some(p.surface_hover));
                    ui.set_color(side, if n == *i { p.ink } else { p.muted });
                }
                changed = false;
            }
            (Val::Pick(i), None) => self.pickers.set_selected(ui, opt.control, *i),
            (Val::Text(_), _) if matches!(key, Key::Of(_, Part::Model)) => {
                if let Key::Of(provider, _) = key {
                    self.show_model_choices(ui, ids, provider);
                }
            }
            (Val::Text(text), _) => ui.set_field_text(opt.control, text),
        }
        if key == Key::EnterSends {
            self.say_how_to_send(ui, ids);
        }
        ui.set_visible(opt.back, changed);
    }

    /// The hint in an empty message field.
    fn say_how_to_send(&self, ui: &mut Ui, ids: &Ids) {
        let by = if self.config.ctrl_enter_sends { "Ctrl+Enter" } else { "Enter" };
        for (field, what) in [(ids.composer, "Message this session"), (ids.chat.field, "Write a message")] {
            if let Kind::Field(f) = &mut ui.nodes[field].kind {
                f.placeholder = Some(hyperpane::text::shape(f.font, f.size, &format!("{what}\u{2026} ({by} to send)")));
            }
            ui.mark_dirty(field);
        }
    }

    /// What the control of `key` holds now.
    pub fn setting_in_control(&self, ui: &Ui, ids: &Ids, key: Key) -> Val {
        let control = ids.set.opt(key).control;
        match (read(key, &self.config), key) {
            (Val::On(_), _) => Val::On(ui.toggle_on(control)),
            (Val::Pick(i), _) => Val::Pick(if self.pickers.is_trigger(control) { self.pickers.selected(control) } else { i }),
            (Val::Text(now), Key::Of(provider, Part::Model)) => {
                let chosen = self.settings.models.get(&provider).and_then(|m| m.value_at(self.pickers.selected(control)));
                Val::Text(chosen.map_or(now, |v| v.clone().unwrap_or_default()))
            }
            (Val::Text(_), _) => Val::Text(ui.field_text(control).to_string()),
        }
    }

    fn show_model_choices(&mut self, ui: &mut Ui, ids: &Ids, provider: Provider) {
        let now = self.config.provider(provider).default_model.clone();
        let current = Some(now.trim()).filter(|m| !m.is_empty());
        if let Some(menu) = self.settings.models.get(&provider) {
            if let Some(i) = (0..).map_while(|i| menu.value_at(i)).position(|v| v.as_deref() == current) {
                return self.pickers.set_selected(ui, ids.set.opt(Key::Of(provider, Part::Model)).control, i);
            }
        }
        self.offer_models(ui, ids, provider, &[]);
    }

    /// The models `provider` lists now.
    pub fn offer_models(&mut self, ui: &mut Ui, ids: &Ids, provider: Provider, listed: &[hearth_core::ModelOption]) {
        let now = self.config.provider(provider).default_model.trim();
        let menu = crate::run_menus::model_menu(provider, listed, Some(now).filter(|m| !m.is_empty()), None);
        if self.settings.models.get(&provider) != Some(&menu) {
            self.pickers.set_items(ui, ids.set.opt(Key::Of(provider, Part::Model)).control, menu.pick_items(), menu.selected());
            self.settings.models.insert(provider, menu);
        }
    }

    pub fn set_config_parse_error(&mut self, ui: &mut Ui, ids: &Ids, err: Option<String>) {
        self.config_parse_error = err;
        ui.set_visible(ids.set.error_banner, self.config_parse_error.is_some());
        let said = self.config_parse_error.as_ref().map(|msg| format!("Nothing is saved until this is put right in the settings file: {msg}"));
        ui.set_text(ids.set.error_text, &said.unwrap_or_default());
        ui.damage_all();
    }

    /// Opens a section, as a click on its line does: the search is over.
    pub fn open_settings_page(&mut self, ui: &mut Ui, ids: &Ids, page: Page) {
        self.settings.page = page;
        self.settings.query.clear();
        ui.set_field_text(ids.set.search, "");
        self.sync_settings_page(ui, ids);
        set_list_scroll(ui, ids.set.list, 0.0);
    }

    pub fn search_settings(&mut self, ui: &mut Ui, ids: &Ids) {
        self.settings.query = ui.field_text(ids.set.search).trim().to_lowercase();
        self.sync_settings_page(ui, ids);
        set_list_scroll(ui, ids.set.list, 0.0);
    }

    pub fn fold_assistant(&mut self, ui: &mut Ui, ids: &Ids, provider: Provider) {
        match self.settings.open.iter().position(|p| *p == provider) {
            Some(i) => drop(self.settings.open.remove(i)),
            None => self.settings.open.push(provider),
        }
        self.sync_settings_page(ui, ids);
    }

    /// Shows the open section, or every row the search finds, whichever section it is in.
    pub fn sync_settings_page(&self, ui: &mut Ui, ids: &Ids) {
        let (set, p, now) = (&ids.set, &self.palette, &self.settings);
        let asked: Vec<&str> = now.query.split_whitespace().collect();
        let searching = !asked.is_empty();
        let found = |cell: &CellIds| asked.iter().all(|word| cell.words.contains(word));
        for a in &set.assistants {
            a.open.set(searching || now.open.contains(&a.provider));
            ui.mark_dirty(a.chevron);
        }
        let mut any = false;
        for page in &set.pages {
            let mut in_page = false;
            for (group, (column, title)) in set.groups.iter().enumerate() {
                let cells = || set.cells.iter().filter(|c| c.group == group && c.page == page.page);
                if cells().next().is_none() {
                    continue;
                }
                // An assistant's name stays above what is found on its card.
                let any_found = cells().any(found);
                let folds = cells().any(|c| c.fold.is_some());
                let mut first = true;
                for cell in cells() {
                    let shown = match (searching, cell.fold) {
                        _ if cell.cell == set.update_row && now.update.is_none() => false,
                        (true, None) if folds => any_found,
                        (true, _) => found(cell),
                        (false, Some(of)) => now.open.contains(&of),
                        (false, None) => true,
                    };
                    ui.set_visible(cell.cell, shown);
                    ui.set_visible(cell.line, shown && !first);
                    first &= !shown;
                }
                ui.set_visible(*column, !first);
                if let Some(title) = title {
                    ui.set_visible(*title, !first);
                }
                in_page |= !first;
            }
            let open = page.page == now.page && !searching;
            ui.set_visible(page.column, open || (searching && in_page));
            ui.set_visible(page.subtitle, !searching);
            ui.set_fill(page.nav, open.then_some(p.surface_alt));
            ui.set_color(page.nav_label, if open { p.ink } else { p.body });
            any |= in_page;
        }
        ui.set_visible(set.nothing, searching && !any);
        ui.set_text(set.nothing, &format!("Nothing here is called \u{201c}{}\u{201d}. Try another word.", now.query));
        ui.damage_all();
    }

    pub fn mark_settings_page(&self, ui: &mut Ui, ids: &Ids, page: Page, mark: PageMark) {
        if let Some(of) = ids.set.pages.iter().find(|p| p.page == page) {
            ui.set_visible(of.dot, mark != PageMark::None);
            ui.set_fill(of.dot, Some(if mark == PageMark::Well { self.palette.green } else { self.palette.amber }));
        }
    }

    /// Tells under About of the newer Hearth that is out, or no longer.
    pub fn show_update(&mut self, ui: &mut Ui, ids: &Ids, update: Option<hearth_core::updates::Version>) {
        if self.settings.update == update {
            return;
        }
        self.settings.update = update;
        if let Some(version) = update {
            let version = hearth_core::updates::version_text(version);
            ui.set_text(ids.set.update_words, &format!("Hearth {version}. This one is {}.", env!("CARGO_PKG_VERSION")));
        }
        self.sync_settings_page(ui, ids);
    }

    /// "Reset Every Setting" asks once more before it does.
    pub fn ask_reset(&mut self, ui: &mut Ui, ids: &Ids, sure: bool) {
        self.settings.reset_asked = sure;
        ui.set_text(ids.set.reset, if sure { RESET_SURE } else { RESET });
        ui.set_color(ids.set.reset, if sure { self.palette.red } else { self.palette.ink });
    }

    pub fn apply_diagnostics(&mut self, ui: &mut Ui, ids: &Ids, diagnostics: SystemDiagnostics) {
        // Said once per check, in the bottom bar too, so it is seen before a send fails.
        if let Some(problem) = diagnostics.anthropic.login.as_ref().and_then(|l| l.problem(chrono::Utc::now())) {
            self.toast = Some(format!("Claude Code: {problem}. Settings \u{2192} Assistants \u{2192} Sign In."));
            self.refresh_banner(ui, ids);
        }
        self.diagnostics = diagnostics;
        self.diagnostics_loaded = true;
        self.refresh_settings_diagnostics(ui, ids);
        ui.damage_all();
    }

    fn health(&self, provider: Provider) -> &ProviderHealth {
        match provider {
            Provider::Google => &self.diagnostics.google,
            Provider::OpenCode => &self.diagnostics.opencode,
            _ => &self.diagnostics.anthropic,
        }
    }

    /// How an assistant is doing: its pill, a few words, and the button that puts it right if one does.
    fn standing(&self, provider: Provider) -> (Tone, &'static str, String, Option<&'static str>) {
        if !self.diagnostics_loaded {
            return (Tone::Amber, "Checking\u{2026}", "Looking for it on this PC".into(), None);
        }
        let health = self.health(provider);
        if !health.binary_found {
            let on_with_key = if provider == Provider::OpenCode { ". With a key its models still chat" } else { "" };
            // One assistant is enough: another that is not here is a choice, not a fault.
            let has_another = [Provider::Anthropic, Provider::Google, Provider::OpenCode]
                .into_iter()
                .any(|other| other != provider && self.config.provider(other).enabled && self.health(other).binary_found);
            let tone = if provider == Provider::OpenCode || has_another { Tone::Idle } else { Tone::Red };
            return (tone, "Not found", format!("Not installed on this PC{on_with_key}"), provider.is_subscription().then_some("Install"));
        }
        let until = |at: DateTime<Utc>| at.with_timezone(&chrono::Local).format("%-d %b").to_string();
        match &health.login {
            Some(l) if !l.signed_in => (Tone::Red, "Signed out", "Sign in to use it here".into(), Some("Sign In")),
            Some(l) => match l.problem(Utc::now()) {
                Some(problem) if problem.starts_with("sign-in ends") => (Tone::Amber, "Sign-in ending", sentence_case(&problem), Some("Sign In")),
                Some(problem) => (Tone::Red, "Signed out", sentence_case(&problem), Some("Sign In")),
                None => (Tone::Green, "Ready", l.expires.map_or("Signed in".into(), |at| format!("Signed in until {}", until(at))), None),
            },
            None => (Tone::Green, "Ready", "Installed".into(), None),
        }
    }

    pub fn refresh_settings_diagnostics(&self, ui: &mut Ui, ids: &Ids) {
        let p = &self.palette;
        let d = &self.diagnostics;
        let set = &ids.set;
        let mut look = false;
        for a in &set.assistants {
            let (tone, short, words, fix) = self.standing(a.provider);
            set_pill(ui, a.pill, tone, short, p);
            ui.set_text(a.words, &words);
            ui.set_visible(a.fix, fix.is_some());
            if let Some(fix) = fix {
                ui.set_text(a.fix, fix);
                ui.set_name(a.fix, &format!("{fix}: {}", provider_display_name(a.provider)));
            }
            let used = self.config.provider(a.provider).enabled;
            look |= used && fix.is_some() && tone != Tone::Idle;
            let health = self.health(a.provider);
            let wanted = &self.config.provider(a.provider).binary_path;
            let program = match (&health.resolved_binary, &health.version_line) {
                _ if !self.diagnostics_loaded => "Checking\u{2026}".to_string(),
                (Some(file), Some(version)) => format!("{version}  \u{b7}  {file}"),
                (Some(file), None) => file.clone(),
                (None, _) => format!("There is no \u{201c}{wanted}\u{201d} on this PC"),
            };
            ui.set_text(set.opt(Key::Of(a.provider, Part::Program)).help, &program);
            let (all, folder) = (self.snapshot.total_count(a.provider), &health.data_dir);
            let folder = if folder.as_os_str().is_empty() { String::new() } else { format!("  \u{b7}  {}", folder.display()) };
            ui.set_text(a.sessions, &format!("{all} in Hearth{folder}"));
        }
        self.mark_settings_page(ui, ids, Page::Assistants, if look { PageMark::Look } else { PageMark::None });
        for (provider, pip) in [(Provider::Google, ids.aside_agy_pip), (Provider::Anthropic, ids.aside_claude_pip)] {
            let color = match self.standing(provider).0 {
                Tone::Green => p.green,
                Tone::Amber => p.amber,
                Tone::Idle => p.muted,
                _ => p.red,
            };
            ui.set_fill(pip, Some(color));
        }

        let place = if d.config_path.as_os_str().is_empty() { "~/.hearth/config.json".to_string() } else { d.config_path.display().to_string() };
        ui.set_text(set.file, &if d.config_exists { place } else { format!("{place}, not made yet: everything is as usual") });
        let found = if d.wezterm_found { "Found on this PC" } else { "Not found on this PC: PowerShell opens instead" };
        ui.set_text(set.opt(Key::WezTerm).help, found);
        self.refresh_keys(ui, ids);
        self.refresh_agent_tools(ui, ids);
    }

    /// The providers with a key. Never the key itself: whether there is one, and where it is.
    fn refresh_keys(&self, ui: &mut Ui, ids: &Ids) {
        let (set, d) = (&ids.set, &self.diagnostics);
        let folder = self.config.effective_keys_dir().map(|dir| dir.display().to_string());
        let info = match (folder, hearth_core::key_vault::vault()) {
            (Some(dir), _) => format!("Read too: {dir}"),
            (None, Some(_)) => "Optional: a key you add above is encrypted by Windows".to_string(),
            (None, None) => "Optional".to_string(),
        };
        ui.set_text(set.opt(Key::KeysFolder).help, &info);
        let mut keys = 0;
        for &(provider, model, place, state) in &set.key_rows {
            let chosen = self.config.provider(provider).default_model.as_str();
            ui.set_text(model, if chosen.is_empty() { "Model: chosen in each session" } else { chosen });
            let found = d.key_statuses.iter().find(|k| k.provider == provider && k.found);
            keys += usize::from(found.is_some());
            ui.set_text(place, &found.map_or(String::new(), |k| k.place().to_string()));
            ui.set_visible(place, found.is_some());
            set_pill(ui, state, if found.is_some() { Tone::Green } else { Tone::Idle }, if found.is_some() { "Key found" } else { "Missing" }, &self.palette);
            // With no key, the button says it.
            ui.set_visible(state, found.is_some());
            if let Some((add, _)) = set.key_buttons.iter().find(|(_, of)| *of == provider) {
                ui.set_text(*add, if found.is_some() { "Change" } else { "Add Key" });
                ui.set_name(*add, &format!("{} key for {}", if found.is_some() { "Change the" } else { "Add a" }, provider.label()));
            }
        }
        if let Some(page) = set.pages.iter().find(|p| p.page == Page::Keys) {
            ui.set_visible(page.count, keys > 0);
            ui.set_text(page.count, &keys.to_string());
        }
    }

    fn refresh_agent_tools(&self, ui: &mut Ui, ids: &Ids) {
        let (set, d, p) = (&ids.set, &self.diagnostics, &self.palette);
        let linked = d.google.mcp_registered;
        let (tone, short, words) = match linked {
            Some(true) => (Tone::Green, "Connected", "It can see the other agents, message them and use the build queue"),
            Some(false) => (Tone::Amber, "Not connected", "Connect them so it can message the other agents and use the build queue"),
            None => (Tone::Idle, "Unknown", "Antigravity's own settings were not found"),
        };
        set_pill(ui, set.mcp_pill, tone, short, p);
        ui.set_text(set.mcp_words, words);
        ui.set_visible(set.mcp_link, linked != Some(true));

        let (badge, detail, hooks) = detect_agent_hooks();
        let tone = match hooks {
            HookTone::Active => Tone::Green,
            HookTone::Partial => Tone::Amber,
            HookTone::Missing => Tone::Idle,
        };
        set_pill(ui, set.hooks_pill, tone, badge, p);
        ui.set_text(set.hooks_words, &detail);

        // Lore: whether it answers, and which agents have it.
        let lore = &d.lore_status;
        let anyone = lore.claude_mcp_linked || lore.agy_mcp_linked;
        let tone = match (lore.is_connected(), anyone) {
            (true, true) => Tone::Green,
            (false, false) if lore.binary_path.is_none() => Tone::Idle,
            _ => Tone::Amber,
        };
        set_pill(ui, set.lore_pill, tone, &sentence_case(&lore.summary_badge()), p);
        let with: Vec<&str> = [(lore.claude_mcp_linked, "Claude"), (lore.agy_mcp_linked, "Antigravity")].into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect();
        let mut words = match (with.is_empty(), &lore.binary_path) {
            (false, _) => format!("What your team knows, for {}", with.join(" and ")),
            (true, Some(_)) => "Installed, and no agent uses it yet".to_string(),
            (true, None) => "Not on this PC".to_string(),
        };
        if lore.skills_installed > 0 {
            words.push_str(&format!(", with {} skill{}", lore.skills_installed, if lore.skills_installed == 1 { "" } else { "s" }));
        }
        // A Lore with no server of its own has none to be down.
        if !lore.server_online && lore.server_url_configured {
            words.push_str(&format!(". Its server at {} does not answer", lore.server_addr));
        }
        ui.set_text(set.lore_words, &words);
        let look = self.diagnostics_loaded && (linked == Some(false) && self.config.google.enabled || matches!(hooks, HookTone::Partial));
        self.mark_settings_page(ui, ids, Page::Tools, if look { PageMark::Look } else { PageMark::None });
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
            "Not set",
            "There is no home folder to look in".to_string(),
            HookTone::Missing,
        );
    };

    let agy_path = home.join(".gemini").join("config").join("hooks.json");
    let claude_path = home.join(".claude").join("settings.json");
    let (agy_linked, agy_label) = probe_hook_file(&agy_path);
    let (claude_linked, claude_label) = probe_hook_file(&claude_path);

    let (badge, detail, tone) = match (agy_linked, claude_linked) {
        (true, true) => ("On", "Claude and Antigravity read their messages while they work".to_string(), HookTone::Active),
        (true, false) => ("Only Antigravity", format!("Claude's settings.json: {claude_label}"), HookTone::Partial),
        (false, true) => ("Only Claude", format!("Antigravity's hooks.json: {agy_label}"), HookTone::Partial),
        (false, false) => ("Off", format!("Claude's settings.json: {claude_label} \u{b7} Antigravity's hooks.json: {agy_label}"), HookTone::Missing),
    };
    (badge, detail, tone)
}

/// "LORE: ONLINE (UNLINKED)" → "Lore online (unlinked)": pills are sentence case (see docs/design-system.md).
pub(super) fn sentence_case(s: &str) -> String {
    let lower = s.replace(": ", " ").to_lowercase();
    let mut c = lower.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::tests_fixtures::{multi_repo_snapshot, sample_diagnostics};
    use super::*;

    #[test]
    fn an_assistant_that_is_not_here_is_a_fault_only_when_there_is_no_other() {
        let mut found = sample_diagnostics();
        found.google.binary_found = false;
        let (mut ui, ids, mut state) = build_with_config(multi_repo_snapshot(), HearthConfig::default(), found, true);
        let mark = ids.set.pages.iter().find(|p| p.page == Page::Assistants).unwrap().dot;
        let look = |ui: &mut Ui, state: &RelayUiState| {
            state.refresh_settings_diagnostics(ui, &ids);
            let (tone, short, _, fix) = state.standing(Provider::Google);
            assert_eq!((short, fix), ("Not found", Some("Install")), "it can still be added");
            (tone, ui.nodes[ids.aside_agy_pip].style.fill, ui.nodes[mark].visible)
        };
        let (muted, red) = (state.palette.muted, state.palette.red);
        assert_eq!(look(&mut ui, &state), (Tone::Idle, Some(muted), false));
        // OpenCode alone is enough, and one that is turned off does not count.
        state.diagnostics.anthropic.binary_found = false;
        assert_eq!(look(&mut ui, &state).0, Tone::Idle);
        state.config.opencode.enabled = false;
        assert_eq!(look(&mut ui, &state), (Tone::Red, Some(red), true));
    }
}
