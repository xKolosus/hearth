//! Settings UI cards for OpenCode CLI, API-key providers, Lore memory, and agent inbox hooks.
//! STRICT SECURITY INVARIANT: Displays ONLY `keys_dir` path, `.env` filenames, and
//! `KEY FOUND` / `MISSING` status pills — NEVER reads or displays any secret values.

#[allow(unused_imports)]
use super::*;

pub(super) const API_PROVIDERS: &[Provider] = &[
    Provider::OpenCode,
    Provider::OpenRouter,
    Provider::Mistral,
    Provider::Groq,
    Provider::GoogleApi,
    Provider::Vercel,
];

/// The last column: whether a key is there, and the button to add or change it.
const KEY_W: f32 = 158.0;

pub(super) struct SettingsApiPart {
    pub set_keys_dir: Id,
    pub set_keys_dir_info: Id,
    pub set_opencode_status_badge: Id,
    pub set_opencode_bin_info: Id,
    pub set_api_provider_rows: Vec<(Provider, Id, Id, Id)>,
    pub set_key_buttons: Vec<(Id, Provider)>,
    pub platforms: super::platforms::PlatformForm,
}

pub(super) struct SettingsIntegrationsPart {
    /// The title and the card.
    pub section: [Id; 2],
    pub set_lore_status_badge: Id,
    pub set_lore_detail_info: Id,
    pub set_hooks_status_badge: Id,
    pub set_hooks_detail_info: Id,
}

pub(super) fn build_api_section(
    ui: &mut Ui,
    settings_scroll: Id,
    p: Palette,
    f: crate::theme::Fonts,
) -> SettingsApiPart {
    ui.text(
        settings_scroll,
        Label::new("API KEYS AND OPENCODE", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );

    let card = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let body = ui.column(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );

    // 1. Keys folder input (shows path ONLY, never contents)
    let keys_col = ui.column(body, Style::new().w(Len::Fill(1.0)).gap(4.0));
    ui.text(
        keys_col,
        Label::new("Keys folder (optional)", f.sans_med, TEXT_SECONDARY, p.muted),
        Style::new(),
    );
    let set_keys_dir = ui.field(
        keys_col,
        Field::new("", f.tab, TEXT_UI, p.ink)
            .placeholder("a folder with your own key files", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(crate::theme::CONTROL_H))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let set_keys_dir_info = ui.text(
        keys_col,
        Label::new(
            "Hearth looks for the files' names and whether each holds a key. A key is never shown.",
            f.tab,
            TEXT_SECONDARY,
            p.muted,
        )
        .ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );

    // 2. Full-width OpenCode CLI health bar
    let oc_box = ui.column(
        body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 9.0, 12.0, 9.0)
            .gap(4.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let oc_hdr = ui.row(
        oc_box,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(7.0)
            .cross(Align::Center),
    );
    ui.custom(
        oc_hdr,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_provider_logo(c, r, Provider::OpenCode);
        }),
        Style::new().size(14.0, 14.0),
    );
    ui.text(oc_hdr, Label::new("OpenCode", f.sans_semi, TEXT_UI, p.ink), Style::new());
    ui.text(oc_hdr, Label::new("CLI", f.sans, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.0)));
    let set_opencode_status_badge = pill(ui, oc_hdr, Tone::Amber, "Checking…", &p);
    let set_opencode_bin_info = ui.text(
        oc_box,
        Label::new("Checking…", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );

    // 3. Compact provider status table (NO secrets!)
    ui.column(
        body,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(1.0))
            .fill(p.line),
    );
    let tbl_hdr = ui.row(
        body,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .gap(10.0)
            .cross(Align::Center),
    );
    ui.text(
        tbl_hdr,
        Label::new("PROVIDER", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().w(Len::Px(176.0)),
    );
    ui.text(
        tbl_hdr,
        Label::new("DEFAULT MODEL", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.text(
        tbl_hdr,
        Label::new("KEY IS IN", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().w(Len::Px(150.0)),
    );
    ui.text(
        tbl_hdr,
        Label::new("KEY", f.sans_semi, TEXT_HEADER, p.muted).align(Align::End),
        Style::new().w(Len::Px(KEY_W)),
    );

    let mut set_api_provider_rows = Vec::with_capacity(API_PROVIDERS.len());
    let mut set_key_buttons = Vec::with_capacity(API_PROVIDERS.len());
    for &prov in API_PROVIDERS {
        let row = ui.row(
            body,
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(34.0))
                .pad(8.0, 0.0, 8.0, 0.0)
                .gap(10.0)
                .cross(Align::Center)
                .radius(RADII.control)
                .fill(p.bg)
                .border(1.0, p.line),
        );
        let name_wrap = ui.row(
            row,
            Style::new()
                .w(Len::Px(176.0))
                .gap(7.0)
                .cross(Align::Center),
        );
        ui.custom(
            name_wrap,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                draw_provider_logo(c, r, prov);
            }),
            Style::new().size(13.0, 13.0),
        );
        ui.text(
            name_wrap,
            Label::new(prov.label(), f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)),
        );

        let model_id = ui.text(
            row,
            Label::new("-", f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)),
        );
        let env_file_id = ui.text(
            row,
            Label::new("-", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
            Style::new().w(Len::Px(150.0)),
        );
        let status_wrap = ui.row(
            row,
            Style::new()
                .w(Len::Px(KEY_W))
                .gap(8.0)
                .main(Align::End)
                .cross(Align::Center),
        );
        let status_pill = pill(ui, status_wrap, Tone::Idle, "Missing", &p);
        let add = ui.button(
            status_wrap,
            btn("Add key", f.sans_med, TEXT_SECONDARY, p.ink, p.surface_hover),
            Style::new().h(Len::Px(24.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface_alt).border(1.0, p.line),
        );
        set_key_buttons.push((add, prov));
        set_api_provider_rows.push((prov, model_id, env_file_id, status_pill));
    }

    let platforms = super::platforms::build_platform_form(ui, body, p, f);

    SettingsApiPart {
        set_keys_dir,
        set_keys_dir_info,
        set_opencode_status_badge,
        set_opencode_bin_info,
        set_api_provider_rows,
        set_key_buttons,
        platforms,
    }
}

pub(super) fn build_knowledge_and_integrations_section(
    ui: &mut Ui,
    settings_scroll: Id,
    p: Palette,
    f: crate::theme::Fonts,
) -> SettingsIntegrationsPart {
    let title = ui.text(
        settings_scroll,
        Label::new("KNOWLEDGE & INTEGRATIONS", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new(),
    );

    let card = ui.column(
        settings_scroll,
        Style::new()
            .w(Len::Fill(1.0))
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let body = ui.column(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 14.0)
            .gap(10.0),
    );

    let health_row = ui.row(body, Style::new().w(Len::Fill(1.0)).gap(12.0));

    // Left card — LORE MEMORY
    let lore_box = ui.column(
        health_row,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 10.0, 12.0, 10.0)
            .gap(5.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let lore_hdr = ui.row(
        lore_box,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(7.0)
            .cross(Align::Center),
    );
    ui.text(lore_hdr, Label::new("Lore memory", f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
    let set_lore_status_badge = pill(ui, lore_hdr, Tone::Idle, "Unknown", &p);
    let set_lore_detail_info = ui.text(
        lore_box,
        Label::new("MCP links & skills: probing…", f.tab, TEXT_SECONDARY, p.muted)
            .ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.paragraph(
        lore_box,
        Paragraph::new(
            "Shared cross-provider memory, decisions & skills across Antigravity, Claude & OpenCode",
            f.sans,
            TEXT_SECONDARY,
            p.muted,
        )
        .leading(leading(f.sans, LINE_UI)),
        Style::new().w(Len::Fill(1.0)),
    );

    // Right card — AGENT INBOX HOOKS
    let hooks_box = ui.column(
        health_row,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 10.0, 12.0, 10.0)
            .gap(5.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let hooks_hdr = ui.row(
        hooks_box,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(7.0)
            .cross(Align::Center),
    );
    ui.text(hooks_hdr, Label::new("Agent chat hooks", f.sans_semi, TEXT_UI, p.ink), Style::new().w(Len::Fill(1.0)));
    let set_hooks_status_badge = pill(ui, hooks_hdr, Tone::Idle, "Not set", &p);
    let set_hooks_detail_info = ui.text(
        hooks_box,
        Label::new(
            "AGY hooks.json: probing… · Claude settings.json: probing…",
            f.tab,
            TEXT_SECONDARY,
            p.muted,
        )
        .ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.paragraph(
        hooks_box,
        Paragraph::new(
            "Hands an agent its waiting messages during its turn. Costs no tokens when there are none",
            f.sans,
            TEXT_SECONDARY,
            p.muted,
        )
        .leading(leading(f.sans, LINE_UI)),
        Style::new().w(Len::Fill(1.0)),
    );

    SettingsIntegrationsPart {
        section: [title, card],
        set_lore_status_badge,
        set_lore_detail_info,
        set_hooks_status_badge,
        set_hooks_detail_info,
    }
}
