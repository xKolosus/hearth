#[allow(unused_imports)]
use super::*;

pub(super) fn render_inspector_message(
    ui: &mut Ui,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    now: DateTime<Utc>,
    prov: Provider,
    prov_accent: Color,
    model_short: &str,
    role: &str,
    text: &str,
    timestamp: Option<DateTime<Utc>>,
    tool_name: Option<&str>,
    feed_inner_w: f32,
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) {
    let parent = ids.insp_messages_list;
    let parsed = parse_rich_message(text);

    match role {
        "user" => {
            let para_w = (feed_inner_w - 2.0 - 28.0).max(160.0);
            let block = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .radius(2.0)
                    .fill(Color::hex(0x13161E)),
            );
            ui.column(
                block,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(Color::hex(0x3F4858)),
            );
            let inner = ui.column(
                block,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(14.0, 10.0, 14.0, 10.0)
                    .gap(5.0),
            );
            let mhead = ui.row(
                inner,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(16.0))
                    .cross(Align::Center)
                    .gap(6.0),
            );
            ui.text(
                mhead,
                Label::new("You", f.sans_semi, 11.5, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                btn("Copy", f.sans_med, 9.5, p.muted, p.surface_hover),
                Style::new()
                    .h(Len::Px(16.0))
                    .pad(5.0, 0.0, 5.0, 0.0)
                    .radius(2.0),
            );
            ids.message_copy_buttons.push((b_copy, text.to_string()));
            ui.text(
                mhead,
                Label::new(&format_ago(timestamp, now), f.tab, 10.5, p.muted).align(Align::End),
                Style::new(),
            );
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, inner, p, f, &parsed.blocks, p.ink, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                inner,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let inner_h =
                20.0 + 16.0 + blocks_h + extras_h + 5.0 * child_n.saturating_sub(1) as f32;
            ui.nodes[inner].style.h = Len::Px(inner_h);
            ui.nodes[block].style.h = Len::Px(inner_h);
        }
        "tool" => {
            let tool_wrap = ui.column(
                parent,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(25.0)),
            );
            let row = ui.row(
                tool_wrap,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(24.0))
                    .pad(8.0, 4.0, 8.0, 4.0)
                    .gap(7.0)
                    .cross(Align::Center),
            );
            ui.column(
                row,
                Style::new()
                    .size(4.0, 4.0)
                    .radius(1.0)
                    .fill(p.amber.alpha(175)),
            );
            ui.text(
                row,
                Label::new("TOOL", f.tab_med, 10.0, p.muted),
                Style::new(),
            );
            if let Some(tname) = tool_name.filter(|t| !t.is_empty()) {
                ui.text(
                    row,
                    Label::new(tname, f.tab_med, 11.0, p.body),
                    Style::new(),
                );
            }
            let clean_detail = {
                let raw_t = text.trim();
                let stripped = raw_t
                    .strip_prefix("Tool:")
                    .or_else(|| raw_t.strip_prefix("tool:"))
                    .map(str::trim)
                    .unwrap_or(raw_t);
                if tool_name.is_some_and(|tn| stripped.eq_ignore_ascii_case(tn)) {
                    ""
                } else {
                    stripped
                }
            };
            ui.text(
                row,
                Label::new(&truncate_clean(clean_detail, 108), f.tab, 11.0, p.muted)
                    .ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            ui.text(
                row,
                Label::new(&format_ago(timestamp, now), f.tab, 10.0, p.muted).align(Align::End),
                Style::new(),
            );
            ui.column(
                tool_wrap,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(1.0))
                    .fill(p.line.alpha(90)),
            );
        }
        _ => {
            let para_w = (feed_inner_w - 2.0 - 12.0).max(160.0);
            let outer = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(0.0, 6.0, 0.0, 8.0)
                    .gap(12.0),
            );
            ui.column(
                outer,
                Style::new()
                    .w(Len::Px(2.0))
                    .h(Len::Fill(1.0))
                    .fill(prov_accent.alpha(145)),
            );
            let block = ui.column(outer, Style::new().w(Len::Fill(1.0)).gap(6.0));
            let mhead = ui.row(
                block,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(18.0))
                    .cross(Align::Center)
                    .gap(7.0),
            );
            ui.custom(
                mhead,
                Rc::new(move |c: &mut dyn Canvas, r: Rect| match prov {
                    Provider::Google => draw_gemini_spark(c, r),
                    Provider::Anthropic => draw_claude_burst(c, r),
                }),
                Style::new().size(15.0, 15.0),
            );
            ui.text(
                mhead,
                Label::new(model_short, f.sans_semi, 12.0, p.ink),
                Style::new().w(Len::Fill(1.0)),
            );
            let b_copy = ui.button(
                mhead,
                btn("Copy", f.sans_med, 9.5, p.muted, p.surface_hover),
                Style::new()
                    .h(Len::Px(16.0))
                    .pad(5.0, 0.0, 5.0, 0.0)
                    .radius(2.0),
            );
            ids.message_copy_buttons.push((b_copy, text.to_string()));
            ui.text(
                mhead,
                Label::new(&format_ago(timestamp, now), f.tab, 10.5, p.muted).align(Align::End),
                Style::new(),
            );
            let (blocks_h, blocks_n) =
                render_rich_blocks(ui, block, p, f, &parsed.blocks, p.body, para_w);
            let (extras_h, extras_n) = render_message_links_and_images(
                ui,
                block,
                ids,
                p,
                f,
                &parsed.links,
                &parsed.images,
                thumbs_ref,
                needed_thumbs,
            );
            let child_n = 1 + blocks_n + extras_n;
            let block_h = 18.0 + blocks_h + extras_h + 6.0 * child_n.saturating_sub(1) as f32;
            ui.nodes[block].style.h = Len::Px(block_h);
            ui.nodes[outer].style.h = Len::Px(block_h + 14.0);
        }
    }
}

pub(super) fn is_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
}

/// Renders structured message blocks with pre-computed exact pixel heights (warming each
/// `Paragraph`'s wrap cache once and giving every node `Len::Px(h)` so scrolling skips
/// Hyperpane's uncached `measure()` pass completely).
fn render_rich_blocks(
    ui: &mut Ui,
    parent: Id,
    p: &Palette,
    f: &crate::theme::Fonts,
    blocks: &[ContentBlock],
    body_ink: Color,
    para_w: f32,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    for blk in blocks {
        match blk {
            ContentBlock::Heading(h) => {
                let hh = 22.0f32;
                ui.text(
                    parent,
                    Label::new(h, f.sans_semi, 13.5, p.ink),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(hh))
                        .pad(0.0, 4.0, 0.0, 0.0),
                );
                total_h += hh;
                count += 1;
            }
            ContentBlock::Paragraph(t) => {
                let para = Paragraph::new(t, f.sans, 13.0, body_ink).leading(1.48);
                let ph = para.height_at(para_w).ceil().max(18.0);
                ui.paragraph(
                    parent,
                    para,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(ph)),
                );
                total_h += ph;
                count += 1;
            }
            ContentBlock::Code { lang, code } => {
                let code_w = (para_w - 20.0).max(120.0);
                let code_para = Paragraph::new(code, f.tab, 11.5, p.ink).leading(1.42);
                let code_h = code_para.height_at(code_w).ceil().max(16.0);
                let lang_h = if lang.is_empty() { 0.0 } else { 14.0 + 4.0 };
                let card_h = 16.0 + lang_h + code_h;
                let card = ui.column(
                    parent,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(card_h))
                        .pad(10.0, 8.0, 10.0, 8.0)
                        .gap(4.0)
                        .radius(2.0)
                        .fill(Color::hex(0x080A0E))
                        .border(1.0, p.line),
                );
                if !lang.is_empty() {
                    ui.text(
                        card,
                        Label::new(&lang.to_ascii_uppercase(), f.tab_med, 9.5, p.muted),
                        Style::new().w(Len::Fill(1.0)).h(Len::Px(14.0)),
                    );
                }
                ui.paragraph(
                    card,
                    code_para,
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(code_h)),
                );
                total_h += card_h;
                count += 1;
            }
        }
    }
    (total_h, count)
}

#[allow(clippy::too_many_arguments)]
fn render_message_links_and_images(
    ui: &mut Ui,
    parent: Id,
    ids: &mut Ids,
    p: &Palette,
    f: &crate::theme::Fonts,
    file_links: &[ExtractedLink],
    images: &[PathBuf],
    thumbs_ref: &Rc<RefCell<HashMap<PathBuf, Option<Rc<Image>>>>>,
    needed_thumbs: &mut Vec<PathBuf>,
) -> (f32, usize) {
    let mut total_h = 0.0f32;
    let mut count = 0usize;
    if !file_links.is_empty() {
        for chunk in file_links.chunks(4) {
            let row = ui.row(
                parent,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(22.0))
                    .gap(5.0)
                    .cross(Align::Center),
            );
            for link in chunk {
                let chip = ui.button(
                    row,
                    btn(
                        &format!("↗ {}", truncate_clean(&link.label, 28)),
                        f.tab_med,
                        10.5,
                        p.google,
                        p.surface_hover,
                    ),
                    Style::new()
                        .h(Len::Px(22.0))
                        .pad(8.0, 0.0, 8.0, 0.0)
                        .radius(2.0)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                ids.message_link_buttons.push((chip, link.path.clone()));
            }
            total_h += 22.0;
            count += 1;
        }
    }

    if !images.is_empty() {
        let related: Vec<PathBuf> = images.to_vec();
        for img_p in images {
            if !needed_thumbs.contains(img_p) {
                needed_thumbs.push(img_p.clone());
            }
        }
        for (chunk_idx, chunk) in images.chunks(3).enumerate() {
            let row = ui.row(
                parent,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(103.0)).gap(8.0),
            );
            for (sub_idx, path) in chunk.iter().enumerate() {
                let idx = chunk_idx * 3 + sub_idx;
                let t_ref = Rc::clone(thumbs_ref);
                let p_key = path.clone();
                let pal = *p;
                let fonts_copy = *f;
                let fname = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image")
                    .to_string();
                let tile = ui.column(
                    row,
                    Style::new()
                        .w(Len::Px(136.0))
                        .h(Len::Px(103.0))
                        .gap(3.0)
                        .clickable(),
                );
                let canvas = ui.custom(
                    tile,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, 2.0, pal.bg);
                        let entry = t_ref.borrow().get(&p_key).cloned();
                        match entry {
                            Some(Some(img)) => {
                                let pad = 4.0;
                                let aw = (r.w - pad * 2.0).max(1.0);
                                let ah = (r.h - pad * 2.0).max(1.0);
                                let s = (aw / img.width.max(1) as f32)
                                    .min(ah / img.height.max(1) as f32);
                                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                c.draw_image(
                                    &img,
                                    Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h),
                                );
                            }
                            Some(None) => {
                                let run = text::shape(fonts_copy.sans, 10.0, "No preview");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0,
                                    pal.muted,
                                );
                            }
                            None => {
                                let run = text::shape(fonts_copy.sans, 10.0, "Loading…");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 3.0,
                                    pal.muted.alpha(165),
                                );
                            }
                        }
                        c.stroke_round_rect(r, 2.0, pal.line, 1.0);
                    }),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(84.0)),
                );
                ids.feed_thumb_canvases.push((canvas, path.clone()));
                ids.image_preview_buttons
                    .push((tile, related.clone(), idx));
                ui.text(
                    tile,
                    Label::new(&truncate_clean(&fname, 20), f.tab, 10.0, p.muted),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)),
                );
            }
            total_h += 103.0;
            count += 1;
        }
    }
    (total_h, count)
}
