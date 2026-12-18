#[allow(unused_imports)]
use super::*;

pub(super) struct FocusPart {
    pub view_focus: Id,
    pub insp_brand_icon: Id,
    pub insp_model: Id,
    pub insp_repo_badge: Id,
    pub insp_status_badge: Id,
    pub pr_header: PrHeader,
    pub insp_meta: Id,
    pub btn_show_diff: Id,
    pub btn_open_terminal: Id,
    pub btn_header_new_google: Id,
    pub btn_header_new_anthropic: Id,
    pub insp_messages_list: Id,
    pub live_run_strip: Id,
    pub live_run_dots: Id,
    pub live_run_label: Id,
    pub live_run_preview: Id,
    pub btn_stop_run: Id,
    pub permission_bar: Id,
    pub permission_label: Id,
    pub btn_perm_approve: Id,
    pub btn_perm_deny: Id,
    pub question_panel: Id,
    pub queue_tray: Id,
    pub composer_attachments_row: Id,
    pub insp_target_icon: Id,
    pub insp_target_label: Id,
    pub run_picker_slot: Id,
    pub composer: Id,
    pub btn_attach: Id,
    pub btn_perm_mode: Id,
    pub btn_queue: Id,
    pub btn_send: Id,
    pub btn_handoff: Id,
    pub btn_new_google: Id,
    pub btn_new_anthropic: Id,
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

    // Crisp Conversation Header (52px, calm obsidian)
    let focus_header = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(52.0))
            .pad(20.0, 6.0, 18.0, 6.0)
            .gap(3.0)
            .main(Align::Center)
            .fill(p.bg),
    );
    let hdr_row = ui.row(
        focus_header,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0),
    );
    let ips_head = insp_provider_state.clone();
    let insp_brand_icon = ui.custom(
        hdr_row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_head.get() {
            Some(Provider::Google) => draw_gemini_spark(c, r),
            Some(Provider::Anthropic) => draw_claude_burst(c, r),
            None => draw_hearth_emblem(c, r, &p),
        }),
        Style::new().size(18.0, 18.0),
    );
    ui.set_name(insp_brand_icon, "Focus header brand icon");
    let insp_model = ui.text(
        hdr_row,
        Label::new("Select a session", f.sans_semi, 13.5, p.ink),
        Style::new(),
    );
    let insp_repo_badge = ui.text(
        hdr_row,
        Label::new("no repo", f.sans_med, 11.5, p.body),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let insp_status_badge = ui.text(
        hdr_row,
        Label::new("IDLE", f.sans_semi, 10.5, p.muted),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(2.0)
            .fill(p.idle_bg),
    );
    let pr_header = crate::pr_badge::build_header(ui, hdr_row, &p);
    ui.column(hdr_row, Style::new().w(Len::Fill(1.0)));
    let btn_show_diff = ui.button(
        hdr_row,
        btn(&crate::diff_key::button_label(), f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    ui.set_name(btn_show_diff, "Show this session's changes");
    let btn_open_terminal = ui.button(
        hdr_row,
        btn("Open in Term", f.sans_med, 11.5, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_header_new_google = ui.button(
        hdr_row,
        btn("New Google", f.sans_med, 11.5, p.google, p.google_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.google_soft),
    );
    let btn_header_new_anthropic = ui.button(
        hdr_row,
        btn("New Claude", f.sans_med, 11.5, p.anthropic, p.anthropic_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.anthropic_soft),
    );

    let insp_meta = ui.text(
        focus_header,
        Label::new(
            "Select a thread from the sidebar or switch to Fleet (Ctrl+2) to browse all sessions.",
            f.tab,
            11.5,
            p.muted,
        ),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(focus_center, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Full-Height Scrollable Message Feed (borderless calm obsidian stream)
    let insp_messages_list = ui.list(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(20.0, 14.0, 20.0, 14.0)
            .gap(8.0)
            .fill(p.bg),
    );
    ui.set_name(insp_messages_list, "Conversation feed");

    // Quiet Elevated Composer + Persistent Live Ember Pulse + Questions + Permissions + Queue
    let composer_wrap = ui.column(
        focus_center,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(20.0, 6.0, 20.0, 12.0)
            .gap(6.0)
            .fill(p.bg),
    );

    // 1. Sleek Hearth Ember Pulse indicator (replaces old loud orange box; updates in-place with zero list rebuild!)
    let live_run_strip = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 7.0, 12.0, 7.0)
            .gap(4.0)
            .radius(2.0)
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
        Label::new("Forging reply…", f.sans_med, 11.5, p.ink).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_stop_run = ui.button(
        live_run_top,
        btn(&crate::stop_key::stop_button_label(), f.sans_semi, 11.0, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(22.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .border(1.0, p.red.alpha(140)),
    );
    ui.set_name(btn_stop_run, "Stop this session's run");
    let live_run_preview = ui.text(
        live_run_strip,
        Label::new("", f.tab, 11.0, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.set_visible(live_run_preview, false);
    ui.set_visible(live_run_strip, false);

    // 2. Quick Permission Approval Bar (shown when an agent is Waiting for action approval)
    let permission_bar = ui.row(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 7.0, 12.0, 7.0)
            .gap(8.0)
            .cross(Align::Center)
            .radius(2.0)
            .fill(p.amber_bg)
            .border(1.0, p.amber.alpha(140)),
    );
    let permission_label = ui.text(
        permission_bar,
        Label::new("Agent is waiting for permission to continue.", f.sans_med, 11.5, p.ink)
            .ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_perm_approve = ui.button(
        permission_bar,
        btn("Approve & Continue", f.sans_semi, 11.0, p.green, p.surface_hover),
        Style::new()
            .h(Len::Px(24.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.green_bg)
            .border(1.0, p.green.alpha(140)),
    );
    let btn_perm_deny = ui.button(
        permission_bar,
        btn("Deny", f.sans_med, 11.0, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(24.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(2.0)
            .fill(p.red_bg)
            .border(1.0, p.red.alpha(140)),
    );
    ui.set_visible(permission_bar, false);

    // 3. Interactive Multi-Question Panel (populated when agent invokes ask_question / AskUserQuestion)
    let question_panel = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 9.0, 12.0, 9.0)
            .gap(8.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.accent.alpha(150)),
    );
    ui.set_visible(question_panel, false);

    // 4. First-Class Queued Messages Tray (works for both Antigravity & Claude; edit / send now / cancel)
    let queue_tray = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(10.0, 7.0, 10.0, 7.0)
            .gap(5.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_visible(queue_tray, false);

    let composer_card = ui.column(
        composer_wrap,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 9.0, 12.0, 9.0)
            .gap(6.0)
            .radius(2.0)
            .fill(p.surface)
            .border(1.0, p.line),
    );

    let insp_target_pill = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(20.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let ips_target = insp_provider_state.clone();
    let insp_target_icon = ui.custom(
        insp_target_pill,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| match ips_target.get() {
            Some(Provider::Google) => draw_gemini_spark(c, r),
            Some(Provider::Anthropic) => draw_claude_burst(c, r),
            None => draw_hearth_emblem(c, r, &p),
        }),
        Style::new().size(14.0, 14.0),
    );
    ui.set_name(insp_target_icon, "Composer target brand icon");
    let insp_target_label = ui.text(
        insp_target_pill,
        Label::new("Starting new session", f.sans_med, 11.5, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    // Model, effort and plan mode for the target session: run_picker.rs fills this row.
    let run_picker_slot = ui.row(insp_target_pill, Style::new().gap(6.0).cross(Align::Center));

    // Attached images / files chip strip (shown when attachments are present)
    let composer_attachments_row = ui.row(
        composer_card,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    ui.set_visible(composer_attachments_row, false);

    let mut composer_field = Field::new("", f.sans, 13.0, p.ink)
        .multiline()
        .placeholder(
            "Message this session, attach files, or queue follow-ups… (Enter to send · Shift+Enter newline)",
            p.muted,
        );
    composer_field.focus_ring = false;
    let composer = ui.field(
        composer_card,
        composer_field,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(56.0))
            .pad(2.0, 2.0, 2.0, 2.0),
    );
    ui.set_name(composer, "Prompt composer");

    let composer_actions = ui.row(
        composer_card,
        Style::new().w(Len::Fill(1.0)).gap(6.0).cross(Align::Center),
    );
    let btn_attach = ui.button(
        composer_actions,
        btn("+ Attach", f.sans_med, 11.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_perm_mode = ui.button(
        composer_actions,
        btn("Perm: Ask", f.tab_med, 10.5, p.muted, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_new_google = ui.button(
        composer_actions,
        btn("+ Gemini", f.sans_med, 11.0, p.google, p.google_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.google_soft),
    );
    let btn_new_anthropic = ui.button(
        composer_actions,
        btn("+ Claude", f.sans_med, 11.0, p.anthropic, p.anthropic_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.anthropic_soft),
    );
    ui.column(composer_actions, Style::new().w(Len::Fill(1.0)));
    let btn_handoff = ui.button(
        composer_actions,
        btn("Handoff · Ctrl+H", f.sans_semi, 11.0, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_queue = ui.button(
        composer_actions,
        btn("Queue", f.sans_med, 11.0, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(2.0)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_send = ui.button(
        composer_actions,
        btn("Send ↵", f.sans_semi, 11.5, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(13.0, 0.0, 13.0, 0.0)
            .radius(2.0)
            .fill(p.accent),
    );

    FocusPart {
        view_focus,
        insp_brand_icon,
        insp_model,
        insp_repo_badge,
        insp_status_badge,
        pr_header,
        insp_meta,
        btn_show_diff,
        btn_open_terminal,
        btn_header_new_google,
        btn_header_new_anthropic,
        insp_messages_list,
        live_run_strip,
        live_run_dots,
        live_run_label,
        live_run_preview,
        btn_stop_run,
        permission_bar,
        permission_label,
        btn_perm_approve,
        btn_perm_deny,
        question_panel,
        queue_tray,
        composer_attachments_row,
        insp_target_icon,
        insp_target_label,
        run_picker_slot,
        composer,
        btn_attach,
        btn_perm_mode,
        btn_queue,
        btn_send,
        btn_handoff,
        btn_new_google,
        btn_new_anthropic,
    }
}
