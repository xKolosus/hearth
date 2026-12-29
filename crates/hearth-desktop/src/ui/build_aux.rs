//! Builder for the collapsible Right Auxiliary Inspector pane in Focus view.

#[allow(unused_imports)]
use super::*;
use super::team_icons::draw_chevron;

pub(super) struct AuxPanePart {
    pub sections: Vec<AuxSectionIds>,
    pub team_body: Id,
    pub aux_divider: Id,
    pub aux_pane: Id,
    pub aux_list: Id,
    pub pages: pages::PagesIds,
    pub phone_tab: phone_tab::PhoneTabIds,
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
    pub aux_artifacts_docs: Id,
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


/// A section card with its clickable header: a chevron, the title in small caps and (added by the caller) a
/// one-line summary that stays visible while the section is closed.
struct SectionHead {
    card: Id,
    header: Id,
    chevron: Id,
}

fn section_head(
    ui: &mut Ui,
    aux_pane: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    kind: AuxSection,
    open: &Rc<Cell<u8>>,
) -> SectionHead {
    let card = ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).pad(14.0, 4.0, 14.0, 10.0).gap(8.0));
    ui.set_name(card, &format!("{} section", kind.title()));
    let header = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(30.0)).cross(Align::Center).gap(7.0).clickable());
    ui.set_name(header, &format!("Toggle {} section", kind.title()));
    let (open, bit, ink) = (Rc::clone(open), kind.bit(), p.muted.alpha(190));
    let chevron = ui.custom(
        header,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, open.get() & bit != 0, ink)),
        Style::new().size(13.0, 13.0),
    );
    ui.text(header, Label::new(kind.title(), f.sans_semi, TEXT_SECONDARY, p.muted), Style::new());
    SectionHead { card, header, chevron }
}

fn section_summary(ui: &mut Ui, head: &SectionHead, p: &Palette, f: &crate::theme::Fonts, kind: AuxSection, after: Option<Id>) -> (Id, AuxSectionIds) {
    let summary = ui.text(
        head.header,
        Label::new("", f.sans, TEXT_SECONDARY, p.muted.alpha(190)).align(Align::End).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    (summary, AuxSectionIds { kind, card: head.card, header: head.header, chevron: head.chevron, summary, after })
}

pub(super) fn build_aux_pane(
    ui: &mut Ui,
    view_focus: Id,
    p: Palette,
    f: crate::theme::Fonts,
    aux_token_state: &Rc<RefCell<TokenUsage>>,
    aux_open: &Rc<Cell<u8>>,
    phone: &phone_tab::Shown,
) -> AuxPanePart {
    // Collapsible Right Auxiliary Inspector (on p.rail — borderless stacked architectural sections)
    let aux_divider = ui.splitter(view_focus, Split::Vertical, p.line);
    ui.set_name(aux_divider, "Resize the Inspector");
    let aux_side = ui.column(
        view_focus,
        Style::new().w(Len::Px(crate::controller::panels::INSPECTOR.default)).h(Len::Fill(1.0)).fill(p.rail),
    );
    ui.set_name(aux_side, "Right auxiliary inspector pane");
    let (tabs, tab_phone) = pages::build_tabs(ui, aux_side, &p, &f);
    let aux_pane = ui.list(aux_side, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(0.0, 4.0, 0.0, 0.0).gap(0.0));
    ui.set_name(aux_pane, "About this session");
    let pages = pages::build_pages(ui, aux_side, tabs, &p, &f);
    let phone_tab = phone_tab::build_phone(ui, aux_side, tab_phone, phone, &p, &f);

    let mut sections: Vec<AuxSectionIds> = Vec::new();

    // Section 0: Team (filled by refresh_aux_pane, hidden when the session has nobody under it)
    let team_head = section_head(ui, aux_pane, &p, &f, AuxSection::Team, aux_open);
    let team_divider = ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let (_, team_ids) = section_summary(ui, &team_head, &p, &f, AuxSection::Team, Some(team_divider));
    sections.push(team_ids);
    let team_body = ui.column(team_head.card, Style::new().w(Len::Fill(1.0)).gap(4.0));

    // Section 1: Tasks (unified live Anvil slots + AGY/Claude background tasks; hidden when both empty)
    let tasks_head = section_head(ui, aux_pane, &p, &f, AuxSection::Tasks, aux_open);
    let bg_tasks_divider = ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let (bg_tasks_header_label, tasks_ids) =
        section_summary(ui, &tasks_head, &p, &f, AuxSection::Tasks, Some(bg_tasks_divider));
    sections.push(tasks_ids);
    ui.set_text(bg_tasks_header_label, "idle");
    let bg_tasks_section = tasks_head.card;
    let btn_toggle_bg_tasks = tasks_head.header;
    ui.set_name(bg_tasks_section, "Background tasks section");
    ui.set_name(btn_toggle_bg_tasks, "Toggle background tasks");
    ui.set_visible(bg_tasks_section, false);
    ui.set_visible(bg_tasks_divider, false);
    let bg_tasks_list = ui.column(
        bg_tasks_section,
        Style::new().w(Len::Fill(1.0)).gap(5.0),
    );
    ui.set_visible(bg_tasks_list, false);

    // Section 2: Unified Artifacts (conversation image thumbnails, then file rows: local docs/HTML/plans and the
    // session's indexed artifacts)
    let art_head = section_head(ui, aux_pane, &p, &f, AuxSection::Artifacts, aux_open);
    let aux_card_art = art_head.card;
    let (aux_artifacts_count, art_ids) = section_summary(ui, &art_head, &p, &f, AuxSection::Artifacts, None);
    sections.push(art_ids);
    let aux_artifacts_grid = ui.column(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).gap(6.0),
    );
    let aux_artifacts_docs = ui.column(
        aux_card_art,
        Style::new().w(Len::Fill(1.0)).gap(4.0),
    );
    let btn_aux_view_gallery = ui.button(
        aux_card_art,
        ghost_btn("View all in Gallery", f.sans_med, TEXT_UI, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .radius(RADII.control)
            .fill(p.surface),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 3: Session (telemetry)
    let tel_head = section_head(ui, aux_pane, &p, &f, AuxSection::Session, aux_open);
    let aux_card_tel = tel_head.card;
    let aux_lifecycle_badge = pill(ui, tel_head.header, Tone::Amber, "Stale", &p);
    ui.set_visible(aux_lifecycle_badge, false);
    let aux_status_badge = ui.text(
        tel_head.header,
        Label::new("", f.sans_med, TEXT_SECONDARY, p.body),
        Style::new()
            .h(Len::Px(crate::theme::PILL_H))
            .pad(7.0, 0.0, 7.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface_alt),
    );
    ui.set_visible(aux_status_badge, false);
    sections.push(section_summary(ui, &tel_head, &p, &f, AuxSection::Session, None).1);
    let make_kv = |ui: &mut Ui, parent: Id, k: &str, v: &str| {
        let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(2.0));
        ui.text(col, Label::new(k, f.sans, TEXT_SECONDARY, p.muted), Style::new());
        ui.text(col, Label::new(v, f.tab_med, TEXT_SECONDARY, p.ink), Style::new())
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
        Label::new("id: -", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let btn_copy_session_id = ui.button(
        aux_id_row,
        ghost_btn("Copy ID", f.tab_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.badge)
            .fill(p.surface),
    );
    let btn_copy_markdown = ui.button(
        aux_id_row,
        ghost_btn("Copy MD", f.tab_med, TEXT_SECONDARY, p.body, &p),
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
        ghost_btn("Pin", f.tab_med, TEXT_SECONDARY, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(26.0))
            .radius(RADII.control)
            .fill(p.surface),
    );
    let btn_archive_session = ui.button(
        aux_life_row,
        ghost_btn("Archive", f.tab_med, TEXT_SECONDARY, p.muted, &p),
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
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("Custom session title…", p.muted),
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
        ghost_btn("Rename", f.tab_med, TEXT_SECONDARY, p.ink, &p),
        Style::new()
            .h(Len::Px(28.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt),
    );
    ui.set_name(btn_save_title, "Save custom session title");

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 1B: Session Notes (persisted in SQLite, automatically carried into Handoffs)
    let notes_head = section_head(ui, aux_pane, &p, &f, AuxSection::Notes, aux_open);
    let aux_card_notes = notes_head.card;
    sections.push(section_summary(ui, &notes_head, &p, &f, AuxSection::Notes, None).1);
    let aux_notes_field = ui.field(
        aux_card_notes,
        Field::new("", f.sans, TEXT_UI, p.ink)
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
    let btn_save_notes = ui.button(
        aux_card_notes,
        ghost_btn("Save Note", f.tab_med, TEXT_SECONDARY, p.accent, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(24.0))
            .radius(RADII.badge)
            .fill(p.ember_soft),
    );

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 2: Tokens (borderless stacked bar + counts)
    let tok_head = section_head(ui, aux_pane, &p, &f, AuxSection::Tokens, aux_open);
    let aux_card_tok = tok_head.card;
    let (aux_tokens_total, tok_ids) = section_summary(ui, &tok_head, &p, &f, AuxSection::Tokens, None);
    sections.push(tok_ids);
    ui.set_text(aux_tokens_total, "0 tok");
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
        ui.text(r, Label::new(label, f.tab, TEXT_SECONDARY, p.body), Style::new())
    };
    let tok_r1 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_in = make_tok_item(ui, tok_r1, p.google, "In 0");
    let aux_tok_out = make_tok_item(ui, tok_r1, p.green, "Out 0");
    let tok_r2 = ui.row(aux_card_tok, Style::new().w(Len::Fill(1.0)).gap(8.0));
    let aux_tok_think = make_tok_item(ui, tok_r2, Color::hex(0x9B8AFB), "Think 0");
    inspector::show_thinking(ui, aux_tok_think, 0);
    let aux_tok_cache = make_tok_item(ui, tok_r2, p.amber, "Cache 0");

    ui.column(aux_pane, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // Section 6: Coordination (borderless)
    let coord_head = section_head(ui, aux_pane, &p, &f, AuxSection::Coordination, aux_open);
    let aux_card_coord = coord_head.card;
    let (aux_lock_badge, coord_ids) = section_summary(ui, &coord_head, &p, &f, AuxSection::Coordination, None);
    sections.push(coord_ids);
    let aux_coord_body = ui.column(
        aux_card_coord,
        Style::new().w(Len::Fill(1.0)).gap(5.0),
    );
    let btn_clean_worktree = ui.button(
        aux_card_coord,
        ghost_btn("Clean Worktree", f.sans_med, TEXT_UI, p.amber, &p),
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
        ghost_btn("Open Claims & Lock", f.sans_med, TEXT_UI, p.body, &p),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(28.0))
            .radius(RADII.control)
            .fill(p.surface),
    );

    AuxPanePart {
        sections,
        team_body,
        aux_divider,
        aux_pane: aux_side,
        aux_list: aux_pane,
        phone_tab,
        pages,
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
        aux_artifacts_docs,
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
