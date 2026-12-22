#[allow(unused_imports)]
use super::*;

pub(super) struct ViewsPart {
    pub view_fleet: Id,
    pub view_claims: Id,
    pub view_gallery: Id,
    pub view_charts: Id,
    pub col_google: Id,
    pub col_google_count: Id,
    pub list_google: Id,
    pub col_divider: Id,
    pub col_anthropic: Id,
    pub col_anthropic_count: Id,
    pub list_anthropic: Id,
    pub col_divider_other: Id,
    pub col_other: Id,
    pub col_other_count: Id,
    pub list_other: Id,
    pub claims_overlap_banner: Id,
    pub claims_overlap_text: Id,
    pub claim_repo_field: Id,
    pub claim_area_field: Id,
    pub claim_provider_choice: Id,
    pub claim_purpose_field: Id,
    pub btn_add_claim: Id,
    pub claims_count: Id,
    pub claims_list: Id,
    pub lock_status_badge: Id,
    pub lock_detail_text: Id,
    pub lock_jobs_list: Id,
    pub lock_jobs_scroll: Id,
    pub lock_repo_field: Id,
    pub lock_cmd_field: Id,
    pub btn_acquire_lock: Id,
    pub btn_release_lock: Id,
    pub gallery_repo_choice: Id,
    pub gallery_count: Id,
    pub gallery_list: Id,
    pub chart_tokens_by_repo: Id,
    pub chart_sessions_by_provider: Id,
    pub quota_gauges_canvas: Id,
    pub other_plans: Id,
    pub quota_freshness_label: Id,
}

pub(super) fn build_secondary_views(
    ui: &mut Ui,
    main_stage: Id,
    p: Palette,
    f: crate::theme::Fonts,
    chart_data: &Rc<RefCell<ChartData>>,
    pickers: &mut Pickers,
) -> ViewsPart {
    // -------------------------------------------------------------------------
    // 4B. Fleet View (Orca-style Full-Height Split Google vs Anthropic Board)
    // -------------------------------------------------------------------------
    let view_fleet = ui.row(
        main_stage,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_visible(view_fleet, false);

    // Google column (100% vertical height!)
    let col_google = ui.column(view_fleet, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let col_g_head = ui.row(
        col_google,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .gap(8.0)
            .fill(p.rail),
    );
    let col_g_logo = ui.custom(
        col_g_head,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_antigravity_logo(c, r);
        }),
        Style::new().size(16.0, 16.0),
    );
    ui.set_name(col_g_logo, "Google Antigravity logo");
    // Neutral lane title: the provider's hue stays in its mark.
    ui.text(col_g_head, Label::new("Antigravity", f.sans_semi, TEXT_UI, p.ink), Style::new());
    let col_google_count = ui.text(
        col_g_head,
        Label::new("0", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(col_google, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list_google = ui.list(
        col_google,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 0.0, 0.0)
            .gap(0.0),
    );
    ui.set_name(list_google, "Google Antigravity sessions");

    let col_divider = ui.column(
        view_fleet,
        Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line),
    );

    // Anthropic column (100% vertical height!)
    let col_anthropic = ui.column(view_fleet, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    let col_a_head = ui.row(
        col_anthropic,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .gap(8.0)
            .fill(p.rail),
    );
    let col_a_burst = ui.custom(
        col_a_head,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_claude_logo(c, r);
        }),
        Style::new().size(16.0, 16.0),
    );
    ui.set_name(col_a_burst, "Claude logo");
    // Neutral lane title: the provider's hue stays in its mark.
    ui.text(col_a_head, Label::new("Claude", f.sans_semi, TEXT_UI, p.ink), Style::new());
    let col_anthropic_count = ui.text(
        col_a_head,
        Label::new("0", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(col_anthropic, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list_anthropic = ui.list(
        col_anthropic,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 0.0, 0.0)
            .gap(0.0),
    );
    ui.set_name(list_anthropic, "Anthropic Claude sessions");

    let col_divider_other = ui.column(
        view_fleet,
        Style::new().w(Len::Px(1.0)).h(Len::Fill(1.0)).fill(p.line),
    );
    ui.set_visible(col_divider_other, false);

    // Third column: OpenCode & API-key providers (shown automatically when sessions exist or API filter active)
    let col_other = ui.column(view_fleet, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
    ui.set_visible(col_other, false);
    let col_o_head = ui.row(
        col_other,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(36.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .cross(Align::Center)
            .gap(8.0)
            .fill(p.rail),
    );
    let col_o_logo = ui.custom(
        col_o_head,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            draw_provider_logo(c, r, Provider::OpenCode);
        }),
        Style::new().size(16.0, 16.0),
    );
    ui.set_name(col_o_logo, "OpenCode and API logo");
    // Neutral lane title: the provider's hue stays in its mark.
    ui.text(col_o_head, Label::new("OpenCode and API", f.sans_semi, TEXT_UI, p.ink), Style::new());
    let col_other_count = ui.text(
        col_o_head,
        Label::new("0", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(col_other, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let list_other = ui.list(
        col_other,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(0.0, 0.0, 0.0, 0.0)
            .gap(0.0),
    );
    ui.set_name(list_other, "OpenCode and API sessions");

    // -------------------------------------------------------------------------
    // 4C. Claims & Global Build Lock View
    // -------------------------------------------------------------------------
    let view_claims = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 18.0, 14.0)
            .gap(12.0),
    );
    ui.set_visible(view_claims, false);

    let claims_overlap_banner = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(12.0, 10.0, 12.0, 10.0)
            .gap(4.0)
            .radius(RADII.control)
            .fill(p.red_bg)
            .border(1.0, p.red),
    );
    ui.text(
        claims_overlap_banner,
        Label::new("Two claims cover the same files", f.sans_semi, TEXT_UI, p.red),
        Style::new(),
    );
    let claims_overlap_text = ui.paragraph(
        claims_overlap_banner,
        Paragraph::new("", f.sans, TEXT_UI, p.ink).leading(leading(f.sans, LINE_UI)),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.set_visible(claims_overlap_banner, false);

    // Inline Add Claim form
    let claim_form_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 10.0, 14.0, 12.0)
            .gap(8.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    ui.text(
        claim_form_card,
        Label::new("Claim an Area (Coordinate multi-provider agent work)", f.sans_semi, TEXT_UI, p.ink),
        Style::new(),
    );
    let cf_row = ui.row(
        claim_form_card,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::End),
    );
    let make_form_field = |ui: &mut Ui, parent: Id, title: &str, ph: &str, w: Len| {
        let c = ui.column(parent, Style::new().w(w).gap(4.0));
        ui.text(c, Label::new(title, f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
        ui.field(
            c,
            Field::new("", f.sans, TEXT_UI, p.ink).placeholder(ph, p.muted),
            Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(CONTROL_H))
                .pad(8.0, 0.0, 8.0, 0.0)
                .radius(RADII.control)
                .fill(p.bg)
                .border(1.0, p.line),
        )
    };
    let claim_repo_field = make_form_field(ui, cf_row, "Repo", "e.g. my-app", Len::Px(140.0));
    let claim_area_field = make_form_field(ui, cf_row, "Area / Path", "e.g. crates/world/src", Len::Fill(1.2));
    let prov_col = ui.column(cf_row, Style::new().w(Len::Px(170.0)).gap(4.0));
    ui.text(prov_col, Label::new("Provider", f.sans_med, TEXT_SECONDARY, p.muted), Style::new());
    let claim_provider_items = Provider::ALL.iter().map(|pr| PickItem::new(provider_display_name(*pr))).collect();
    let claim_provider_choice = pickers.add(ui, prov_col, claim_provider_items, 0, Len::Fill(1.0), "Claim provider");
    let claim_purpose_field = make_form_field(ui, cf_row, "Purpose", "What is being edited?", Len::Fill(1.5));
    let btn_add_claim = ui.button(
        cf_row,
        btn("Add Claim", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(CONTROL_H))
            .pad(14.0, 0.0, 14.0, 0.0)
            .radius(RADII.control)
            .fill(p.accent),
    );

    // Active Claims table
    let claims_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(14.0, 10.0, 0.0, 10.0)
            .gap(6.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let clear = crate::theme::SCROLL_CLEARANCE;
    let claims_hdr = ui.row(claims_card, Style::new().w(Len::Fill(1.0)).pad(0.0, 0.0, clear, 0.0).cross(Align::Center));
    ui.text(
        claims_hdr,
        Label::new("Claimed areas", f.sans_semi, TEXT_UI, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let claims_count = ui.text(
        claims_hdr,
        Label::new("0 active", f.tab, TEXT_SECONDARY, p.muted),
        Style::new(),
    );
    let tbl_hdr = ui.row(
        claims_card,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(24.0))
            .pad(6.0, 0.0, 6.0 + clear, 0.0)
            .gap(10.0)
            .cross(Align::Center),
    );
    ui.text(tbl_hdr, Label::new("ID", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(96.0)));
    ui.text(tbl_hdr, Label::new("Repo", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(120.0)));
    ui.text(tbl_hdr, Label::new("Area", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.2)));
    ui.text(tbl_hdr, Label::new("Provider", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(92.0)));
    ui.text(tbl_hdr, Label::new("Purpose", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Fill(1.4)));
    ui.text(tbl_hdr, Label::new("Age", f.sans_med, TEXT_SECONDARY, p.muted).align(Align::End), Style::new().w(Len::Px(72.0)));
    ui.text(tbl_hdr, Label::new("", f.sans_med, TEXT_SECONDARY, p.muted), Style::new().w(Len::Px(76.0)));
    let under_hdr = ui.row(claims_card, Style::new().w(Len::Fill(1.0)).pad(0.0, 0.0, clear, 0.0));
    ui.column(under_hdr, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));

    let claims_list = ui.list(
        claims_card,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(0.0, 0.0, clear, 0.0).gap(4.0),
    );
    ui.set_name(claims_list, "Active area claims");

    // Global Build Lock control panel
    let lock_card = ui.column(
        view_claims,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(14.0, 12.0, 14.0, 12.0)
            .gap(8.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let lock_hdr = ui.row(lock_card, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(10.0));
    ui.text(
        lock_hdr,
        Label::new("Build queue and lock", f.sans_semi, TEXT_UI, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let lock_status_badge = pill(ui, lock_hdr, Tone::Green, "Free", &p);
    let lock_detail_text = ui.text(
        lock_card,
        Label::new("No build lock held — builds can proceed.", f.sans, TEXT_UI, p.body),
        Style::new().w(Len::Fill(1.0)),
    );
    let lock_jobs_list = ui.column(lock_card, Style::new().w(Len::Fill(1.0)).gap(5.0));
    ui.set_name(lock_jobs_list, "Jobs that run or wait");
    ui.set_visible(lock_jobs_list, false);
    // A longer queue scrolls in a list of its own, so it never pushes the claims off the page.
    let lock_jobs_scroll = ui.list(
        lock_card,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(250.0)).pad(0.0, 0.0, clear, 0.0).gap(5.0),
    );
    ui.set_name(lock_jobs_scroll, "Jobs that run or wait");
    ui.set_visible(lock_jobs_scroll, false);
    let lock_controls = ui.row(
        lock_card,
        Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::Center),
    );
    let lock_repo_field = ui.field(
        lock_controls,
        Field::new("", f.sans, TEXT_UI, p.ink).placeholder("repo (e.g. my-app)", p.muted),
        Style::new()
            .w(Len::Px(160.0))
            .h(Len::Px(CONTROL_H))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let lock_cmd_field = ui.field(
        lock_controls,
        Field::new("cargo test", f.sans, TEXT_UI, p.ink).placeholder("command", p.muted),
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(CONTROL_H))
            .pad(8.0, 0.0, 8.0, 0.0)
            .radius(RADII.control)
            .fill(p.bg)
            .border(1.0, p.line),
    );
    let btn_acquire_lock = ui.button(
        lock_controls,
        btn("Acquire Manual Lock", f.sans_semi, TEXT_UI, p.amber, p.surface_hover),
        Style::new()
            .h(Len::Px(CONTROL_H))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(RADII.control)
            .fill(p.amber_bg)
            .border(1.0, p.amber.alpha(120)),
    );
    let btn_release_lock = ui.button(
        lock_controls,
        btn("Release Lock", f.sans_semi, TEXT_UI, p.red, p.surface_hover),
        Style::new()
            .h(Len::Px(CONTROL_H))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(RADII.control)
            .fill(p.red_bg)
            .border(1.0, p.red.alpha(120)),
    );

    // -------------------------------------------------------------------------
    // 4D. Gallery View (Nano Banana / Generated PNGs)
    // -------------------------------------------------------------------------
    let view_gallery = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 4.0, 0.0)
            .gap(12.0),
    );
    ui.set_visible(view_gallery, false);

    let gal_hdr = ui.row(view_gallery, Style::new().w(Len::Fill(1.0)).pad(0.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0).cross(Align::Center).gap(12.0));
    ui.text(
        gal_hdr,
        Label::new("Gallery", f.sans_semi, TEXT_TITLE, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let every = PickItem::plain(&["All workspaces"]);
    let gallery_repo_choice = pickers.add(ui, gal_hdr, every, 0, Len::Px(220.0), "Gallery workspace");
    let gallery_count = ui.text(
        gal_hdr,
        Label::new("0 images", f.tab, TEXT_SECONDARY, p.muted),
        Style::new(),
    );
    let gallery_list = ui.list(
        view_gallery,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).pad(0.0, 0.0, crate::theme::SCROLL_CLEARANCE, 0.0).gap(12.0),
    );
    ui.set_name(gallery_list, "Generated image gallery");

    // -------------------------------------------------------------------------
    // 4E. Usage Charts View (Color-Coded BarCharts + Visual Quota Gauges)
    // -------------------------------------------------------------------------
    let view_charts = ui.column(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(18.0, 14.0, 18.0, 14.0)
            .gap(14.0),
    );
    ui.set_visible(view_charts, false);

    let charts_top = ui.row(
        view_charts,
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)).gap(14.0),
    );

    // Chart 1: Tokens by Repo
    let card_ch1 = ui.column(
        charts_top,
        Style::new()
            .w(Len::Fill(1.3))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let ch1_hdr = ui.row(card_ch1, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0));
    ui.text(
        ch1_hdr,
        Label::new("Tokens by Repository", f.sans_semi, TEXT_UI, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.column(ch1_hdr, Style::new().size(8.0, 8.0).radius(RADII.control).fill(p.google));
    ui.text(ch1_hdr, Label::new("Google", f.sans, TEXT_SECONDARY, p.muted), Style::new());
    ui.column(ch1_hdr, Style::new().size(8.0, 8.0).radius(RADII.control).fill(p.anthropic));
    ui.text(ch1_hdr, Label::new("Claude", f.sans, TEXT_SECONDARY, p.muted), Style::new());
    ui.column(ch1_hdr, Style::new().size(8.0, 8.0).radius(RADII.control).fill(p.opencode));
    ui.text(ch1_hdr, Label::new("API/OC", f.sans, TEXT_HEADER, p.muted), Style::new());
    let cd1 = chart_data.clone();
    let th1 = theme_for(&p);
    let chart_tokens_by_repo = ui.custom(
        card_ch1,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd1.borrow();
            if d.repo_tokens.is_empty() {
                let run = text::shape(th1.font, TEXT_UI, "No repository token usage recorded yet.");
                c.draw_text(&run, r.x + 12.0 * crate::theme::zoom(), r.y + 28.0 * crate::theme::zoom(), th1.muted);
                return;
            }
            draw_colored_bar_chart(
                c,
                r,
                &d.repo_labels,
                &d.repo_tokens,
                &d.repo_value_labels,
                &d.repo_colors,
                |v| format_tokens(v.max(0.0).round() as u64),
                &th1,
            );
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(chart_tokens_by_repo, "Tokens by repository bar chart");

    // Chart 2: All-7-Providers Activity & Token Breakdown
    let card_ch2 = ui.column(
        charts_top,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let ch2_hdr = ui.row(card_ch2, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(8.0));
    ui.text(
        ch2_hdr,
        Label::new("All Providers · Activity & Tokens", f.sans_semi, TEXT_UI, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.text(ch2_hdr, Label::new(&format!("{} providers", Provider::ALL.len()), f.tab, TEXT_SECONDARY, p.muted), Style::new());
    let cd2 = chart_data.clone();
    let chart_sessions_by_provider = ui.custom(
        card_ch2,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd2.borrow();
            draw_provider_breakdown(c, r, &d.provider_rows, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(chart_sessions_by_provider, "All providers activity and token breakdown");

    // Bottom card: what is left with each provider, the two subscriptions in columns and the others in rows.
    let card_gauges = ui.column(
        view_charts,
        Style::new()
            .w(Len::Fill(1.0))
            .pad(16.0, 12.0, 16.0, 12.0)
            .gap(8.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let gauges_hdr = ui.row(
        card_gauges,
        Style::new()
            .w(Len::Fill(1.0))
            .cross(Align::Center)
            .gap(8.0),
    );
    ui.text(
        gauges_hdr,
        Label::new("What Is Left With Each Provider", f.sans_semi, TEXT_UI, p.ink),
        Style::new().w(Len::Fill(1.0)),
    );
    let quota_freshness_label = ui.text(
        gauges_hdr,
        Label::new("Checking freshness…", f.tab, TEXT_SECONDARY, p.muted).align(Align::End),
        Style::new(),
    );
    let cd3 = chart_data.clone();
    let quota_gauges_canvas = ui.custom(
        card_gauges,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let d = cd3.borrow();
            draw_quota_gauges(c, r, &d.quota, d.now, &p);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(210.0)),
    );
    ui.set_name(quota_gauges_canvas, "Google Antigravity and Anthropic Claude quota gauges");
    let other_plans = ui.column(card_gauges, Style::new().w(Len::Fill(1.0)));
    ui.set_name(other_plans, "Other providers' quota");
    ui.set_visible(other_plans, false);

    ViewsPart {
        view_fleet,
        view_claims,
        view_gallery,
        view_charts,
        col_google,
        col_google_count,
        list_google,
        col_divider,
        col_anthropic,
        col_anthropic_count,
        list_anthropic,
        col_divider_other,
        col_other,
        col_other_count,
        list_other,
        claims_overlap_banner,
        claims_overlap_text,
        claim_repo_field,
        claim_area_field,
        claim_provider_choice,
        claim_purpose_field,
        btn_add_claim,
        claims_count,
        claims_list,
        lock_status_badge,
        lock_detail_text,
        lock_jobs_list,
        lock_jobs_scroll,
        lock_repo_field,
        lock_cmd_field,
        btn_acquire_lock,
        btn_release_lock,
        gallery_repo_choice,
        gallery_count,
        gallery_list,
        chart_tokens_by_repo,
        chart_sessions_by_provider,
        quota_gauges_canvas,
        other_plans,
        quota_freshness_label,
    }
}
