#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    /// The workspace picker lists the projects that have pictures, and the chosen one even without any.
    fn sync_gallery_repos(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let mut repos: Vec<String> = Vec::new();
        for name in self.snapshot.gallery.iter().map(|g| &g.repo).chain(self.selected_repo.as_ref()) {
            if !self.is_hidden_project(name) && !repos.iter().any(|r| r.eq_ignore_ascii_case(name)) {
                repos.push(name.clone());
            }
        }
        repos.sort_by_key(|r| (self.is_other(r), r.to_ascii_lowercase()));
        let chosen = self.selected_repo.as_ref().and_then(|s| repos.iter().position(|r| r.eq_ignore_ascii_case(s)));
        let at = chosen.map_or(0, |i| i + 1);
        // Setting the rows closes an open list, so only when they changed.
        if repos == ids.gallery_repos {
            self.pickers.set_selected(ui, ids.gallery_repo_choice, at);
            return;
        }
        let items = std::iter::once("All workspaces").chain(repos.iter().map(String::as_str)).map(PickItem::new).collect();
        self.pickers.set_items(ui, ids.gallery_repo_choice, items, at);
        ids.gallery_repos = repos;
    }

    pub fn refresh_gallery_view(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        ui.clear(ids.gallery_list);
        ids.prune_context_targets(ui);
        ids.gallery_open_buttons.clear();
        ids.btn_gallery_more = None;
        ids.gallery_thumb_canvases.clear();
        ids.image_preview_buttons.clear();

        self.sync_gallery_repos(ui, ids);
        let filtered: Vec<GalleryImage> = self
            .snapshot
            .gallery
            .iter()
            .filter(|g| {
                let repo_ok = self
                    .selected_repo
                    .as_deref()
                    .is_none_or(|r| g.repo.eq_ignore_ascii_case(r));
                let prov_ok = match self.provider_filter {
                    ProviderFilter::Both => true,
                    ProviderFilter::Google => g.provider == Provider::Google,
                    ProviderFilter::Anthropic => g.provider == Provider::Anthropic,
                    ProviderFilter::Other => !g.provider.is_subscription(),
                };
                repo_ok && prov_ok && !self.is_hidden_project(&g.repo)
            })
            .cloned()
            .collect();
        let mut items = deduplicate_gallery(filtered);
        let total = items.len();
        items.truncate(self.gallery_shown);
        let count = match (items.len(), total) {
            (_, 1) => "1 image".to_string(),
            (shown, all) if shown < all => format!("Newest {shown} of {all} images"),
            (_, all) => format!("{all} images"),
        };
        ui.set_text(ids.gallery_count, &count);

        if items.is_empty() {
            ui.text(
                ids.gallery_list,
                Label::new(
                    "No generated PNGs found for this filter. Nano Banana outputs appear here automatically.",
                    f.sans,
                    TEXT_UI,
                    p.muted,
                ),
                Style::new().pad(6.0, 12.0, 6.0, 12.0),
            );
            return;
        }

        let all_gallery_paths: Vec<PathBuf> = items.iter().map(|g| g.path.clone()).collect();
        for g in &items {
            self.request_thumbnail(&g.path);
        }

        for (chunk_idx, chunk) in items.chunks(3).enumerate() {
            let row = ui.row(
                ids.gallery_list,
                Style::new().w(Len::Fill(1.0)).h(Len::Px(272.0)).gap(12.0),
            );
            for (sub_idx, g) in chunk.iter().enumerate() {
                let img_idx = chunk_idx * 3 + sub_idx;
                let thumbs_ref = Rc::clone(&self.thumbs_shared);
                let path_key = g.path.clone();
                let card = ui.column(
                    row,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(272.0))
                        .pad(10.0, 10.0, 10.0, 10.0)
                        .gap(6.0)
                        .radius(RADII.card)
                        .fill(p.surface)
                        .border(1.0, p.line),
                );
                let fname = g.name.clone();
                let preview_wrap = ui.column(
                    card,
                    Style::new().w(Len::Fill(1.0)).clickable(),
                );
                ids.image_preview_buttons
                    .push((preview_wrap, all_gallery_paths.clone(), img_idx));
                let preview = ui.custom(
                    preview_wrap,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        c.fill_round_rect(r, RADII.card, p.bg);
                        let entry = thumbs_ref.borrow().get(&path_key).cloned();
                        match entry {
                            Some(Some(img)) => {
                                let pad = 6.0;
                                let avail_w = (r.w - pad * 2.0).max(1.0);
                                let avail_h = (r.h - pad * 2.0).max(1.0);
                                let s = (avail_w / img.width.max(1) as f32)
                                    .min(avail_h / img.height.max(1) as f32);
                                let (w, h) = (img.width as f32 * s, img.height as f32 * s);
                                let dest = Rect::new(
                                    r.x + (r.w - w) / 2.0,
                                    r.y + (r.h - h) / 2.0,
                                    w,
                                    h,
                                );
                                c.draw_image(&img, dest);
                            }
                            Some(None) => {
                                let run = text::shape(f.sans, TEXT_SECONDARY, "Preview unavailable");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 4.0 * crate::theme::zoom(),
                                    p.muted,
                                );
                            }
                            None => {
                                let run = text::shape(f.sans, TEXT_SECONDARY, "Loading…");
                                c.draw_text(
                                    &run,
                                    r.x + (r.w - run.width) / 2.0,
                                    r.y + r.h / 2.0 + 4.0 * crate::theme::zoom(),
                                    p.muted.alpha(165),
                                );
                            }
                        }
                        c.stroke_round_rect(r, RADII.card, p.line, 1.0);
                    }),
                    Style::new().w(Len::Fill(1.0)).h(Len::Px(150.0)),
                );
                ui.set_name(preview, &format!("Image preview {fname}"));
                ids.gallery_thumb_canvases.push((preview, g.path.clone()));

                let meta = ui.row(card, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0));
                ui.text(
                    meta,
                    Label::new(&g.name, f.sans_semi, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                let prov_pill = ui.row(
                    meta,
                    Style::new()
                        .h(Len::Px(crate::theme::PILL_H))
                        .pad(6.0, 0.0, 7.0, 0.0)
                        .gap(4.0)
                        .cross(Align::Center)
                        .radius(RADII.badge)
                        .fill(p.surface_alt),
                );
                let prov = g.provider;
                ui.custom(
                    prov_pill,
                    Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                        draw_provider_logo(c, r, prov);
                    }),
                    Style::new().size(12.0, 12.0),
                );
                ui.text(
                    prov_pill,
                    Label::new(g.provider.label(), f.sans_med, TEXT_SECONDARY, p.body),
                    Style::new(),
                );
                let (repo, modified) = (g.repo.clone(), g.modified_at);
                let line = move |now: DateTime<Utc>| format!("{repo}  ·  {}", format_ago(modified, now));
                let made = ui.text(
                    card,
                    Label::new(
                        &line(now),
                        f.tab,
                        TEXT_SECONDARY,
                        p.muted,
                    )
                    .ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                clocks::keep(made, now, line);
                let caption = if g.prompt.trim().is_empty() {
                    g.path.to_string_lossy().to_string()
                } else {
                    truncate_clean(&g.prompt, 92)
                };
                ui.text(
                    card,
                    Label::new(&caption, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
                let open_btn = ui.button(
                    card,
                    btn("Open File", f.sans_med, TEXT_UI, p.ink, p.surface_hover),
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(26.0))
                        .radius(RADII.card)
                        .fill(p.surface_alt)
                        .border(1.0, p.line),
                );
                ids.gallery_open_buttons.push((open_btn, g.path.clone()));
                ids.set_context_target(
                    card,
                    ContextMenuTarget::GalleryTile {
                        path: g.path.clone(),
                        session_id: g.session_id.clone(),
                        idx: img_idx,
                    },
                );
            }
            for _ in chunk.len()..3 {
                ui.column(row, Style::new().w(Len::Fill(1.0)));
            }
        }
        let left = total - items.len();
        if left > 0 && items.len() < GALLERY_MOST {
            let more = ui.button(
                ids.gallery_list,
                ghost_btn(&format!("Show {} more", left.min(MAX_GALLERY_ITEMS)), f.sans_med, TEXT_UI, p.body, &p),
                Style::new().w(Len::Fill(1.0)).h(Len::Px(32.0)).radius(RADII.control).border(1.0, p.line),
            );
            ids.btn_gallery_more = Some(more);
        } else if left > 0 {
            ui.text(
                ids.gallery_list,
                Label::new(&format!("{left} older images are not shown. Choose a workspace above to see its own."), f.sans, TEXT_SECONDARY, p.muted),
                Style::new().pad(6.0, 4.0, 6.0, 0.0),
            );
        }
        // The last pictures end a little above the status bar, not against it.
        ui.column(ids.gallery_list, Style::new().w(Len::Fill(1.0)).h(Len::Px(2.0)));
    }

    /// The next page of pictures, under the ones that show.
    pub fn show_more_gallery(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.gallery_shown = (self.gallery_shown + MAX_GALLERY_ITEMS).min(GALLERY_MOST);
        self.refresh_gallery_view(ui, ids);
        ui.damage_all();
    }
}

pub fn canonical_gallery_stem(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Some((prefix, tail)) = stem.rsplit_once('_') {
        if !prefix.is_empty() && tail.len() == 13 && tail.bytes().all(|b| b.is_ascii_digit()) {
            return prefix.to_string();
        }
    }
    stem
}

fn is_brain_path(path: &Path) -> bool {
    path.components().any(|comp| {
        comp.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("brain"))
    })
}

/// Deduplicates gallery images that share the same canonical stem (ignoring trailing
/// `_<13-digit-timestamp>`) and byte size, preferring non-`brain` canonical paths.
pub fn deduplicate_gallery(items: Vec<GalleryImage>) -> Vec<GalleryImage> {
    let mut out: Vec<GalleryImage> = Vec::with_capacity(items.len());
    let mut seen: HashMap<String, usize> = HashMap::new();

    for item in items {
        let size = std::fs::metadata(&item.path).ok().map(|m| m.len());
        let key = match size {
            Some(bytes) => format!("stem:{}|bytes:{bytes}", canonical_gallery_stem(&item.path)),
            None => format!("path:{}", item.path.to_string_lossy().to_ascii_lowercase()),
        };

        if let Some(&idx) = seen.get(&key) {
            let existing_brain = is_brain_path(&out[idx].path);
            let candidate_brain = is_brain_path(&item.path);
            let prefer_candidate = (existing_brain && !candidate_brain)
                || (existing_brain == candidate_brain && item.modified_at > out[idx].modified_at);
            if prefer_candidate {
                out[idx] = item;
            }
        } else {
            seen.insert(key, out.len());
            out.push(item);
        }
    }
    out
}
