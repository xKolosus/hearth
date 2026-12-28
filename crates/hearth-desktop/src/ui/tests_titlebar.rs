//! The titlebar's chips and popovers: the plans popover holds its content at every zoom, and the running chip
//! replaces the old triage strip.

use super::tests_fixtures::*;
use super::titlebar::{build_plans_popover, plan_views, quiet_plans, PlanView, PopAction, WindowRow, PLANS_POP_W};
use super::*;
use crate::theme::{set_zoom, zoom};
use crate::zoom::ZoomPass;
use chrono::Duration;
use hearth_core::ProviderQuotaSummary;
use hyperpane::widgets::UiEvent;

/// Six plans, two windows each, with names far longer than any provider's.
fn six_plans() -> Vec<PlanView> {
    let names = [
        "Antigravity · a.very.long.work.account.name@example-company.com",
        "Claude Max 20x · personal-account-with-a-long-name",
        "OpenCode Go · team subscription with an unusually long title",
        "OpenRouter · pay-as-you-go credits for the research group",
        "Mistral · La Plateforme production workspace key",
        "Groq · developer tier, shared with the evaluation bench",
    ];
    let provs = [
        Provider::Google,
        Provider::Anthropic,
        Provider::OpenCode,
        Provider::OpenRouter,
        Provider::Mistral,
        Provider::Groq,
    ];
    provs
        .iter()
        .zip(names)
        .enumerate()
        .map(|(i, (&provider, name))| {
            let f = 0.05 + 0.17 * i as f64;
            PlanView {
                provider,
                name: name.to_string(),
                vendor: Some("A vendor whose name also runs long".to_string()),
                summary: ProviderQuotaSummary {
                    label: format!("5h {}% left", (f * 100.0).round()),
                    is_blocked: false,
                    is_estimate: i == 1,
                    remaining_fraction: Some(f),
                    window: Some("5h".into()),
                },
                floor: 15,
                windows: vec![
                    WindowRow {
                        resets_at: None,
                        waits: false,
                        over: false,
                        label: "Gemini Pro and Flash · five-hour rolling window".into(),
                        fraction: f,
                        estimate: i == 1,
                        reset: "in 4h 59m".into(),
                    },
                    WindowRow {
                        resets_at: None,
                        waits: false,
                        over: false,
                        label: "Week".into(),
                        fraction: 1.0 - f,
                        estimate: false,
                        reset: "in 6d 23h 59m".into(),
                    },
                ],
                read_at: None,
            }
        })
        .collect()
}

fn descendants(ui: &Ui, id: Id, out: &mut Vec<Id>) {
    for &c in &ui.nodes[id].children {
        if ui.nodes[c].visible {
            out.push(c);
            descendants(ui, c, out);
        }
    }
}

fn inside(inner: Rect, outer: Rect, horizontal_only: bool) -> bool {
    const SLACK: f32 = 0.75;
    let h = inner.x >= outer.x - SLACK && inner.right() <= outer.right() + SLACK;
    let v = inner.y >= outer.y - SLACK && inner.bottom() <= outer.bottom() + SLACK;
    h && (horizontal_only || v)
}

/// Lays out the plans popover in a `w` × `h` window (100% units) at zoom `z`, under a titlebar chip at the
/// window's right edge, as `toggle_titlebar_popover` places it. Returns the ui, the overlay and its body.
fn lay_out_plans(z: f32, w: f32, h: f32, plans: &[PlanView]) -> (Ui, Id, Id) {
    set_zoom(z);
    hyperpane::text::set_text_scale(z);
    let mut ui = Ui::new(theme_for(&DARK));
    ui.size = (w * z, h * z);
    let mut pass = ZoomPass::default();
    // The plans chip's right edge sits 180 px (100% units) left of the window's, its bottom on the 36 px bar's.
    let (chip_right, chip_bottom) = ((w - 180.0) * z, 30.0 * z);
    let top = chip_bottom + 4.0 * z;
    let left = (chip_right - PLANS_POP_W * z).max(4.0 * z);
    let max_h = (ui.size.1 - top) / z - 8.0;
    let (overlay, _) = build_plans_popover(&mut ui, (left, top), max_h, plans, &DARK);
    ui.open(overlay);
    pass.sync(&mut ui);
    ui.layout();
    let body = ui.nodes[overlay].children.iter().copied().find(|&c| ui.name(c) == Some("Plans")).expect("body");
    (ui, overlay, body)
}

fn reset_zoom() {
    set_zoom(1.0);
    hyperpane::text::set_text_scale(1.0);
}

#[test]
fn the_plans_popover_holds_six_long_plans_at_every_zoom() {
    let plans = six_plans();
    for z in [0.8, 1.0, 1.5] {
        // The minimum width at that zoom (fit_zoom keeps 1020 × 640 in 100% units), tall enough to show all.
        let (ui, overlay, _) = lay_out_plans(z, 1020.0, 900.0, &plans);
        let pop = ui.nodes[overlay].rect;
        let win = Rect::new(0.0, 0.0, ui.size.0, ui.size.1);
        assert!(inside(pop, win, false), "{z}: popover {pop:?} leaves the window {win:?}");
        assert!((pop.w - PLANS_POP_W * zoom()).abs() < 1.0, "{z}: popover is {} wide", pop.w);
        let mut all = Vec::new();
        descendants(&ui, overlay, &mut all);
        assert!(all.len() > 6 * 12, "{z}: the six plans were built ({} nodes)", all.len());
        for id in all {
            let r = ui.nodes[id].rect;
            assert!(
                inside(r, pop, false),
                "{z}: {:?} ({:?}) at {r:?} reaches outside the popover {pop:?}",
                ui.name(id),
                ui.nodes[id].text(),
            );
        }
    }
    reset_zoom();
}

#[test]
fn a_short_window_scrolls_the_plans_inside_the_popover() {
    let plans = six_plans();
    for z in [0.8, 1.0, 1.5] {
        let (ui, overlay, body) = lay_out_plans(z, 1020.0, 640.0, &plans);
        let pop = ui.nodes[overlay].rect;
        let win = Rect::new(0.0, 0.0, ui.size.0, ui.size.1);
        assert!(inside(pop, win, false), "{z}: popover {pop:?} leaves the window {win:?}");
        let list = ui.nodes[body].rect;
        assert!(inside(list, pop, false), "{z}: the plans list {list:?} leaves the popover {pop:?}");
        let mut all = Vec::new();
        descendants(&ui, overlay, &mut all);
        for id in all {
            let r = ui.nodes[id].rect;
            // Rows scrolled out of the list are clipped by it: they only have to stay inside sideways.
            assert!(
                inside(r, pop, true),
                "{z}: {:?} ({:?}) at {r:?} reaches outside the popover {pop:?}",
                ui.name(id),
                ui.nodes[id].text(),
            );
        }
    }
    reset_zoom();
}

/// Quota readings for six providers, as agy and the API probes report them.
pub(crate) fn six_provider_quota() -> Vec<QuotaBucket> {
    let now = Utc::now();
    let mut out = Vec::new();
    for (i, prov) in [
        Provider::Google,
        Provider::Anthropic,
        Provider::OpenCode,
        Provider::OpenRouter,
        Provider::Mistral,
        Provider::Groq,
    ]
    .into_iter()
    .enumerate()
    {
        for (w, frac) in [("5h", 0.9 - 0.15 * i as f64), ("weekly", 0.95 - 0.1 * i as f64)] {
            out.push(QuotaBucket {
                provider: prov,
                group: String::new(),
                id: format!("{}-{w}", prov.short_tag()),
                name: format!("{w} limit"),
                window: w.into(),
                remaining_fraction: frac,
                reset_time: Some(now + Duration::minutes(90 + 60 * i as i64)),
                description: None,
            });
        }
    }
    out
}

#[test]
fn the_plans_chip_shows_the_three_tightest_and_opens_the_plans() {
    let mut snap = multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1020.0, 640.0);
    ui.layout();

    // The tightest window of each plan, tightest plan first: Groq's 5h at 15%.
    let texts: Vec<String> = ids.titlebar.slots.iter().map(|s| ui.nodes[s.text].text().to_string()).collect();
    assert_eq!(texts, ["15%", "30%", "45%"]);
    assert!(ui.nodes[ids.titlebar.plans_more].visible);
    assert_eq!(ui.nodes[ids.titlebar.plans_more].text(), "+3");
    assert!(!ui.nodes[ids.titlebar.plans_empty].visible);

    let plans = state.plans(Utc::now());
    assert_eq!(plans.len(), 6);
    assert_eq!(plans[0].provider, Provider::Groq);
    assert_eq!(plans[0].windows[0].label, "5h");
    assert_eq!(plans[0].windows[1].label, "Week");
    assert_eq!(plans[0].state().0, "Reported");

    let chip = ids.titlebar.plans_chip;
    assert_eq!(state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip)), TitlebarOutcome::Consumed);
    assert_eq!(ids.titlebar.open_kind(), Some(TitlebarPopKind::Plans));
    let overlay = ids.titlebar.open_overlay().unwrap();
    assert!(ui.is_open(overlay));
    ui.layout();
    let pop = ui.nodes[overlay].rect;
    assert!(inside(pop, Rect::new(0.0, 0.0, 1020.0, 640.0), false), "{pop:?}");

    // Refresh keeps it open and asks the app for a probe; Usage closes it and opens the view.
    let actions = ids.titlebar.open_actions();
    let refresh = actions.iter().find(|(_, a)| *a == PopAction::RefreshQuota).unwrap().0;
    assert_eq!(state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(refresh)), TitlebarOutcome::RefreshQuota);
    assert_eq!(ids.titlebar.open_kind(), Some(TitlebarPopKind::Plans));
    let usage = actions.iter().find(|(_, a)| *a == PopAction::OpenUsage).unwrap().0;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(usage));
    assert_eq!(ids.titlebar.open_kind(), None);
    assert!(!ui.is_open(overlay));
    assert_eq!(state.view, ViewMode::Charts);

    // The chip again opens it, and a second click (or Escape's Closed) closes it.
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    let overlay = ids.titlebar.open_overlay().unwrap();
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Closed(overlay));
    assert_eq!(ids.titlebar.open_kind(), None);
}

#[test]
fn a_provider_without_a_number_says_why() {
    let mut plans = six_plans();
    plans.truncate(2);
    plans.extend(quiet_plans(vec![(Provider::OpenRouter, "No limit, $3.20 this month".into()), (Provider::GoogleApi, "Google doesn't publish it".into())]));
    let (ui, overlay, _) = lay_out_plans(1.0, 1020.0, 900.0, &plans);
    let mut all = Vec::new();
    descendants(&ui, overlay, &mut all);
    let texts: Vec<&str> = all.iter().map(|&id| ui.nodes[id].text()).collect();
    for expected in ["OpenRouter", "No limit, $3.20 this month", "AI Studio", "Google doesn't publish it", "No number"] {
        assert!(texts.contains(&expected), "{expected}: {texts:?}");
    }
    let pop = ui.nodes[overlay].rect;
    assert!(all.iter().all(|&id| inside(ui.nodes[id].rect, pop, false)));
    reset_zoom();
}

#[test]
fn every_plan_says_what_is_used_as_soon_as_it_is_asked_for() {
    fn texts(ui: &Ui, id: hyperpane::widgets::Id, out: &mut Vec<String>) {
        out.push(ui.nodes[id].text().to_string());
        ui.nodes[id].children.iter().for_each(|&c| texts(ui, c, out));
    }
    let mut snap = super::tests_fixtures::multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (mut ui, ids, mut state) = build(snap);
    let shown = |ui: &mut Ui, state: &mut RelayUiState| {
        state.refresh_charts_view(ui, &ids);
        state.refresh_titlebar_chips(ui, &ids);
        let mut rows = Vec::new();
        texts(ui, ids.other_plans, &mut rows);
        let chips: Vec<_> = ids.titlebar.slots.iter().map(|s| ui.nodes[s.text].text().to_string()).collect();
        (ui.nodes[ids.quota_title].text().to_string(), rows, chips)
    };
    let left = shown(&mut ui, &mut state);
    crate::theme::set_shows_used(true);
    let used = shown(&mut ui, &mut state);
    crate::theme::set_shows_used(false);
    let words = |rows: &[String], word: &str| rows.iter().filter(|t| t.ends_with(word)).count();
    assert_eq!((left.0.as_str(), used.0.as_str()), ("What is left with each provider", "What is used with each provider"));
    // The same readings as before, and yet the rows are new.
    assert_eq!((words(&left.1, "% left"), words(&left.1, "% used")), (8, 0), "{:?}", left.1);
    assert_eq!((words(&used.1, "% left"), words(&used.1, "% used")), (0, 8), "{:?}", used.1);
    let n = |t: &String| t.trim_matches(['~', '%']).parse::<u32>().unwrap();
    assert!(left.2.iter().zip(&used.2).all(|(l, u)| n(l) + n(u) == 100), "{:?} {:?}", left.2, used.2);
    assert_eq!(shown(&mut ui, &mut state), left, "and back");
}

#[test]
fn the_usage_view_has_a_row_for_every_other_provider() {
    let mut snap = super::tests_fixtures::multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (mut ui, ids, mut state) = build(snap);
    state.refresh_charts_view(&mut ui, &ids);
    let rows = |ui: &Ui| -> Vec<String> {
        ui.nodes[ids.other_plans].children.iter().filter_map(|&c| ui.name(c)).map(str::to_string).collect()
    };
    assert!(ui.nodes[ids.other_plans].visible);
    let shown = rows(&ui);
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(shown.contains(&"Groq".to_string()) && !shown.contains(&"Claude".to_string()), "{shown:?}");
    // The same readings build nothing anew; none at all hides the rows.
    let before = ui.nodes[ids.other_plans].children.clone();
    state.refresh_charts_view(&mut ui, &ids);
    assert_eq!(ui.nodes[ids.other_plans].children, before);
    state.snapshot.quota.clear();
    state.refresh_charts_view(&mut ui, &ids);
    assert!(!ui.nodes[ids.other_plans].visible);
}

/// With no model known.
fn counting(buckets: &[QuotaBucket]) -> Vec<QuotaBucket> {
    hearth_core::counting_windows(buckets, |_| None, Utc::now())
}

#[test]
fn a_limit_that_started_over_shows_no_old_number() {
    let mut buckets = six_provider_quota();
    for b in buckets.iter_mut().filter(|b| b.provider == Provider::Google) {
        (b.remaining_fraction, b.reset_time) = (0.0, Some(Utc::now() - Duration::hours(1)));
    }
    let plans = plan_views(&buckets, &counting(&buckets), &hearth_core::route::RouteConfig::default(), Utc::now());
    let agy = plans.iter().find(|p| p.provider == Provider::Google).unwrap();
    assert_eq!((agy.summary.short_label().as_str(), agy.state().0), ("--", "No number"));
    assert!(agy.windows.iter().all(|w| w.over && !w.waits && w.reset == "reset since"));
    let (ui, overlay, _) = lay_out_plans(1.0, 1420.0, 860.0, std::slice::from_ref(agy));
    let mut all = Vec::new();
    descendants(&ui, overlay, &mut all);
    assert!(!all.iter().any(|&id| ui.nodes[id].text().contains('%')));
    reset_zoom();
}

#[test]
fn an_assistant_that_was_turned_off_shows_no_plan() {
    let mut snap = multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (_ui, _ids, mut state) = build(snap);
    assert!(state.plans(Utc::now()).iter().any(|p| p.provider == Provider::Google));
    state.config.google.enabled = false;
    assert!(!state.plans(Utc::now()).iter().any(|p| p.provider == Provider::Google));
}

#[test]
fn a_new_reading_is_drawn_though_nothing_else_changed() {
    let mut snap = multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (mut ui, mut ids, mut state) = build(snap.clone());
    state.switch_view(&mut ui, &mut ids, ViewMode::Charts);
    let groq = |state: &RelayUiState| state.chart_data.borrow().other_plans.iter().find(|p| p.provider == Provider::Groq).unwrap().summary.short_label();
    let before = groq(&state);
    for b in snap.quota.iter_mut().filter(|b| b.provider == Provider::Groq) {
        b.remaining_fraction = 0.02;
    }
    state.apply_snapshot(&mut ui, &mut ids, snap);
    assert_ne!(groq(&state), before);
    assert_eq!(groq(&state), "2%");
}

#[test]
fn a_plan_below_its_route_floor_reads_red_and_says_so() {
    let mut buckets = six_provider_quota();
    for b in &mut buckets {
        if b.provider == Provider::Google && b.window == "weekly" {
            b.remaining_fraction = 0.04;
        }
    }
    let plans = plan_views(&buckets, &counting(&buckets), &hearth_core::route::RouteConfig::default(), Utc::now());
    let agy = plans.iter().find(|p| p.provider == Provider::Google).unwrap();
    assert_eq!(agy.summary.short_label(), "4%");
    assert_eq!(agy.state().0, "Almost out");
    assert_eq!(plans[0].provider, Provider::Google, "the tightest plan leads");
}

#[test]
fn a_plan_with_a_limit_for_each_family_shows_the_one_that_still_works() {
    let mut buckets = six_provider_quota();
    let mut agy: Vec<QuotaBucket> = buckets.iter().filter(|b| b.provider == Provider::Google).cloned().collect();
    buckets.retain(|b| b.provider != Provider::Google);
    let mut spent = agy.clone();
    for b in &mut agy {
        (b.group, b.remaining_fraction) = ("Gemini Models".into(), 0.95);
    }
    for b in &mut spent {
        (b.group, b.remaining_fraction) = ("Claude & GPT Models".into(), 0.0);
    }
    let shown = |buckets: &[QuotaBucket]| {
        let plans = plan_views(buckets, &counting(buckets), &hearth_core::route::RouteConfig::default(), Utc::now());
        let agy = plans.iter().find(|p| p.provider == Provider::Google).unwrap();
        (agy.summary.short_label(), agy.windows.len())
    };
    let both: Vec<QuotaBucket> = [buckets.clone(), agy.clone(), spent.clone()].concat();
    assert_eq!(shown(&both), ("95%".into(), agy.len() + spent.len()), "Gemini goes on working; the pop-up lists both");
    for b in &mut agy {
        b.remaining_fraction = 0.0;
    }
    assert_eq!(shown(&[buckets, agy, spent].concat()).0, "0%", "nothing works");
}

#[test]
fn a_window_behind_a_spent_week_waits_in_the_pop_up_too() {
    let mut buckets = six_provider_quota();
    for b in buckets.iter_mut().filter(|b| b.provider == Provider::Google) {
        b.remaining_fraction = if b.window == "weekly" { 0.0 } else { 1.0 };
    }
    let plans = plan_views(&buckets, &counting(&buckets), &hearth_core::route::RouteConfig::default(), Utc::now());
    let agy = plans.iter().find(|p| p.provider == Provider::Google).unwrap();
    assert!(agy.windows.iter().any(|w| w.waits), "100% that can't be used");
    assert!(agy.windows.iter().all(|w| w.waits == (w.fraction == 1.0)));
    let (ui, overlay, _) = lay_out_plans(1.0, 1420.0, 860.0, &plans);
    let mut all = Vec::new();
    descendants(&ui, overlay, &mut all);
    let texts: Vec<&str> = all.iter().map(|&id| ui.nodes[id].text()).collect();
    assert!(texts.contains(&"Waiting") && texts.contains(&"0% left") && !texts.contains(&"100% left"));
    reset_zoom();
}

#[test]
fn with_no_quota_the_plans_chip_says_quota_and_the_popover_says_why() {
    let mut snap = multi_repo_snapshot();
    snap.quota.clear();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1020.0, 640.0);
    ui.layout();
    assert!(ids.titlebar.slots.iter().all(|s| !ui.nodes[s.row].visible));
    assert!(ui.nodes[ids.titlebar.plans_empty].visible);
    assert!(!ui.nodes[ids.titlebar.plans_more].visible);
    let chip = ids.titlebar.plans_chip;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    let overlay = ids.titlebar.open_overlay().unwrap();
    ui.layout();
    let mut all = Vec::new();
    descendants(&ui, overlay, &mut all);
    assert!(all.iter().any(|&id| ui.nodes[id].text() == "No quota reading yet."));
}

#[test]
fn the_running_chip_counts_live_sessions_and_opens_them() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let chip = ids.titlebar.running_chip;
    assert!(ui.nodes[chip].visible);
    assert_eq!(ui.nodes[ids.titlebar.running_text].text(), "2 running");

    state.set_repo_filter(&mut ui, &mut ids, Some("lore".into()));
    state.switch_view(&mut ui, &mut ids, ViewMode::Gallery);
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    assert_eq!(ids.titlebar.open_kind(), Some(TitlebarPopKind::Running));
    let rows = ids.titlebar.open_actions();
    assert_eq!(rows.len(), 2);
    let row = rows
        .iter()
        .find(|(_, a)| *a == PopAction::OpenSession("claude-parrots-0003".into()))
        .expect("the live Claude session is listed")
        .0;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(row));
    assert_eq!(ids.titlebar.open_kind(), None);
    assert_eq!(state.selected_session_id.as_deref(), Some("claude-parrots-0003"));
    assert_eq!(state.view, ViewMode::Focus);
    assert!(state.selected_repo.is_none(), "opening a session leaves the repo filter");

    // A failure counts for a day, and an older one no longer.
    let mut failed = multi_repo_snapshot();
    let at = failed.all_sessions.iter().position(|s| !s.is_subagent && !s.status.is_active()).unwrap();
    failed.all_sessions[at].status = SessionStatus::Error("step failed".into());
    failed.all_sessions[at].updated_at = Some(Utc::now() - chrono::Duration::hours(2));
    state.apply_snapshot(&mut ui, &mut ids, failed.clone());
    assert_eq!(ui.nodes[ids.titlebar.running_text].text(), "2 running · 1 error");
    let listed: Vec<bool> = state.running_sessions().iter().map(|s| s.status.is_active()).collect();
    assert_eq!(listed, [true, true, false], "what runs now comes before what failed");
    failed.all_sessions[at].updated_at = Some(Utc::now() - chrono::Duration::hours(30));
    state.apply_snapshot(&mut ui, &mut ids, failed);
    assert_eq!(ui.nodes[ids.titlebar.running_text].text(), "2 running");

    // Nothing running: the chip goes away.
    let mut calm = multi_repo_snapshot();
    for s in &mut calm.all_sessions {
        s.status = SessionStatus::Idle;
    }
    state.apply_snapshot(&mut ui, &mut ids, calm);
    assert!(!ui.nodes[chip].visible);
}

#[test]
fn a_view_switch_closes_the_open_popover() {
    let (mut ui, mut ids, mut state) = build(multi_repo_snapshot());
    ui.size = (1420.0, 860.0);
    ui.layout();
    let chip = ids.titlebar.running_chip;
    state.handle_titlebar_event(&mut ui, &mut ids, &UiEvent::Clicked(chip));
    let overlay = ids.titlebar.open_overlay().unwrap();
    state.switch_view(&mut ui, &mut ids, ViewMode::Claims);
    assert!(!ui.is_open(overlay));
    assert_eq!(ids.titlebar.open_kind(), None);
}

#[test]
fn a_real_click_on_the_plans_chip_opens_the_popover_and_a_second_one_closes_it() {
    let mut snap = multi_repo_snapshot();
    snap.quota = six_provider_quota();
    let (mut ui, mut ids, mut state) = build(snap);
    ui.size = (1420.0, 860.0);
    ui.layout();
    let chip = ids.titlebar.plans_chip;
    let r = ui.nodes[chip].rect;
    // The mark, the middle and the arrow at the end: all of it is the button, and none of it drags the window.
    for x in [r.x + 4.0, r.x + r.w / 2.0, r.right() - 4.0] {
        assert_eq!(ui.interactive_at(x, r.y + r.h / 2.0), Some(chip));
        for open in [true, false] {
            let (cx, cy) = (x, r.y + r.h / 2.0);
            ui.mouse_down(cx, cy, false, false);
            let up = ui.mouse_up(cx, cy);
            let events: Vec<UiEvent> = ui.take_events().into_iter().chain(up).collect();
            for ev in events {
                state.handle_titlebar_event(&mut ui, &mut ids, &ev);
            }
            ui.layout();
            assert_eq!(ids.titlebar.open_kind().is_some(), open, "x {x}");
        }
    }
}
