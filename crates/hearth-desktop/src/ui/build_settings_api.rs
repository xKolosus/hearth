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
];

pub(super) struct SettingsApiPart {
    pub set_keys_dir: Id,
    pub set_keys_dir_info: Id,
    pub set_opencode_status_badge: Id,
    pub set_opencode_bin_info: Id,
    pub set_api_provider_rows: Vec<(Provider, Id, Id, Id)>,
}

pub(super) struct SettingsIntegrationsPart {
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
        Label::new("API & OPENCODE PROVIDERS", f.sans_semi, TEXT_HEADER, p.muted),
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
    ui.column(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(2.0))
            .fill(p.opencode),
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
        Label::new("Keys Folder (.env directory)", f.sans_med, TEXT_SECONDARY, p.muted),
        Style::new(),
    );
    let set_keys_dir = ui.field(
        keys_col,
        Field::new("", f.tab, TEXT_UI, p.ink)
            .placeholder(r"D:\tools\keys (auto-detected)", p.muted),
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
            "Only filenames and KEY FOUND / MISSING status are probed — secret values are never displayed.",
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
    ui.text(
        oc_hdr,
        Label::new("OPENCODE CLI", f.sans_semi, TEXT_HEADER, p.opencode),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_opencode_status_badge = ui.text(
        oc_hdr,
        Label::new("PROBING…", f.sans_semi, TEXT_HEADER, p.amber),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(RADII.badge)
            .fill(p.amber_bg),
    );
    let set_opencode_bin_info = ui.text(
        oc_box,
        Label::new("Binary: probing…", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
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
        Label::new("ENV FILE", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().w(Len::Px(150.0)),
    );
    ui.text(
        tbl_hdr,
        Label::new("KEY STATUS", f.sans_semi, TEXT_HEADER, p.muted).align(Align::End),
        Style::new().w(Len::Px(96.0)),
    );

    let mut set_api_provider_rows = Vec::with_capacity(API_PROVIDERS.len());
    for &prov in API_PROVIDERS {
        let (ink, _, _) = provider_colors(prov, &p);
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
        ui.column(
            name_wrap,
            Style::new().size(6.0, 6.0).radius(3.0).fill(ink),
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
                .w(Len::Px(96.0))
                .main(Align::End)
                .cross(Align::Center),
        );
        let status_pill = ui.text(
            status_wrap,
            Label::new("MISSING", f.tab_bold, TEXT_HEADER, p.muted),
            Style::new()
                .pad(7.0, 2.0, 7.0, 2.0)
                .radius(RADII.badge)
                .fill(p.idle_bg),
        );
        set_api_provider_rows.push((prov, model_id, env_file_id, status_pill));
    }

    SettingsApiPart {
        set_keys_dir,
        set_keys_dir_info,
        set_opencode_status_badge,
        set_opencode_bin_info,
        set_api_provider_rows,
    }
}

pub(super) fn build_knowledge_and_integrations_section(
    ui: &mut Ui,
    settings_scroll: Id,
    p: Palette,
    f: crate::theme::Fonts,
) -> SettingsIntegrationsPart {
    ui.text(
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
    ui.column(
        card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(2.0))
            .fill(p.accent),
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
    ui.column(
        lore_hdr,
        Style::new().size(7.0, 7.0).radius(3.5).fill(p.accent),
    );
    ui.text(
        lore_hdr,
        Label::new("LORE MEMORY", f.sans_semi, TEXT_HEADER, p.ember_bright),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_lore_status_badge = ui.text(
        lore_hdr,
        Label::new("LORE: --", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(RADII.badge)
            .fill(p.idle_bg),
    );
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
    ui.column(
        hooks_hdr,
        Style::new().size(7.0, 7.0).radius(3.5).fill(p.google_api),
    );
    ui.text(
        hooks_hdr,
        Label::new("AGENT INBOX HOOKS", f.sans_semi, TEXT_HEADER, p.google_api),
        Style::new().w(Len::Fill(1.0)),
    );
    let set_hooks_status_badge = ui.text(
        hooks_hdr,
        Label::new("NOT SET", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(RADII.badge)
            .fill(p.idle_bg),
    );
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
            "Auto-delivers Hearth mailbox digests into live turns with zero token cost when empty",
            f.sans,
            TEXT_SECONDARY,
            p.muted,
        )
        .leading(leading(f.sans, LINE_UI)),
        Style::new().w(Len::Fill(1.0)),
    );

    SettingsIntegrationsPart {
        set_lore_status_badge,
        set_lore_detail_info,
        set_hooks_status_badge,
        set_hooks_detail_info,
    }
}
