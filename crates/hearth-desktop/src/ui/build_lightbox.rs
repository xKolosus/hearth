#[allow(unused_imports)]
use super::*;

pub(super) struct LightboxPart {
    pub status_banner: Id,
    pub lightbox_view: Id,
    pub lightbox_title: Id,
    pub lightbox_counter: Id,
    pub lightbox_canvas: Id,
    pub btn_lightbox_prev: Id,
    pub btn_lightbox_next: Id,
    pub btn_lightbox_open: Id,
    pub btn_lightbox_close: Id,
}

pub(super) fn build_footer_and_lightbox(ui: &mut Ui, root: Id, main_stage: Id, p: Palette, f: crate::theme::Fonts, lightbox: &Rc<RefCell<LightboxData>>) -> LightboxPart {
    // Subtle 22px bottom status micro-line (toast + sync status, zero top header clutter)
    ui.column(main_stage, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let status_footer = ui.row(
        main_stage,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(22.0))
            .pad(14.0, 0.0, 14.0, 0.0)
            .gap(12.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let status_banner = ui.text(
        status_footer,
        Label::new("Live · Scanning…", f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
    ui.text(
        status_footer,
        Label::new(
            "Ctrl+K Palette · Ctrl+1–8 Views · Ctrl+B Inspector · Ctrl+F Search · d Diff",
            f.tab,
            TEXT_SECONDARY,
            p.muted.alpha(145),
        )
        .align(Align::End)
        .ellipsis(Ellipsis::End),
        // Shares the line with the status text, so neither pushes the other out on a narrow window.
        Style::new().w(Len::Fill(1.4)),
    );

    // Full-Detail Image Lightbox View (sibling of workspace_body; covers workspace cleanly on image click)
    let lightbox_view = ui.column(
        root,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Fill(1.0))
            .fill(Color::hex(0x06070A)),
    );
    let lb_hdr = ui.row(
        lightbox_view,
        Style::new()
            .w(Len::Fill(1.0))
            .h(Len::Px(42.0))
            .pad(16.0, 0.0, 16.0, 0.0)
            .gap(10.0)
            .cross(Align::Center)
            .fill(p.bar),
    );
    let lightbox_title = ui.text(
        lb_hdr,
        Label::new("Image preview", f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::Middle),
        Style::new().w(Len::Fill(1.0)),
    );
    let lightbox_counter = ui.text(
        lb_hdr,
        Label::new("1 / 1", f.tab_med, TEXT_SECONDARY, p.muted),
        Style::new(),
    );
    let btn_lightbox_prev = ui.button(
        lb_hdr,
        btn("← Prev", f.sans_med, TEXT_UI, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_lightbox_next = ui.button(
        lb_hdr,
        btn("Next →", f.sans_med, TEXT_UI, p.ink, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface_alt)
            .border(1.0, p.line),
    );
    let btn_lightbox_open = ui.button(
        lb_hdr,
        btn("Open File", f.sans_med, TEXT_UI, p.body, p.surface_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(10.0, 0.0, 10.0, 0.0)
            .radius(RADII.control)
            .fill(p.surface)
            .border(1.0, p.line),
    );
    let btn_lightbox_close = ui.button(
        lb_hdr,
        btn("Close · Esc", f.sans_semi, TEXT_UI, p.on_accent, p.accent_hover),
        Style::new()
            .h(Len::Px(26.0))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(RADII.control)
            .fill(p.accent),
    );
    ui.column(lightbox_view, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    let lb_data_ref = lightbox.clone();
    let lightbox_canvas = ui.custom(
        lightbox_view,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            c.fill_rect(r, Color::hex(0x06070A));
            let d = lb_data_ref.borrow();
            if let Some(img) = &d.decoded {
                let pad = 20.0;
                let avail_w = (r.w - pad * 2.0).max(1.0);
                let avail_h = (r.h - pad * 2.0).max(1.0);
                let s = (avail_w / img.width.max(1) as f32)
                    .min(avail_h / img.height.max(1) as f32)
                    .min(2.0);
                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                let dest = Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h);
                c.draw_image(img, dest);
                c.stroke_round_rect(dest, 2.0, p.line, 1.0);
            } else {
                let msg = if d.loading {
                    "Loading full-resolution image…"
                } else {
                    "Unable to decode image preview."
                };
                let run = text::shape(f.sans, TEXT_UI, msg);
                c.draw_text(
                    &run,
                    r.x + (r.w - run.width) / 2.0,
                    r.y + r.h / 2.0,
                    p.muted,
                );
            }
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)),
    );
    ui.set_name(lightbox_canvas, "Full-detail image canvas");
    ui.set_visible(lightbox_view, false);

    // Keyboard shortcuts
    ui.add_shortcut("F5", ShortcutTarget::Action(ACTION_REFRESH));
    ui.add_shortcut("Ctrl+1", ShortcutTarget::Action(ACTION_VIEW_FOCUS));
    ui.add_shortcut("Ctrl+2", ShortcutTarget::Action(ACTION_VIEW_FLEET));
    ui.add_shortcut("Ctrl+3", ShortcutTarget::Action(ACTION_VIEW_GALLERY));
    ui.add_shortcut("Ctrl+4", ShortcutTarget::Action(ACTION_VIEW_CLAIMS));
    ui.add_shortcut("Ctrl+5", ShortcutTarget::Action(ACTION_VIEW_CHARTS));
    ui.add_shortcut("Ctrl+6", ShortcutTarget::Action(ACTION_VIEW_SETTINGS));
    ui.add_shortcut("Ctrl+,", ShortcutTarget::Action(ACTION_VIEW_SETTINGS));
    ui.add_shortcut("Ctrl+7", ShortcutTarget::Action(ACTION_VIEW_CHAT));
    ui.add_shortcut("Ctrl+8", ShortcutTarget::Action(ACTION_VIEW_ANVIL));
    ui.add_shortcut("Ctrl+B", ShortcutTarget::Action(ACTION_TOGGLE_AUX));
    ui.add_shortcut("Ctrl+F", ShortcutTarget::Action(ACTION_FOCUS_SEARCH));
    ui.add_shortcut("Ctrl+H", ShortcutTarget::Action(ACTION_HANDOFF));
    crate::stop_key::bind(ui);
    crate::diff_key::bind(ui);
    crate::palette_key::bind(ui);
    use hearth_core::keymap::{key_for, Command, Scope};
    for (command, action) in [(Command::NewSession, ACTION_NEW_SESSION), (Command::NewWorktree, ACTION_NEW_WORKTREE)] {
        if let Some(key) = key_for(command, Scope::Desktop) {
            ui.add_shortcut(key, ShortcutTarget::Action(action));
        }
    }

    LightboxPart {
        status_banner,
        lightbox_view,
        lightbox_title,
        lightbox_counter,
        lightbox_canvas,
        btn_lightbox_prev,
        btn_lightbox_next,
        btn_lightbox_open,
        btn_lightbox_close,
    }
}
