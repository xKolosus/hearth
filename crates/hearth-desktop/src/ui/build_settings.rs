#[allow(unused_imports)]
use super::*;

pub(super) struct SettingsPart {
    pub view_settings: Id,
    pub set_config_path_label: Id,
    pub set_config_error_banner: Id,
    pub set_config_error_text: Id,
    pub btn_set_probe: Id,
    pub btn_set_projects: Id,
    pub btn_set_setup: Id,
    pub btn_set_details: Id,
    /// Shown only with "Show details": paths, versions and the wiring between programs.
    pub set_details: Vec<Id>,
    pub btn_set_reset: Id,
    pub btn_set_save: Id,
    pub set_g_status_badge: Id,
    pub set_g_mcp_badge: Id,
    pub set_g_bin_info: Id,
    pub set_g_dir_info: Id,
    pub set_g_enabled: Id,
    pub set_g_binary: Id,
    pub set_g_model: Id,
    pub set_g_effort: Id,
    pub set_g_skip_perms: Id,
    pub btn_set_g_test: Id,
    pub btn_set_g_mcp: Id,
    pub btn_set_g_login: Id,
    pub set_a_status_badge: Id,
    pub set_a_bin_info: Id,
    pub set_a_dir_info: Id,
    pub set_a_enabled: Id,
    pub set_a_binary: Id,
    pub set_a_model: Id,
    pub set_a_effort: Id,
    pub set_a_skip_perms: Id,
    pub btn_set_a_verify: Id,
    pub btn_set_a_login: Id,
    pub set_code_roots: Id,
    pub set_poll_choice: Id,
    pub set_default_view_choice: Id,
    pub set_ui_zoom: Id,
    pub set_auto_quota: Id,
    pub set_check_websites: Id,
    pub set_show_aux_default: Id,
    pub set_terminal_choice: Id,
    pub set_wezterm_path: Id,
    pub set_wezterm_badge: Id,
    pub set_state_dir_label: Id,
    pub btn_set_open_state_dir: Id,
    pub set_keys_dir: Id,
    pub set_keys_dir_info: Id,
    pub set_opencode_status_badge: Id,
    pub set_opencode_bin_info: Id,
    pub set_lore_status_badge: Id,
    pub set_lore_detail_info: Id,
    pub set_hooks_status_badge: Id,
    pub set_hooks_detail_info: Id,
    pub set_api_provider_rows: Vec<(Provider, Id, Id, Id)>,
    /// "Add key" on each of those rows, or "Change".
    pub set_key_buttons: Vec<(Id, Provider)>,
    pub platforms: super::platforms::PlatformForm,
    pub phone: super::phone_card::PhoneCard,
}

pub(super) fn build_settings_view(
    ui: &mut Ui,
    main_stage: Id,
    p: Palette,
    f: crate::theme::Fonts,
    config: &HearthConfig,
    pickers: &mut Pickers,
) -> SettingsPart {
    // -------------------------------------------------------------------------
    // 4F. Settings & Subscriptions View (Ctrl+6 / Ctrl+,)
    // -------------------------------------------------------------------------
    let view_settings = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );
    ui.set_visible(view_settings, false);

    // Header bar
    let set_hdr = ui.row(
        view_settings,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(56.0))
            .pad(20.0, 0.0, 20.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.surface),
    );
    let set_hdr_titles = ui.column(set_hdr, Style::new().w(Len::Fill(1.0)).gap(2.0));
    ui.text(
        set_hdr_titles,
        Label::new("Settings", f.sans_semi, TEXT_TITLE, p.ink),
        Style::new(),
    );
    let set_config_path_label = ui.text(
        set_hdr_titles,
        Label::new("Config: ~/.hearth/config.json", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_set_setup = ui.button(
        set_hdr,
        btn("Sign In and Keys\u{2026}", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
    );
    let btn_set_details = ui.button(
        set_hdr,
        btn("Show details", f.sans_med, TEXT_UI, p.muted, p.surface_hover),
        Style::new().h(Len::Px(28.0)).pad(11.0, 0.0, 11.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
    );
    let btn_set_probe = ui.button(
        set_hdr,
        btn("Check again", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_reset = ui.button(
        set_hdr,
        btn("Reset Defaults", f.sans_med, TEXT_UI, p.muted, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_save = ui.button(
        set_hdr,
        btn("Save Settings", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .radius(RADII.control)
            .fill(p.accent),
    );
    ui.column(
        view_settings,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line),
    );

    // One-line Calm Charcoal danger banner shown whenever config.json fails strict load/validation.
    let set_config_error_banner = ui.row(
        view_settings,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(20.0, 7.0, 20.0, 7.0)
            .cross(Align::Center)
            .fill(p.red_bg)
            .border(1.0, p.red.alpha(90)),
    );
    let set_config_error_text = ui.text(
        set_config_error_banner,
        Label::new("", f.sans_med, TEXT_UI, p.red).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.set_visible(set_config_error_banner, false);

    // Scrollable settings body
    let settings_list = ui.list(
        view_settings,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(20.0, 0.0, 22.0, 0.0)
            .fill(p.bg),
    );
    ui.set_name(settings_list, "Settings sections");
    let settings_scroll = ui.column(settings_list, Style::new().w(Len::Fill(1.0)).pad(0.0, 16.0, 0.0, 24.0).gap(14.0));

    let make_set_field = |ui: &mut Ui, parent: Id, title: &str, ph: &str, w: Len| {
        let col = ui.column(parent, Style::new().w(w).gap(4.0));
        ui.text(col, Label::new(title, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        ui.field(
            col,
            Field::new("", f.tab, TEXT_UI, p.ink).placeholder(ph, p.muted),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(CONTROL_H))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(RADII.control)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let make_set_toggle = |ui: &mut Ui, parent: Id, title: &str, on_color: Color| {
        let row = ui.row(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .gap(10.0)
                .cross(Align::Center),
        );
        ui.text(
            row,
            Label::new(title, f.sans_med, TEXT_UI, p.body),
            Style::new().w(Len::Fill(1.0)),
        );
        ui.toggle(
            row,
            Toggle {
                on: false,
                on_color: Some(on_color),
                off_color: Some(p.line),
            },
            Style::new(),
        )
    };

    // Section 1 — SUBSCRIPTIONS (Two side-by-side provider cards)
    ui.text(
        settings_scroll,
        Label::new("ASSISTANTS", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );
    let subs_row = ui.row(
        settings_scroll,
        Style::new().w(Len::Fill(1.0)).gap(14.0),
    );

    // Left Card — GOOGLE · ANTIGRAVITY
    let card_g = ui.column(
        subs_row,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let card_g_body = ui.column(
        card_g,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    let card_g_hdr = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
    );
    ui.custom(
        card_g_hdr,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(18.0, 18.0),
    );
    // Provider hue lives only in the mark: the title is ink, the vendor muted.
    ui.text(card_g_hdr, Label::new("Antigravity", f.sans_semi, TEXT_UI, p.ink), Style::new());
    ui.text(card_g_hdr, Label::new("Google", f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    let set_g_mcp_badge = pill(ui, card_g_hdr, Tone::Idle, "MCP unknown", &p);
    let set_g_status_badge = pill(ui, card_g_hdr, Tone::Amber, "Checking…", &p);
    let card_g_diag = ui.column(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(3.0),
    );
    let set_g_bin_info = ui.text(
        card_g_diag,
        Label::new("Checking…", f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_g_dir_info = ui.text(
        card_g_diag,
        Label::new("Brain dir: -", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_g_enabled = make_set_toggle(ui, card_g_body, "Use Antigravity in Hearth", p.accent);
    let set_g_binary = make_set_field(ui, card_g_body, "CLI Binary", "agy.exe", Len::Fill(1.0));
    let g_model_row = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let set_g_model = make_set_field(
        ui,
        g_model_row,
        "Default Model",
        "Antigravity's own default",
        Len::Fill(1.0),
    );
    let g_eff_col = ui.column(g_model_row, Style::new().w(Len::Px(112.0)).gap(4.0));
    ui.text(g_eff_col, Label::new("Default Effort", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    let set_g_effort = pickers.add(ui, g_eff_col, effort_pick_items(), 2, Len::Fill(1.0), "Default Effort");
    let set_g_skip_perms = make_set_toggle(
        ui,
        card_g_body,
        "Let it act without asking (it skips every permission check)",
        p.accent,
    );
    let g_actions = ui.row(
        card_g_body,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_set_g_test = ui.button(
        g_actions,
        btn("Check", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_g_mcp = ui.button(
        g_actions,
        btn("Connect hearth-mcp", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_g_login = ui.button(
        g_actions,
        btn("Sign in", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Right Card — ANTHROPIC · CLAUDE
    let card_a = ui.column(
        subs_row,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let card_a_body = ui.column(
        card_a,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    let card_a_hdr = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(8.0).cross(Align::Center),
    );
    ui.custom(
        card_a_hdr,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.text(card_a_hdr, Label::new("Claude", f.sans_semi, TEXT_UI, p.ink), Style::new());
    ui.text(card_a_hdr, Label::new("Anthropic", f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    let set_a_status_badge = pill(ui, card_a_hdr, Tone::Amber, "Checking…", &p);
    let card_a_diag = ui.column(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(3.0),
    );
    let set_a_bin_info = ui.text(
        card_a_diag,
        Label::new("Checking…", f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_a_dir_info = ui.text(
        card_a_diag,
        Label::new("Projects dir: -", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_a_enabled = make_set_toggle(ui, card_a_body, "Use Claude in Hearth", p.accent);
    let set_a_binary = make_set_field(ui, card_a_body, "CLI Binary", "claude.exe", Len::Fill(1.0));
    let a_model_row = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let set_a_model = make_set_field(
        ui,
        a_model_row,
        "Default Model",
        "opus, sonnet or an exact id",
        Len::Fill(1.0),
    );
    let a_eff_col = ui.column(a_model_row, Style::new().w(Len::Px(112.0)).gap(4.0));
    ui.text(a_eff_col, Label::new("Default Effort", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    let set_a_effort = pickers.add(ui, a_eff_col, effort_pick_items(), 2, Len::Fill(1.0), "Default Effort");
    let set_a_skip_perms = make_set_toggle(
        ui,
        card_a_body,
        "Let it act without asking (it skips every permission check)",
        p.accent,
    );
    let a_actions = ui.row(
        card_a_body,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_set_a_verify = ui.button(
        a_actions,
        btn("Check", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_set_a_login = ui.button(
        a_actions,
        btn("Sign in", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Section 1B — API & OPENCODE PROVIDERS
    let api_part = build_settings_api::build_api_section(ui, settings_scroll, p, f);

    // Section 1C — KNOWLEDGE & INTEGRATIONS
    let integ_part =
        build_settings_api::build_knowledge_and_integrations_section(ui, settings_scroll, p, f);

    let phone = super::phone_card::build_phone_card(ui, settings_scroll, p, f);

    // Section 2 — WORKSPACE & LIVE POLLING
    let card_ws = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let card_ws_body = ui.column(
        card_ws,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    ui.text(
        card_ws_body,
        Label::new("PROJECTS AND WINDOW", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );
    let set_code_roots = make_set_field(
        ui,
        card_ws_body,
        "Folders with your projects (; between them)",
        "Found from your sessions",
        Len::Fill(1.0),
    );
    let projects_row = ui.row(card_ws_body, Style::new().w(Len::Fill(1.0)).gap(12.0).cross(Align::Center));
    let projects_col = ui.column(projects_row, Style::new().w(Len::Fill(1.0)).gap(2.0));
    ui.text(projects_col, Label::new("Projects in your lists", f.sans_med, TEXT_UI, p.ink), Style::new());
    ui.text(
        projects_col,
        Label::new("Hide the ones you don't want to see. Nothing is moved or deleted.", f.sans, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_set_projects = ui.button(
        projects_row,
        btn("Choose Projects\u{2026}", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new().h(Len::Px(28.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
    );
    let ws_choices = ui.row(
        card_ws_body,
        Style::new().w(Len::Fill(1.0)).gap(12.0).cross(Align::End),
    );
    let mut make_set_choice = |ui: &mut Ui, parent: Id, title: &str, opts: Vec<PickItem>, sel: usize| {
        let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(4.0));
        ui.text(col, Label::new(title, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        pickers.add(ui, col, opts, sel, Len::Fill(1.0), title)
    };
    let set_poll_choice = make_set_choice(
        ui,
        ws_choices,
        "Auto-Refresh Interval",
        POLL_INTERVAL_LABELS
            .iter()
            .zip(POLL_INTERVAL_DETAILS)
            .map(|(l, d)| if d.is_empty() { PickItem::new(*l) } else { PickItem::new(*l).detail(*d) })
            .collect(),
        1,
    );
    let set_default_view_choice = make_set_choice(
        ui,
        ws_choices,
        "Default Startup View",
        vec![
            PickItem::new("Workspace").detail("Thread and Inspector"),
            PickItem::new("Board").detail("Side-by-side provider lanes"),
        ],
        0,
    );
    let set_ui_zoom = make_set_choice(
        ui,
        ws_choices,
        "Interface Zoom",
        crate::theme::ZOOM_LEVELS
            .iter()
            .map(|&z| {
                let item = PickItem::new(crate::theme::zoom_label(z));
                if z == 1.0 { item.detail("Default · Ctrl+0") } else { item }
            })
            .collect(),
        crate::theme::zoom_index(crate::theme::zoom()),
    );
    let ws_toggles = ui.row(
        card_ws_body,
        Style::new().w(Len::Fill(1.0)).gap(24.0).cross(Align::Center),
    );
    let ws_t1_col = ui.column(ws_toggles, Style::new().w(Len::Fill(1.0)));
    let set_auto_quota = make_set_toggle(
        ui,
        ws_t1_col,
        "Read Antigravity's quota at startup",
        p.accent,
    );
    let ws_t2_col = ui.column(ws_toggles, Style::new().w(Len::Fill(1.0)));
    let set_show_aux_default = make_set_toggle(
        ui,
        ws_t2_col,
        "Show the panel on the right at startup",
        p.accent,
    );
    let set_check_websites = make_set_toggle(
        ui,
        card_ws_body,
        "Check Websites Against Microsoft's List of Harmful Sites",
        p.accent,
    );

    // Section 3 — TERMINAL & SYSTEM GUARDRAILS
    let card_sys = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let card_sys_body = ui.column(
        card_sys,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );
    ui.text(
        card_sys_body,
        Label::new("TERMINAL", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );
    let sys_term_row = ui.row(
        card_sys_body,
        Style::new().w(Len::Fill(1.0)).gap(12.0).cross(Align::End),
    );
    let term_col = ui.column(sys_term_row, Style::new().w(Len::Px(220.0)).gap(4.0));
    ui.text(term_col, Label::new("Open terminals in", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    let set_terminal_choice =
        pickers.add(ui, term_col, PickItem::plain(TerminalPreference::labels()), 0, Len::Fill(1.0), "Open terminals in");
    let set_wezterm_path = make_set_field(
        ui,
        sys_term_row,
        "WezTerm Executable",
        "Found by itself",
        Len::Fill(1.0),
    );
    let set_wezterm_badge = pill(ui, sys_term_row, Tone::Amber, "Not found", &p);
    let state_dir_row = ui.row(
        card_sys_body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 8.0, 10.0, 8.0)
            .gap(10.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_state_dir_label = ui.text(
        state_dir_row,
        Label::new("State Directory: ~/.hearth", f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_set_open_state_dir = ui.button(
        state_dir_row,
        btn("Open ~/.hearth Folder", f.sans_med, TEXT_UI, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );

    // Section 4: THIS MACHINE (read-only; edits go through `hearth env`). Read from the config when the view is built.
    let card_machine = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let card_machine_body = ui.column(
        card_machine,
        Style::new().w(Len::Fill(1.0)).pad(16.0, 12.0, 16.0, 14.0).gap(6.0),
    );
    ui.text(
        card_machine_body,
        Label::new("THIS MACHINE", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );
    for line in hearth_core::machine::card_lines(config) {
        ui.text(
            card_machine_body,
            Label::new(&line, f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
            Style::new().w(Len::Fill(1.0)),
        );
    }
    ui.text(
        card_machine_body,
        Label::new("Edit with `hearth env project add|rm` and `hearth env name`.", f.sans, TEXT_SECONDARY, p.muted),
        Style::new(),
    );

    let around = |ui: &Ui, field: Id| ui.nodes[field].parent.expect("a field stands in its column");
    let mut set_details = vec![
        set_config_path_label,
        set_g_mcp_badge,
        btn_set_g_mcp,
        set_g_dir_info,
        set_a_dir_info,
        around(ui, set_g_binary),
        around(ui, set_a_binary),
        around(ui, set_wezterm_path),
        set_wezterm_badge,
        state_dir_row,
        card_machine,
    ];
    set_details.extend(integ_part.section);
    for id in &set_details {
        ui.set_visible(*id, false);
    }

    SettingsPart {
        view_settings,
        btn_set_details,
        set_details,
        set_config_path_label,
        set_config_error_banner,
        set_config_error_text,
        btn_set_probe,
        btn_set_projects,
        btn_set_setup,
        btn_set_reset,
        btn_set_save,
        set_g_status_badge,
        set_g_mcp_badge,
        set_g_bin_info,
        set_g_dir_info,
        set_g_enabled,
        set_g_binary,
        set_g_model,
        set_g_effort,
        set_g_skip_perms,
        btn_set_g_test,
        btn_set_g_mcp,
        btn_set_g_login,
        set_a_status_badge,
        set_a_bin_info,
        set_a_dir_info,
        set_a_enabled,
        set_a_binary,
        set_a_model,
        set_a_effort,
        set_a_skip_perms,
        btn_set_a_verify,
        btn_set_a_login,
        set_code_roots,
        set_poll_choice,
        set_default_view_choice,
        set_ui_zoom,
        set_auto_quota,
        set_check_websites,
        set_show_aux_default,
        set_terminal_choice,
        set_wezterm_path,
        set_wezterm_badge,
        set_state_dir_label,
        btn_set_open_state_dir,
        set_keys_dir: api_part.set_keys_dir,
        set_keys_dir_info: api_part.set_keys_dir_info,
        set_opencode_status_badge: api_part.set_opencode_status_badge,
        set_opencode_bin_info: api_part.set_opencode_bin_info,
        set_lore_status_badge: integ_part.set_lore_status_badge,
        set_lore_detail_info: integ_part.set_lore_detail_info,
        set_hooks_status_badge: integ_part.set_hooks_status_badge,
        set_hooks_detail_info: integ_part.set_hooks_detail_info,
        set_api_provider_rows: api_part.set_api_provider_rows,
        set_key_buttons: api_part.set_key_buttons,
        platforms: api_part.platforms,
        phone,
    }
}
