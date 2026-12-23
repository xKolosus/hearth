#[allow(unused_imports)]
use super::*;

pub(super) struct FocusPart {
    pub view_focus: Id,
    pub btn_back_to_parent: Id,
    pub insp_brand_icon: Id,
    pub insp_model: Id,
    pub insp_repo_badge: Id,
    pub insp_status_badge: Id,
    pub pr_header: PrHeader,
    pub insp_meta: Id,
    pub btn_show_diff: Id,
    pub btn_new_worktree: Id,
    pub btn_open_terminal: Id,
    pub btn_header_new_google: Id,
    pub btn_header_new_anthropic: Id,
    pub insp_messages_list: Id,
    pub composer_wrap: Id,
    pub live_run_strip: Id,
    pub live_run_dots: Id,
    pub live_run_label: Id,
    pub live_run_time: Id,
    pub live_run_preview: Id,
    pub btn_stop_run: Id,
    pub permission_bar: Id,
    pub permission_label: Id,
    pub btn_perm_approve: Id,
    pub btn_perm_deny: Id,
    pub question_panel: Id,
    pub queue_tray: Id,
    pub provider_picker_bar: Id,
    pub composer_attachments_row: Id,
    pub insp_target_icon: Id,
    pub insp_target_label: Id,
    pub elsewhere: super::elsewhere::ElsewhereRow,
    pub run_picker_slot: Id,
    pub composer: Id,
    pub btn_attach: Id,
    pub btn_folder: Id,
    pub btn_perm_mode: Id,
    pub btn_queue: Id,
    pub btn_send: Id,
    pub btn_handoff: Id,
    pub btn_race_both: Id,
    pub btn_new_google: Id,
    pub btn_new_anthropic: Id,
    pub btn_new_api_provider: Id,
}

pub(super) fn build_focus(
    ui: &mut Ui,
    main_stage: Id,
    p: Palette,
    f: crate::theme::Fonts,
    insp_provider_state: &Rc<Cell<Option<Provider>>>,
    live_anim_phase: &Rc<Cell<f32>>,
) -> FocusPart {
    // -------------------------------------------------------------------------
    // 4A. Focus View (Full-Height Chat Canvas + Collapsible Right Aux Pane)
    // -------------------------------------------------------------------------
    let view_focus = ui.row(
        main_stage,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );

    // Center Main Canvas
    let focus_center = ui.column(
        view_focus,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );

    // Crisp Conversation Header (58px, calm two-row hierarchy)
    let focus_header = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(58.0))
            .pad(14.0, 7.0, 14.0, 7.0)
            .gap(3.0)
            .main(Align::Center)
            .fill(p.bg),
    );
    let hdr_row = ui.row(
        focus_header,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(5.0),
    );
    let btn_back_to_parent = ui.button(
        hdr_row,
        ghost_btn("← Parent", f.sans_med, TEXT_UI, p.accent, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control)
            .fill(p.ember_soft),
    );
    ui.set_name(btn_back_to_parent, "Back to parent session");
    ui.set_visible(btn_back_to_parent, false);
    let ips_head = insp_provider_state.clone();
    let insp_brand_icon = ui.custom(
        hdr_row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_head.get() {
            Some(prov) => draw_provider_logo(c, r, prov),
            None => draw_hearth_emblem(c, r),
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.set_name(insp_brand_icon, "Focus header brand icon");
    let insp_model = ui.text(
        hdr_row,
        Label::new("Select a session", f.sans_semi, TEXT_TITLE, p.ink).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_show_diff = ui.button(
        hdr_row,
        ghost_btn(&crate::diff_key::button_label(), f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(26.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );
    ui.set_name(btn_show_diff, "Show this session's changes");
    let btn_new_worktree = ui.button(
        hdr_row,
        ghost_btn("Worktree", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(26.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );
    ui.set_name(btn_new_worktree, "Start a new git worktree session");
    let btn_open_terminal = ui.button(
        hdr_row,
        ghost_btn("Terminal", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(26.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );
    let btn_header_new_google = ui.button(
        hdr_row,
        ghost_btn("+ Gemini", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(26.0))
            .pad(7.0, 0.0, 7.0, 0.0)
            .radius(RADII.control),
    );
    let btn_header_new_anthropic = ui.button(
        hdr_row,
        ghost_btn("+ Claude", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(26.0))
            .pad(7.0, 0.0, 7.0, 0.0)
            .radius(RADII.control),
    );

    let hdr_meta_row = ui.row(
        focus_header,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(7.0),
    );
    let insp_repo_badge = ui.text(
        hdr_meta_row,
        Label::new("no repo", f.sans_med, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(RADII.badge)
            .fill(p.surface),
    );
    let insp_status_badge = ui.text(
        hdr_meta_row,
        Label::new("", f.sans_med, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(RADII.badge)
            .fill(p.surface_alt),
    );
    ui.set_visible(insp_status_badge, false);
    let pr_header = crate::pr_badge::build_header(ui, hdr_meta_row, &p);
    let insp_meta = ui.text(
        hdr_meta_row,
        Label::new(
            "Start a new session or pick one from the sidebar",
            f.tab,
            TEXT_SECONDARY,
            p.muted,
        )
        .ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(focus_center, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Full-Height Scrollable Message Feed (centered calm reading column)
    let insp_messages_list = ui.list(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(28.0, 18.0, 28.0, 18.0)
            .gap(12.0)
            .fill(p.bg),
    );
    ui.set_name(insp_messages_list, "Conversation feed");
    ui.select_area(insp_messages_list);

    // Floating Rounded Composer Dock + Persistent Live Ember Pulse + Questions + Permissions + Queue
    let composer_wrap = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(28.0, 6.0, 28.0, 16.0)
            .gap(8.0)
            .fill(p.bg),
    );

    // 1. Sleek Hearth Ember Pulse indicator (updates in-place with zero list rebuild)
    let live_run_strip = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 8.0, 14.0, 8.0)
            .gap(4.0)
            .radius(RADII.card)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let live_run_top = ui.row(
        live_run_strip,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(8.0)
            .cross(Align::Center),
    );
    let phase_ref = live_anim_phase.clone();
    let live_run_dots = ui.custom(
        live_run_top,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_hearth_pulse_dots(c, r, phase_ref.get(), &p);
        }),
        Style::new().size(34.0, 14.0),
    );
    ui.set_name(live_run_dots, "Hearth waiting ember dots");
    let live_run_label = ui.text(
        live_run_top,
        Label::new("Forging reply…", f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let live_run_time = ui.text(live_run_top, Label::new("", f.tab, TEXT_SECONDARY, p.muted), Style::new());
    let btn_stop_run = ui.button(
        live_run_top,
        btn(&crate::stop_key::stop_button_label(), f.sans_semi, TEXT_UI, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(24.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.red_bg),
    );
    ui.set_name(btn_stop_run, "Stop this session's run");
    let live_run_preview = ui.text(
        live_run_strip,
        Label::new("", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        // Under the line above it, past the dots and their gap.
        Style::new().w(Len::Fill(1.0)).pad(42.0, 0.0, 0.0, 0.0),
    );
    ui.set_visible(live_run_preview, false);
    ui.set_visible(live_run_strip, false);

    // 2. Quick Permission Approval Bar (shown when an agent is Waiting for action approval)
    let permission_bar = ui.row(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 8.0, 14.0, 8.0)
            .gap(8.0)
            .cross(Align::Center)
            .radius(RADII.card)
            .fill(p.amber_bg)
            .border(1.0, p.amber.alpha(90)),
    );
    let permission_label = ui.text(
        permission_bar,
        Label::new("Agent is waiting for permission to continue.", f.sans_med, TEXT_UI, p.ink)
            .ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_perm_approve = ui.button(
        permission_bar,
        btn("Approve & Continue", f.sans_semi, TEXT_UI, p.green, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(RADII.control)
            .fill(p.green_bg),
    );
    let btn_perm_deny = ui.button(
        permission_bar,
        btn("Deny", f.sans_med, TEXT_UI, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(11.0, 0.0, 11.0, 0.0)
            .radius(RADII.control)
            .fill(p.red_bg),
    );
    ui.set_visible(permission_bar, false);

    // 3. Interactive Multi-Question Panel (populated when agent invokes ask_question / AskUserQuestion)
    let question_panel = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 10.0)
            .gap(8.0)
            .radius(RADII.card)
            .fill(p.surface)
            .border(1.0, p.accent.alpha(110)),
    );
    ui.set_visible(question_panel, false);

    // 4. First-Class Queued Messages Tray (works for both Antigravity & Claude; edit / send now / cancel)
    let queue_tray = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 8.0, 12.0, 8.0)
            .gap(6.0)
            .radius(RADII.card)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_visible(queue_tray, false);

    // 4B. Compact Provider Picker Popover Bar (toggled by `btn_new_api_provider`)
    let provider_picker_bar = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 6.0, 10.0, 6.0)
            .gap(5.0)
            .radius(RADII.card)
            .fill(p.surface)
            .border(1.0, p.hairline_strong),
    );
    ui.set_name(provider_picker_bar, "Provider picker popover bar");
    ui.set_visible(provider_picker_bar, false);

    // 5. Floating Rounded Composer Card (Claude Desktop / T3 Code / Codex dock)
    // Its rows start 8 px in themselves, so a plain button's words line up with the text above them.
    let composer_card = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(6.0, 10.0, 12.0, 10.0)
            .gap(6.0)
            .radius(RADII.composer)
            .fill(p.surface)
            .border(1.0, p.hairline_strong),
    );

    let elsewhere = super::elsewhere::build(ui, composer_card, &p);
    let insp_target_pill = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(CONTROL_H_SM))
            .pad(8.0, 0.0, 0.0, 0.0)
            .gap(6.0)
            .cross(Align::Center),
    );
    let ips_target = insp_provider_state.clone();
    let insp_target_icon = ui.custom(
        insp_target_pill,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_target.get() {
            Some(prov) => draw_provider_logo(c, r, prov),
            None => draw_hearth_emblem(c, r),
        }),
        Style::new().size(14.0, 14.0),
    );
    ui.set_name(insp_target_icon, "Composer target brand icon");
    let insp_target_label = ui.text(
        insp_target_pill,
        Label::new("Starting new session", f.sans_med, TEXT_UI, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_folder = ui.button(
        insp_target_pill,
        btn("Folder\u{2026}", f.sans_med, TEXT_SECONDARY, p.body, p.surface_hover),
        Style::new().h(Len::Px(CONTROL_H_SM)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.surface).border(1.0, p.line),
    );
    ui.set_name(btn_folder, "Choose the folder for the new session");
    // Model, effort and plan mode for the target session: run_picker.rs fills this row.
    let run_picker_slot = ui.row(insp_target_pill, Style::new().gap(6.0).cross(Align::Center));

    // Attached images / files chip strip (shown when attachments are present)
    let composer_attachments_row = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(8.0, 0.0, 0.0, 0.0)
            .gap(6.0)
            .cross(Align::Center),
    );
    ui.set_visible(composer_attachments_row, false);

    let mut composer_field = Field::new("", f.sans, TEXT_PROSE, p.ink)
        .multiline()
        .placeholder(
            "Message this session… (Enter to send)",
            p.muted,
        );
    composer_field.focus_ring = false;
    let composer = ui.field(
        composer_card,
        composer_field,
        Style::new()
            .w(Len::Fill(1.0))
            // Three lines of 15 px prose (the font's own 1.2 line height) and the 2 px inset.
            .h(Len::Px(60.0))
            .pad(8.0, 2.0, 2.0, 2.0),
    );
    ui.set_name(composer, "Prompt composer");

    // Secondary quick-launch / handoff strip so primary Send/Queue always fit at 1020x640
    let composer_quick_row = ui.row(
        composer_card,
        Style::new().w(Len::Fill(1.0)).gap(1.0).cross(Align::Center),
    );
    let btn_new_google = ui.button(
        composer_quick_row,
        ghost_btn("+ Gemini", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(8.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );
    let btn_new_anthropic = ui.button(
        composer_quick_row,
        ghost_btn("+ Claude", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(5.0, 0.0, 5.0, 0.0)
            .radius(RADII.control),
    );
    let btn_new_api_provider = ui.button(
        composer_quick_row,
        ghost_btn("+ Other ▾", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(5.0, 0.0, 5.0, 0.0)
            .radius(RADII.control),
    );
    ui.set_name(
        btn_new_api_provider,
        "Choose provider for a new session",
    );
    ui.column(composer_quick_row, Style::new().w(Len::Fill(1.0)));
    let btn_race_both = ui.button(
        composer_quick_row,
        ghost_btn("Race Both", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(5.0, 0.0, 5.0, 0.0)
            .radius(RADII.control),
    );
    ui.set_name(btn_race_both, "Send this prompt to both Gemini and Claude in parallel");
    let btn_handoff = ui.button(
        composer_quick_row,
        ghost_btn("Hand off →", f.sans_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(24.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );

    // Primary composer action row (always fits inside narrow 1020px min-width)
    let composer_actions = ui.row(
        composer_card,
        Style::new().w(Len::Fill(1.0)).gap(4.0).cross(Align::Center),
    );
    let btn_attach = ui.button(
        composer_actions,
        ghost_btn("+ Attach", f.sans_med, TEXT_UI, p.body, &p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control),
    );
    let btn_perm_mode = ui.button(
        composer_actions,
        ghost_btn("Ask", f.tab_med, TEXT_SECONDARY, p.muted, &p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control),
    );
    ui.column(composer_actions, Style::new().w(Len::Fill(1.0)));
    let btn_queue = ui.button(
        composer_actions,
        ghost_btn("Queue", f.sans_med, TEXT_UI, p.body, &p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control),
    );
    let btn_send = ui.button(
        composer_actions,
        btn("Send ↵", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(28.0))
            .pad(13.0, 0.0, 13.0, 0.0)
            .radius(RADII.control)
            .fill(p.accent),
    );

    FocusPart {
        view_focus,
        btn_back_to_parent,
        insp_brand_icon,
        insp_model,
        insp_repo_badge,
        insp_status_badge,
        pr_header,
        insp_meta,
        btn_show_diff,
        btn_new_worktree,
        btn_open_terminal,
        btn_header_new_google,
        btn_header_new_anthropic,
        insp_messages_list,
        composer_wrap,
        live_run_strip,
        live_run_dots,
        live_run_label,
        live_run_time,
        live_run_preview,
        btn_stop_run,
        permission_bar,
        permission_label,
        btn_perm_approve,
        btn_perm_deny,
        question_panel,
        queue_tray,
        provider_picker_bar,
        composer_attachments_row,
        insp_target_icon,
        insp_target_label,
        elsewhere,
        run_picker_slot,
        composer,
        btn_attach,
        btn_folder,
        btn_perm_mode,
        btn_queue,
        btn_send,
        btn_handoff,
        btn_race_both,
        btn_new_google,
        btn_new_anthropic,
        btn_new_api_provider,
    }
}
