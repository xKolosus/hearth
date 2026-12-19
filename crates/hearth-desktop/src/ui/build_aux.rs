//! Builder for the collapsible Right Auxiliary Inspector pane in Focus view.

#[allow(unused_imports)]
use super::*;

pub(super) struct AuxPanePart {
    pub aux_divider: Id,
    pub aux_pane: Id,
    pub aux_status_badge: Id,
    pub aux_lifecycle_badge: Id,
    pub aux_turn_val: Id,
    pub aux_active_val: Id,
    pub aux_turns_val: Id,
    pub aux_updated_val: Id,
    pub aux_id_val: Id,
    pub btn_copy_session_id: Id,
    pub btn_copy_markdown: Id,
    pub btn_pin_session: Id,
    pub btn_archive_session: Id,
    pub aux_title_field: Id,
    pub btn_save_title: Id,
    pub aux_notes_field: Id,
    pub btn_save_notes: Id,
    pub aux_tokens_total: Id,
    pub aux_token_bar: Id,
    pub aux_tok_in: Id,
    pub aux_tok_out: Id,
    pub aux_tok_think: Id,
    pub aux_tok_cache: Id,
    pub aux_artifacts_count: Id,
    pub aux_artifacts_grid: Id,
    pub btn_aux_view_gallery: Id,
    pub bg_tasks_divider: Id,
    pub bg_tasks_section: Id,
    pub btn_toggle_bg_tasks: Id,
    pub bg_tasks_header_label: Id,
    pub bg_tasks_list: Id,
    pub aux_lock_badge: Id,
    pub aux_coord_body: Id,
    pub btn_clean_worktree: Id,
    pub btn_aux_open_claims: Id,
}

pub(super) fn build_aux_pane(
    ui: &mut Ui,
    view_focus: Id,
    p: Palette,
    f: crate::theme::Fonts,
    aux_token_state: &Rc<RefCell<TokenUsage>>,
) -> AuxPanePart {
    // Collapsible Right Auxiliary Inspector (276px on p.rail — borderless stacked architectural sections)
    let aux_divider = ui.column(
        view_focus,
        Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line),
    );
    let aux_pane = ui.list(
        view_focus,
        Style::new()
            .w(Len::Px(276.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 4.0, 0.0, 12.0)
            .gap(0.0)
            .fill(p.rail),
    );
    ui.set_name(aux_pane, "Right auxiliary inspector pane");

    // Section 1: Session Telemetry (borderless)
    let aux_card_tel = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(7.0),
    );
    let aux_tel_hdr = ui.row(
        aux_card_tel,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_tel_hdr,
        Label::new("SESSION TELEMETRY", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_lifecycle_badge = ui.text(
        aux_tel_hdr,
        Label::new("STALE", f.sans_semi, 9.5, p.amber),
        Style::new()
            .pad(6.0, 2.0, 6.0, 2.0)
            .radius(RADII.badge)
            .fill(p.amber_bg),
    );
    ui.set_visible(aux_lifecycle_badge, false);
    let aux_status_badge = ui.text(
        aux_tel_hdr,
        Label::new("", f.sans_med, 10.0, p.body),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(RADII.badge)
            .fill(p.surface_alt),
    );
    ui.set_visible(aux_status_badge, false);
    let make_kv = |ui: &mut Ui, parent: Id, k: &str, v: &str| {
        let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(2.0));
        ui.text(col, Label::new(k, f.sans, 10.5, p.muted), Style::new());
        ui.text(col, Label::new(v, f.tab_med, 12.5, p.ink), Style::new())
    };
    let tel_r1 = ui.row(aux_card_tel, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_turn_val = make_kv(ui, tel_r1, "Last turn", "-");
    let aux_active_val = make_kv(ui, tel_r1, "Active time", "-");
    let tel_r2 = ui.row(aux_card_tel, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_turns_val = make_kv(ui, tel_r2, "Turns", "0");
    let aux_updated_val = make_kv(ui, tel_r2, "Updated", "-");

    let aux_id_row = ui.row(
        aux_card_tel,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let aux_id_val = ui.text(
        aux_id_row,
        Label::new("id: -", f.tab, 10.5, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_copy_session_id = ui.button(
        aux_id_row,
        ghost_btn("Copy ID", f.tab_med, 10.0, p.body, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface),
    );
    let btn_copy_markdown = ui.button(
        aux_id_row,
        ghost_btn("Copy MD", f.tab_med, 10.0, p.body, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface),
    );
    ui.set_name(btn_copy_markdown, "Copy session transcript as Markdown");
    let aux_life_row = ui.row(
        aux_card_tel,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let btn_pin_session = ui.button(
        aux_life_row,
        ghost_btn("Pin", f.tab_med, 10.5, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(26.0))
            .radius(RADII.control)
            .fill(p.surface),
    );
    let btn_archive_session = ui.button(
        aux_life_row,
        ghost_btn("Archive", f.tab_med, 10.5, p.muted, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(26.0))
            .radius(RADII.control)
            .fill(p.surface),
    );

    let aux_title_row = ui.row(
        aux_card_tel,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(6.0)
            .cross(Align::Center),
    );
    let aux_title_field = ui.field(
        aux_title_row,
        Field::new("", f.sans, 11.0, p.ink).placeholder("Custom session title…", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .pad(8.0, 5.0, 8.0, 5.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_name(aux_title_field, "Custom session title");
    let btn_save_title = ui.button(
        aux_title_row,
        ghost_btn("Rename", f.tab_med, 10.0, p.ink, &p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt),
    );
    ui.set_name(btn_save_title, "Save custom session title");

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 1B: Session Notes (persisted in SQLite, automatically carried into Handoffs)
    let aux_card_notes = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 11.0)
            .gap(6.0),
    );
    let aux_notes_hdr = ui.row(
        aux_card_notes,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_notes_hdr,
        Label::new("SESSION NOTES", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_save_notes = ui.button(
        aux_notes_hdr,
        ghost_btn("Save Note", f.tab_med, 10.0, p.accent, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.badge)
            .fill(p.ember_soft),
    );
    let aux_notes_field = ui.field(
        aux_card_notes,
        Field::new("", f.sans, 11.0, p.ink)
            .multiline()
            .placeholder("Notes for this session (included in Handoffs)…", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(56.0))
            .pad(9.0, 7.0, 9.0, 7.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 2: Token Breakdown (borderless stacked bar + counts)
    let aux_card_tok = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_tok_hdr = ui.row(
        aux_card_tok,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_tok_hdr,
        Label::new("TOKEN BREAKDOWN", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_tokens_total = ui.text(
        aux_tok_hdr,
        Label::new("0 tok", f.tab_bold, 12.0, p.ink).align(Align::End),
        Style::new(),
    );
    let ts_bar = aux_token_state.clone();
    let aux_token_bar = ui.custom(
        aux_card_tok,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let tok = *ts_bar.borrow();
            draw_token_stacked_bar(c, r, &tok, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(8.0)),
    );
    ui.set_name(aux_token_bar, "Token breakdown stacked bar");
    let make_tok_item = |ui: &mut Ui, parent: Id, dot_color: Color, label: &str| {
        let r = ui.row(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .gap(5.0)
                .cross(Align::Center),
        );
        ui.column(r, Style::new().size(6.0, 6.0).radius(3.0).fill(dot_color));
        ui.text(r, Label::new(label, f.tab, 11.0, p.body), Style::new())
    };
    let tok_r1 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_in = make_tok_item(ui, tok_r1, p.google, "In 0");
    let aux_tok_out = make_tok_item(ui, tok_r1, p.green, "Out 0");
    let tok_r2 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_think = make_tok_item(ui, tok_r2, Color::hex(0x9B8AFB), "Think 0");
    let aux_tok_cache = make_tok_item(ui, tok_r2, p.amber, "Cache 0");

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 3: Session & Repo Artifacts (borderless)
    let aux_card_art = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_art_hdr = ui.row(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_art_hdr,
        Label::new("ARTIFACTS · NANO BANANA", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_artifacts_count = ui.text(
        aux_art_hdr,
        Label::new("0", f.tab, 11.0, p.muted).align(Align::End),
        Style::new(),
    );
    let aux_artifacts_grid = ui.column(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).gap(6.0),
    );
    let btn_aux_view_gallery = ui.button(
        aux_card_art,
        ghost_btn("View all in Gallery", f.sans_med, 11.5, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .radius(RADII.control)
            .fill(p.surface),
    );

    let bg_tasks_divider = ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    ui.set_visible(bg_tasks_divider, false);

    // Section 3B: Background Tasks (collapsible, auto-collapsed when idle, hidden when empty)
    let bg_tasks_section = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 10.0)
            .gap(7.0),
    );
    ui.set_name(bg_tasks_section, "Background tasks section");
    ui.set_visible(bg_tasks_section, false);
    let btn_toggle_bg_tasks = ui.row(
        bg_tasks_section,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(22.0))
            .cross(Align::Center)
            .gap(6.0)
            .clickable(),
    );
    ui.set_name(btn_toggle_bg_tasks, "Toggle background tasks");
    let bg_tasks_header_label = ui.text(
        btn_toggle_bg_tasks,
        Label::new("▸ BACKGROUND TASKS (0)", f.sans_semi, 10.0, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let bg_tasks_list = ui.column(
        bg_tasks_section,
        Style::new().w(Len::Fill(1.0)).gap(5.0),
    );
    ui.set_visible(bg_tasks_list, false);

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 4: Repo Coordination (borderless)
    let aux_card_coord = ui.column(
        aux_pane,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0),
    );
    let aux_coord_hdr = ui.row(
        aux_card_coord,
        Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0),
    );
    ui.text(
        aux_coord_hdr,
        Label::new("REPO COORDINATION", f.sans_semi, 10.0, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let aux_lock_badge = ui.text(
        aux_coord_hdr,
        Label::new("FREE", f.sans_semi, 10.0, p.green),
        Style::new()
            .pad(7.0, 2.0, 7.0, 2.0)
            .radius(RADII.badge)
            .fill(p.green_bg),
    );
    let aux_coord_body = ui.column(
        aux_card_coord,
        Style::new().w(Len::Fill(1.0)).gap(5.0),
    );
    let btn_clean_worktree = ui.button(
        aux_card_coord,
        ghost_btn("Clean Worktree", f.sans_med, 11.5, p.amber, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .radius(RADII.control)
            .fill(p.amber_bg),
    );
    ui.set_name(btn_clean_worktree, "Safely clean up this hearth worktree");
    ui.set_visible(btn_clean_worktree, false);
    let btn_aux_open_claims = ui.button(
        aux_card_coord,
        ghost_btn("Open Claims & Lock", f.sans_med, 11.5, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .radius(RADII.control)
            .fill(p.surface),
    );

    AuxPanePart {
        aux_divider,
        aux_pane,
        aux_status_badge,
        aux_lifecycle_badge,
        aux_turn_val,
        aux_active_val,
        aux_turns_val,
        aux_updated_val,
        aux_id_val,
        btn_copy_session_id,
        btn_copy_markdown,
        btn_pin_session,
        btn_archive_session,
        aux_title_field,
        btn_save_title,
        aux_notes_field,
        btn_save_notes,
        aux_tokens_total,
        aux_token_bar,
        aux_tok_in,
        aux_tok_out,
        aux_tok_think,
        aux_tok_cache,
        aux_artifacts_count,
        aux_artifacts_grid,
        btn_aux_view_gallery,
        bg_tasks_divider,
        bg_tasks_section,
        btn_toggle_bg_tasks,
        bg_tasks_header_label,
        bg_tasks_list,
        aux_lock_badge,
        aux_coord_body,
        btn_clean_worktree,
        btn_aux_open_claims,
    }
}
