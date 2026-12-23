#[allow(unused_imports)]
use super::*;

pub(super) struct ShellPart {
    pub min: Id,
    pub max: Id,
    pub close: Id,
    pub workspace_body: Id,
    pub bar_place: Id,
    pub bar_tools: Id,
    pub side: Id,
    pub side_edge: Id,
    pub main_stage: Id,
    pub topbar_breadcrumb: Id,
    pub nav_focus: Id,
    pub nav_fleet: Id,
    pub nav_gallery: Id,
    pub nav_anvil: Id,
    pub nav_claims: Id,
    pub nav_chat: Id,
    pub nav_ind_chat: Id,
    pub nav_charts: Id,
    pub nav_settings: Id,
    pub nav_ind_focus: Id,
    pub nav_ind_fleet: Id,
    pub nav_ind_gallery: Id,
    pub nav_ind_anvil: Id,
    pub nav_ind_claims: Id,
    pub nav_ind_charts: Id,
    pub nav_ind_settings: Id,
    pub btn_toggle_sidebar: Id,
    pub titlebar: super::titlebar::TitlebarIds,
    pub btn_toggle_aux: Id,
    pub search_input: Id,
    pub btn_search_clear: Id,
    pub btn_new_session: Id,
    pub btn_active_only: Id,
    pub btn_show_subagents: Id,
    pub btn_show_archived: Id,
    pub filter_both: Id,
    pub filter_google: Id,
    pub filter_anthropic: Id,
    pub filter_other: Id,
    pub btn_group_repo: Id,
    pub btn_group_inbox: Id,
    pub sidebar_repos_count: Id,
    pub repo_list: Id,
    pub btn_toggle_other_repos: Id,
    pub hidden_ask: Id,
    pub hidden_ask_title: Id,
    pub hidden_ask_text: Id,
    pub btn_hidden_projects: Id,
    pub hidden_projects_text: Id,
    pub sidebar_threads_divider: Id,
    pub sidebar_threads_section: Id,
    pub sidebar_threads_count: Id,
    pub sidebar_threads_list: Id,
    pub aside_sub_strip: Id,
    pub aside_agy_pip: Id,
    pub aside_claude_pip: Id,
    pub btn_aside_settings: Id,
}

pub(super) fn build_shell(ui: &mut Ui, root: Id, p: Palette, f: crate::theme::Fonts) -> ShellPart {
    // -------------------------------------------------------------------------
    // 1. Slim 36px Minimal Top Header Bar (Brand + Drag Spacer + Quiet Telemetry)
    // -------------------------------------------------------------------------
    let bar = ui.row(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(10.0, 0.0, 0.0, 0.0)
            .cross(Align::Center)
            .gap(0.0)
            .fill(p.bar),
    );

    // Brand mark: 20x20 emblem + Hearth wordmark
    let brand_group = ui.row(
        bar,
        Style::new()
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 10.0, 0.0)
            .gap(8.0)
            .cross(Align::Center),
    );
    let ember_icon = ui.custom(
        brand_group,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_hearth_emblem(c, r);
        }),
        Style::new().size(20.0, 20.0),
    );
    ui.set_name(ember_icon, "Hearth emblem");
    ui.text(
        brand_group,
        Label::new("Hearth", f.sans_semi, TEXT_UI, p.ink),
        Style::new(),
    );

    // Subtle 1px x 14px vertical hairline divider + live context breadcrumb (also drags window)
    // The outer row keeps the room when a first start hides what is in it.
    let middle = ui.row(bar, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let bar_place = ui.row(middle, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).cross(Align::Center));
    ui.column(bar_place, Style::new().w(Len::Px(1.0)).h(Len::Px(14.0)).fill(p.line));
    let topbar_breadcrumb = ui.text(
        bar_place,
        Label::new("Workspace", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)).pad(10.0, 0.0, 10.0, 0.0),
    );
    ui.set_name(topbar_breadcrumb, "Titlebar context breadcrumb");

    // Right: the quiet chips (running, Anvil and lock, mail, plans), then the Inspector toggle.
    let bar_tools = ui.row(bar, Style::new().h(Len::Fill(1.0)).cross(Align::Center));
    let titlebar = super::titlebar::build_titlebar_chips(ui, bar_tools, p);
    let btn_toggle_aux = ui.button(
        bar_tools,
        Button {
            label: Label::new("", f.sans, TEXT_SECONDARY, p.body),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: None,
            focusable: true,
        },
        Style::new().size(CONTROL_H, CONTROL_H).radius(RADII.control).main(Align::Center),
    );
    ui.set_name(btn_toggle_aux, "Inspector (Alt+I)");
    let aux_icon_row = ui.row(btn_toggle_aux, Style::new().size(CONTROL_H, CONTROL_H).main(Align::Center).cross(Align::Center));
    for ink in [p.ink, p.muted] {
        ui.custom(
            aux_icon_row,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| super::titlebar::draw_glyph(c, r, super::titlebar::Glyph::Inspector, ink)),
            Style::new().size(16.0, 16.0),
        );
    }
    ui.column(bar, Style::new().w(Len::Px(8.0)));

    // Win32 caption buttons (44x36)
    let min = ui.button(bar, caption_btn(Icon::Minimize, f.sans, &p), Style::new().size(44.0, 36.0));
    let max = ui.button(bar, caption_btn(Icon::Maximize, f.sans, &p), Style::new().size(44.0, 36.0));
    let close = ui.button(
        bar,
        Button {
            hover_fill: p.danger,
            press_fill: p.danger_hover,
            hover_ink: Some(Color::WHITE),
            ..caption_btn(Icon::Close, f.sans, &p)
        },
        Style::new().size(44.0, 36.0),
    );
    ui.column(root, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // -------------------------------------------------------------------------
    // 2. Body: 48px Icon Rail + 248px Sessions Drawer + Main Workspace
    // -------------------------------------------------------------------------
    let body = ui.row(root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));

    let rail = ui.column(
        body,
        Style::new()
            .w(Len::Px(48.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 8.0, 0.0, 8.0)
            .gap(4.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let make_rail_item = |ui: &mut Ui, rail: Id, icon: nav_icons::NavIcon, name: &str| -> (Id, Id) {
        let slot = ui.row(
            rail,
            Style::new()
                .w(Len::Px(48.0))
                .h(Len::Px(36.0))
                .cross(Align::Center)
                .gap(0.0),
        );
        let ind = ui.column(
            slot,
            Style::new()
                .size(2.0, 20.0)
                .radius(1.0)
                .fill(Color::TRANSPARENT),
        );
        ui.column(slot, Style::new().w(Len::Px(4.0)));
        let btn = ui.row(
            slot,
            Style::new()
                .size(36.0, 34.0)
                .main(Align::Center)
                .cross(Align::Center)
                .radius(RADII.control)
                .clickable(),
        );
        ui.set_name(btn, name);
        let active_icon = ui.custom(
            btn,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                nav_icons::draw_nav_icon(c, r, icon, p.ink);
            }),
            Style::new().size(18.0, 18.0),
        );
        ui.set_visible(active_icon, false);
        let _muted_icon = ui.custom(
            btn,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                nav_icons::draw_nav_icon(c, r, icon, p.muted);
            }),
            Style::new().size(18.0, 18.0),
        );
        (btn, ind)
    };
    let (nav_focus, nav_ind_focus) = make_rail_item(ui, rail, nav_icons::NavIcon::Workspace, "Workspace (Ctrl+1)");
    let (nav_fleet, nav_ind_fleet) = make_rail_item(ui, rail, nav_icons::NavIcon::Board, "Board (Ctrl+2)");
    let (nav_gallery, nav_ind_gallery) = make_rail_item(ui, rail, nav_icons::NavIcon::Gallery, "Gallery (Ctrl+3)");
    let (nav_anvil, nav_ind_anvil) = make_rail_item(ui, rail, nav_icons::NavIcon::Anvil, "Anvil, the build queue (Ctrl+8)");
    let (nav_claims, nav_ind_claims) = make_rail_item(ui, rail, nav_icons::NavIcon::Claims, "Claims (Ctrl+4)");
    let (nav_charts, nav_ind_charts) = make_rail_item(ui, rail, nav_icons::NavIcon::Usage, "Usage (Ctrl+5)");
    let (nav_chat, nav_ind_chat) = make_rail_item(ui, rail, nav_icons::NavIcon::Chat, "Agent chat (Ctrl+7)");
    ui.column(rail, Style::new().h(Len::Fill(1.0)));
    let (btn_toggle_sidebar, _) = make_rail_item(
        ui,
        rail,
        nav_icons::NavIcon::ToggleDrawer,
        "Toggle sessions drawer (Ctrl+Shift+B)",
    );
    ui.column(rail, Style::new().size(24.0, 1.0).fill(p.line));
    let (nav_settings, nav_ind_settings) = make_rail_item(ui, rail, nav_icons::NavIcon::Settings, "Settings (Ctrl+,)");

    ui.column(body, Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line));

    let side = ui.column(
        body,
        Style::new()
            .w(Len::Px(crate::controller::panels::SIDEBAR.default))
            .h(Len::Fill(1.0))
            .fill(p.rail),
    );

    // 3A. Compact Search + Provider & Live Filter Header
    let side_top = ui.column(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(11.0, 10.0, 11.0, 9.0)
            .gap(7.0),
    );
    let btn_new_session = ui.row(
        side_top,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(CONTROL_H + 2.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .gap(8.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line)
            .clickable(),
    );
    ui.set_name(btn_new_session, "New session");
    ui.custom(
        btn_new_session,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let (x, y) = ((r.x + r.w / 2.0).round(), (r.y + r.h / 2.0).round());
            c.fill_rect(Rect { x: x - 5.0, y: y - 0.75, w: 10.0, h: 1.5 }, p.accent);
            c.fill_rect(Rect { x: x - 0.75, y: y - 5.0, w: 1.5, h: 10.0 }, p.accent);
        }),
        Style::new().size(12.0, 12.0),
    );
    ui.text(
        btn_new_session,
        Label::new("New session", f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    let key = hearth_core::keymap::key_for(hearth_core::keymap::Command::NewSession, hearth_core::keymap::Scope::Desktop);
    ui.text(btn_new_session, Label::new(&key.map(crate::stop_key::key_hint).unwrap_or_default(), f.sans, TEXT_SECONDARY, p.muted), Style::new());
    let search_row = ui.row(
        side_top,
        Style::new().w(Len::Fill(1.0)).gap(5.0).cross(Align::Center),
    );
    let search_input = ui.field(
        search_row,
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("Search… (Ctrl+F)", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(CONTROL_H))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.set_name(search_input, "Filter sessions");
    let btn_search_clear = ui.button(
        search_row,
        ghost_btn("×", f.sans_semi, TEXT_UI, p.body, &p),
        Style::new()
            .size(CONTROL_H, CONTROL_H)
            .radius(RADII.control)
            .fill(p.surface),
    );
    ui.set_visible(btn_search_clear, false);

    // 3B. Single recessed segmented track for provider filter + borderless ghost filter chips
    let filter_row = ui.row(
        side_top,
        Style::new()
            .w(Len::Fill(1.0))
            .pad_all(2.0)
            .gap(2.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .fill(p.surface),
    );
    let make_filter = |ui: &mut Ui, label: &str, weight: f32| {
        ui.button(
            filter_row,
            ghost_btn(label, f.sans_med, TEXT_UI, p.muted, &p),
            Style::new()
                .w(Len::Fill(weight))
                .h(Len::Px(24.0))
                .radius(5.0),
        )
    };
    let filter_both = make_filter(ui, "All", 0.72);
    let filter_google = make_filter(ui, "Gemini", 1.0);
    let filter_anthropic = make_filter(ui, "Claude", 1.05);
    let filter_other = make_filter(ui, "API", 0.72);

    let toggle_row = ui.row(
        side_top,
        Style::new()
            .w(Len::Fill(1.0))
            .gap(4.0)
            .cross(Align::Center),
    );
    let btn_active_only = ui.button(
        toggle_row,
        ghost_btn("Active", f.tab_med, TEXT_SECONDARY, p.muted, &p),
        Style::new()
            .w(Len::Fill(0.9))
            .h(Len::Px(24.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.badge),
    );
    let btn_show_subagents = ui.button(
        toggle_row,
        ghost_btn("Sub", f.tab_med, TEXT_SECONDARY, p.muted, &p),
        Style::new()
            .w(Len::Fill(0.85))
            .h(Len::Px(24.0))
            .pad(4.0, 0.0, 4.0, 0.0)
            .radius(RADII.badge),
    );
    let btn_show_archived = ui.button(
        toggle_row,
        ghost_btn("Archived", f.tab_med, TEXT_SECONDARY, p.muted, &p),
        Style::new()
            .w(Len::Fill(1.25))
            .h(Len::Px(24.0))
            .pad(4.0, 0.0, 4.0, 0.0)
            .radius(RADII.badge),
    );

    ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    // 3C. Unified scrollable workspace tree / inbox section
    let side_mid = ui.column(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(8.0, 8.0, 2.0, 6.0)
            .gap(0.0),
    );

    // Keep legacy repo containers alive (hidden) so all existing Ids fields remain valid
    let repos_section = ui.column(
        side_mid,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(0.0))
            .gap(0.0),
    );
    let repos_hdr = ui.row(
        repos_section,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(4.0, 0.0, 12.0, 2.0)
            .cross(Align::Center),
    );
    ui.text(
        repos_hdr,
        Label::new("REPOSITORIES", f.sans_semi, TEXT_HEADER, p.muted),
        Style::new().w(Len::Fill(1.0)),
    );
    let sidebar_repos_count = ui.text(
        repos_hdr,
        Label::new("0", f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
        Style::new(),
    );
    let repo_list = ui.list(
        repos_section,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(0.0))
            .gap(2.0),
    );
    ui.set_name(repo_list, "Repositories");
    ui.set_visible(repos_section, false);

    // Unified sidebar divider (kept hidden so sidebar_threads_section fills 100% of side_mid)
    let sidebar_threads_divider = ui.column(
        side_mid,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(0.0)).fill(p.line),
    );
    ui.set_visible(sidebar_threads_divider, false);

    // 3D. Unified Workspace / Inbox Tree (100% of side_mid height, visible across all views)
    let sidebar_threads_section = ui.column(
        side_mid,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .gap(6.0),
    );
    let threads_hdr = ui.row(
        sidebar_threads_section,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(2.0, 0.0, 8.0, 2.0)
            .gap(6.0)
            .cross(Align::Center),
    );
    // Compact segmented grouping toggle: Repos | Inbox
    let group_track = ui.row(
        threads_hdr,
        Style::new()
            .pad_all(2.0)
            .gap(2.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .fill(p.surface),
    );
    let btn_group_repo = ui.button(
        group_track,
        ghost_btn("Repos", f.sans_med, TEXT_SECONDARY, p.ink, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(5.0)
            .fill(p.surface_alt),
    );
    ui.set_name(btn_group_repo, "Group by repo");
    let btn_group_inbox = ui.button(
        group_track,
        ghost_btn("Inbox", f.sans_med, TEXT_SECONDARY, p.muted, &p),
        Style::new()
            .h(Len::Px(22.0))
            .pad(9.0, 0.0, 9.0, 0.0)
            .radius(5.0),
    );
    ui.set_name(btn_group_inbox, "Group as inbox");
    ui.column(threads_hdr, Style::new().w(Len::Fill(1.0)));
    let sidebar_threads_count = ui.text(
        threads_hdr,
        Label::new("0", f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
        Style::new(),
    );
    // A question from a hidden project: nobody would see it otherwise.
    let hidden_ask = ui.button(
        sidebar_threads_section,
        ghost_btn("", f.sans, TEXT_UI, p.amber, &p),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(46.0)).pad(10.0, 0.0, 10.0, 0.0).radius(RADII.control).fill(p.amber_bg),
    );
    let ask_col = ui.column(hidden_ask, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(2.0).main(Align::Center));
    let hidden_ask_title = ui.text(ask_col, Label::new("", f.sans_med, TEXT_UI, p.amber).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    let hidden_ask_text = ui.text(ask_col, Label::new("", f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    ui.set_visible(hidden_ask, false);
    let sidebar_threads_list = ui.list(
        sidebar_threads_section,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0)
            .gap(1.0),
    );
    ui.set_name(sidebar_threads_list, "Workspaces and sessions");
    let btn_toggle_other_repos = ui.button(
        sidebar_threads_section,
        Button {
            label: Label::new("Show Scratch / Other", f.sans_med, TEXT_SECONDARY, p.muted).align(Align::Start),
            icon: None,
            hover_fill: p.surface_alt,
            press_fill: p.selection,
            hover_ink: Some(p.body),
            focusable: true,
        },
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(24.0))
            .pad(8.0, 0.0, 10.0, 0.0)
            .radius(RADII.control),
    );
    ui.set_visible(btn_toggle_other_repos, false);
    let btn_hidden_projects = ui.button(
        sidebar_threads_section,
        ghost_btn("", f.sans, TEXT_SECONDARY, p.muted, &p),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(24.0)).pad(8.0, 0.0, 10.0, 0.0).radius(RADII.control),
    );
    let hidden_row = ui.row(btn_hidden_projects, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(8.0).cross(Align::Center));
    let hidden_projects_text = ui.text(hidden_row, Label::new("", f.sans_med, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End), Style::new().w(Len::Fill(1.0)));
    ui.text(hidden_row, Label::new("Choose\u{2026}", f.sans_med, TEXT_SECONDARY, p.body), Style::new());
    ui.set_visible(btn_hidden_projects, false);

    // 3F. Pinned Aside Footer Bar (fixed at bottom of aside rail)
    ui.column(side, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let aside_footer = ui.row(
        side,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(38.0))
            .pad(8.0, 0.0, 8.0, 0.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let aside_sub_strip = ui.row(
        aside_footer,
        Style::new()
            .h(Len::Px(26.0))
            .pad(4.0, 0.0, 4.0, 0.0)
            .gap(6.0)
            .cross(Align::Center)
            .radius(RADII.control)
            .clickable(),
    );
    ui.set_name(aside_sub_strip, "Subscriptions status strip");
    ui.custom(
        aside_sub_strip,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(13.0, 13.0),
    );
    let aside_agy_pip = ui.column(
        aside_sub_strip,
        Style::new().size(6.0, 6.0).radius(1.0).fill(p.amber),
    );
    ui.text(
        aside_sub_strip,
        Label::new("agy", f.sans, TEXT_SECONDARY, p.body),
        Style::new(),
    );
    ui.column(
        aside_sub_strip,
        Style::new().w(Len::Px(1.0)).h(Len::Px(12.0)).fill(p.line),
    );
    ui.custom(
        aside_sub_strip,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(13.0, 13.0),
    );
    let aside_claude_pip = ui.column(
        aside_sub_strip,
        Style::new().size(6.0, 6.0).radius(1.0).fill(p.amber),
    );
    ui.text(
        aside_sub_strip,
        Label::new("Claude", f.sans, TEXT_SECONDARY, p.body),
        Style::new(),
    );
    ui.column(aside_footer, Style::new().w(Len::Fill(1.0)));
    let btn_aside_settings = ui.button(
        aside_footer,
        Button {
            label: Label::new("Settings", f.sans_med, TEXT_SECONDARY, p.muted).align(Align::Center),
            icon: None,
            hover_fill: p.surface_hover,
            press_fill: p.selection,
            hover_ink: Some(p.ink),
            focusable: true,
        },
        Style::new()
            .h(Len::Px(26.0))
            .pad(6.0, 0.0, 6.0, 0.0)
            .radius(RADII.control),
    );

    let side_edge = ui.splitter(body, Split::Vertical, p.line);
    ui.set_name(side_edge, "Resize the sessions sidebar");

    let main_stage = ui.column(
        body,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(p.bg),
    );

    ShellPart {
        min,
        max,
        close,
        workspace_body: body,
        bar_place,
        bar_tools,
        side,
        side_edge,
        main_stage,
        topbar_breadcrumb,
        nav_focus,
        nav_fleet,
        nav_gallery,
        nav_anvil,
        nav_claims,
        nav_chat,
        nav_ind_chat,
        nav_charts,
        nav_settings,
        nav_ind_focus,
        nav_ind_fleet,
        nav_ind_gallery,
        nav_ind_anvil,
        nav_ind_claims,
        nav_ind_charts,
        nav_ind_settings,
        btn_toggle_sidebar,
        titlebar,
        btn_toggle_aux,
        search_input,
        btn_search_clear,
        btn_new_session,
        btn_active_only,
        btn_show_subagents,
        btn_show_archived,
        filter_both,
        filter_google,
        filter_anthropic,
        filter_other,
        btn_group_repo,
        btn_group_inbox,
        sidebar_repos_count,
        repo_list,
        btn_toggle_other_repos,
        hidden_ask,
        hidden_ask_title,
        hidden_ask_text,
        btn_hidden_projects,
        hidden_projects_text,
        sidebar_threads_divider,
        sidebar_threads_section,
        sidebar_threads_count,
        sidebar_threads_list,
        aside_sub_strip,
        aside_agy_pip,
        aside_claude_pip,
        btn_aside_settings,
    }
}
