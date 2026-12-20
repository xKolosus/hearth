#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    pub fn refresh_aux_pane(&mut self, ui: &mut Ui, ids: &mut Ids) {
        let p = self.palette;
        let f = fonts();
        let now = Utc::now();

        ui.clear(ids.aux_artifacts_docs);
        ui.clear(ids.aux_artifacts_grid);
        ui.clear(ids.aux_coord_body);
        ids.prune_context_targets(ui);
        ids.aux_artifact_open_buttons.clear();
        ids.aux_thumb_canvases.clear();

        let sel_cloned = self.selected_session().cloned();
        let focus_repo = sel_cloned
            .as_ref()
            .map(|s| s.repo.clone())
            .or_else(|| self.selected_repo.clone());

        // 1. Session Telemetry + 2. Token Breakdown
        if let Some(sel) = &sel_cloned {
            let status_label = sel.status.human_label();
            if status_label.is_empty() {
                ui.set_visible(ids.aux_status_badge, false);
            } else {
                let (st_ink, st_bg) = calm_status_colors(&sel.status, &p);
                ui.set_visible(ids.aux_status_badge, true);
                ui.set_text(ids.aux_status_badge, &status_label);
                ui.set_color(ids.aux_status_badge, st_ink);
                ui.set_fill(ids.aux_status_badge, Some(st_bg));
            }

            match (sel.pinned, sel.lifecycle(now)) {
                (true, _) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "PINNED");
                    ui.set_color(ids.aux_lifecycle_badge, p.accent);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.ember_soft));
                }
                (false, SessionLifecycle::Archived) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "ARCHIVED");
                    ui.set_color(ids.aux_lifecycle_badge, p.muted);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.idle_bg));
                }
                (false, SessionLifecycle::Stale) => {
                    ui.set_visible(ids.aux_lifecycle_badge, true);
                    ui.set_text(ids.aux_lifecycle_badge, "STALE");
                    ui.set_color(ids.aux_lifecycle_badge, p.amber);
                    ui.set_fill(ids.aux_lifecycle_badge, Some(p.amber_bg));
                }
                _ => {
                    ui.set_visible(ids.aux_lifecycle_badge, false);
                }
            }

            let turn_str = sel
                .last_turn_secs
                .map(format_duration)
                .unwrap_or_else(|| "-".to_string());
            ui.set_text(ids.aux_turn_val, &turn_str);
            ui.set_text(ids.aux_active_val, &format_duration(sel.active_secs));
            ui.set_text(ids.aux_turns_val, &sel.turn_count.to_string());
            ui.set_text(ids.aux_updated_val, &format_ago(sel.updated_at, now));
            ui.set_text(ids.aux_id_val, &format!("id: {}", sel.id));

            if sel.pinned {
                ui.set_text(ids.btn_pin_session, "Pinned");
                ui.set_color(ids.btn_pin_session, p.accent);
                ui.set_fill(ids.btn_pin_session, Some(p.ember_soft));
                ui.set_border(ids.btn_pin_session, Some((1.0, p.accent.alpha(145))));
            } else {
                ui.set_text(ids.btn_pin_session, "Pin");
                ui.set_color(ids.btn_pin_session, p.body);
                ui.set_fill(ids.btn_pin_session, Some(p.bg));
                ui.set_border(ids.btn_pin_session, Some((1.0, p.line)));
            }
            if sel.archived {
                ui.set_text(ids.btn_archive_session, "Unarchive");
                ui.set_color(ids.btn_archive_session, p.amber);
                ui.set_fill(ids.btn_archive_session, Some(p.amber_bg));
                ui.set_border(ids.btn_archive_session, Some((1.0, p.amber.alpha(140))));
            } else {
                ui.set_text(ids.btn_archive_session, "Archive");
                ui.set_color(ids.btn_archive_session, p.muted);
                ui.set_fill(ids.btn_archive_session, Some(p.bg));
                ui.set_border(ids.btn_archive_session, Some((1.0, p.line)));
            }
            if self.title_loaded_session_id.as_deref() != Some(sel.id.as_str()) {
                ui.set_field_text(ids.aux_title_field, sel.custom_title.as_deref().unwrap_or(""));
                self.title_loaded_session_id = Some(sel.id.clone());
            }
            if self.notes_loaded_session_id.as_deref() != Some(sel.id.as_str()) {
                ui.set_field_text(ids.aux_notes_field, &sel.notes);
                self.notes_loaded_session_id = Some(sel.id.clone());
            }

            *self.aux_token_state.borrow_mut() = sel.tokens;
            ui.mark_dirty(ids.aux_token_bar);

            ui.set_text(
                ids.aux_tokens_total,
                &format!("{} tok", format_tokens(sel.tokens.total())),
            );
            ui.set_text(ids.aux_tok_in, &format!("In {}", format_tokens(sel.tokens.input)));
            ui.set_text(ids.aux_tok_out, &format!("Out {}", format_tokens(sel.tokens.output)));
            ui.set_text(
                ids.aux_tok_think,
                &format!("Think {}", format_tokens(sel.tokens.thinking)),
            );
            ui.set_text(
                ids.aux_tok_cache,
                &format!(
                    "Cache {}",
                    format_tokens(sel.tokens.cache_read + sel.tokens.cache_creation)
                ),
            );
            ui.set_visible(
                ids.btn_clean_worktree,
                sel.branch.as_deref().is_some_and(|b| b.starts_with("hearth/")),
            );
        } else {
            ui.set_visible(ids.btn_clean_worktree, false);
            ui.set_visible(ids.aux_lifecycle_badge, false);
            ui.set_visible(ids.aux_status_badge, false);
            ui.set_text(ids.aux_turn_val, "-");
            ui.set_text(ids.aux_active_val, "-");
            ui.set_text(ids.aux_turns_val, "0");
            ui.set_text(ids.aux_updated_val, "-");
            ui.set_text(ids.aux_id_val, "id: -");
            ui.set_text(ids.btn_pin_session, "Pin");
            ui.set_text(ids.btn_archive_session, "Archive");
            if self.title_loaded_session_id.is_some() {
                ui.set_field_text(ids.aux_title_field, "");
                self.title_loaded_session_id = None;
            }
            if self.notes_loaded_session_id.is_some() {
                ui.set_field_text(ids.aux_notes_field, "");
                self.notes_loaded_session_id = None;
            }

            *self.aux_token_state.borrow_mut() = TokenUsage::default();
            ui.mark_dirty(ids.aux_token_bar);
            ui.set_text(ids.aux_tokens_total, "0 tok");
            ui.set_text(ids.aux_tok_in, "In 0");
            ui.set_text(ids.aux_tok_out, "Out 0");
            ui.set_text(ids.aux_tok_think, "Think 0");
            ui.set_text(ids.aux_tok_cache, "Cache 0");
        }

        // 3. Unified Session Artifacts (local docs/HTML/plans + up to 6 conversation images)
        let session_docs: Vec<hearth_core::SessionArtifact> = if self.bg_tasks.session_id == self.selected_session_id {
            self.bg_tasks.artifacts.iter().take(8).cloned().collect()
        } else {
            Vec::new()
        };
        let n_docs = if self.bg_tasks.session_id == self.selected_session_id {
            self.bg_tasks.artifacts.len()
        } else {
            0
        };
        for artifact in &session_docs {
            let (badge_ink, badge_bg) = match artifact.kind {
                hearth_core::ArtifactKind::Markdown => (p.google, p.google_soft),
                hearth_core::ArtifactKind::Html => (p.accent, p.ember_soft),
                hearth_core::ArtifactKind::Data => (p.amber, p.amber_bg),
                hearth_core::ArtifactKind::Code => (p.opencode, p.opencode_soft),
                hearth_core::ArtifactKind::Document | hearth_core::ArtifactKind::Image => {
                    (p.body, p.surface_alt)
                }
            };
            let row = ui.row(
                ids.aux_artifacts_docs,
                Style::new()
                    .w(Len::Fill(1.0))
                    .h(Len::Px(26.0))
                    .pad(7.0, 0.0, 7.0, 0.0)
                    .gap(6.0)
                    .cross(Align::Center)
                    .radius(RADII.badge)
                    .fill(p.surface)
                    .clickable(),
            );
            ui.set_name(row, &format!("Open artifact {}", artifact.name));
            ui.text(
                row,
                Label::new(artifact.kind.badge(), f.sans_semi, 9.0, badge_ink),
                Style::new()
                    .pad(4.0, 1.5, 4.0, 1.5)
                    .radius(RADII.badge)
                    .fill(badge_bg),
            );
            ui.text(
                row,
                Label::new(&artifact.name, f.sans_med, 11.0, p.ink).ellipsis(Ellipsis::Middle),
                Style::new().w(Len::Fill(1.0)),
            );
            let meta = if let Some(ts) = artifact.updated_at {
                format_ago(Some(ts), now)
            } else {
                fmt_bytes(artifact.size_bytes)
            };
            ui.text(
                row,
                Label::new(&meta, f.tab, 9.5, p.muted),
                Style::new(),
            );
            ids.aux_artifact_open_buttons
                .push((row, artifact.path.clone()));
            ids.set_context_target(
                row,
                ContextMenuTarget::InspectorArtifact {
                    path: artifact.path.clone(),
                },
            );
        }

        let mut artifact_paths: Vec<(PathBuf, String)> = Vec::new();
        if let Some(sel) = &sel_cloned {
            for img_path in &sel.images {
                if artifact_paths.len() >= 6 {
                    break;
                }
                if !crate::format::is_safe_local_path(img_path) || !img_path.is_file() {
                    continue;
                }
                let name = img_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image.png")
                    .to_string();
                if !artifact_paths.iter().any(|(existing, _)| existing == img_path) {
                    artifact_paths.push((img_path.clone(), name));
                }
            }
            if artifact_paths.len() < 6 {
                let session_gallery: Vec<GalleryImage> = self
                    .snapshot
                    .gallery
                    .iter()
                    .filter(|g| g.session_id == sel.id)
                    .cloned()
                    .collect();
                for g in deduplicate_gallery(session_gallery) {
                    if artifact_paths.len() >= 6 {
                        break;
                    }
                    if !artifact_paths.iter().any(|(existing, _)| existing == &g.path) {
                        artifact_paths.push((g.path, g.name));
                    }
                }
            }
        }

        let n_images = artifact_paths.len();
        let art_summary = match (n_docs > 0, n_images > 0) {
            (true, true) => format!("{n_docs} docs · {n_images} img"),
            (true, false) => format!("{n_docs} doc{}", if n_docs == 1 { "" } else { "s" }),
            (false, true) => format!("{n_images} image{}", if n_images == 1 { "" } else { "s" }),
            (false, false) => "0 images".to_string(),
        };
        ui.set_text(ids.aux_artifacts_count, &art_summary);
        if artifact_paths.is_empty() && session_docs.is_empty() {
            ui.text(
                ids.aux_artifacts_grid,
                Label::new("No artifacts in this session", f.sans, 11.5, p.muted),
                Style::new(),
            );
        } else if !artifact_paths.is_empty() {
            let all_aux_paths: Vec<PathBuf> =
                artifact_paths.iter().map(|(p, _)| p.clone()).collect();
            for (path, _) in &artifact_paths {
                self.request_thumbnail(path);
            }
            for (chunk_idx, chunk) in artifact_paths.chunks(2).enumerate() {
                let row = ui.row(
                    ids.aux_artifacts_grid,
                    Style::new().w(Len::Fill(1.0)).gap(6.0),
                );
                for (sub_idx, (path, name)) in chunk.iter().enumerate() {
                    let img_idx = chunk_idx * 2 + sub_idx;
                    let thumbs_ref = Rc::clone(&self.thumbs_shared);
                    let path_key = path.clone();
                    let tile = ui.column(
                        row,
                        Style::new()
                            .w(Len::Fill(1.0))
                            .gap(3.0)
                            .clickable(),
                    );
                    ids.image_preview_buttons
                        .push((tile, all_aux_paths.clone(), img_idx));
                    ids.set_context_target(
                        tile,
                        ContextMenuTarget::InspectorArtifact { path: path.clone() },
                    );
                    let canvas = ui.custom(
                        tile,
                        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                            c.fill_round_rect(r, RADII.card, p.bg);
                            let entry = thumbs_ref.borrow().get(&path_key).cloned();
                            match entry {
                                Some(Some(img)) => {
                                    let pad = 4.0;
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
                                    let run = text::shape(f.sans, 10.0, "No preview");
                                    c.draw_text(
                                        &run,
                                        r.x + (r.w - run.width) / 2.0,
                                        r.y + r.h / 2.0 + 3.0,
                                        p.muted,
                                    );
                                }
                                None => {
                                    let run = text::shape(f.sans, 10.0, "Loading…");
                                    c.draw_text(
                                        &run,
                                        r.x + (r.w - run.width) / 2.0,
                                        r.y + r.h / 2.0 + 3.0,
                                        p.muted.alpha(165),
                                    );
                                }
                            }
                            c.stroke_round_rect(r, RADII.card, p.line, 1.0);
                        }),
                        Style::new().w(Len::Fill(1.0)).h(Len::Px(74.0)),
                    );
                    ui.set_name(canvas, &format!("Aux artifact {name}"));
                    ids.aux_thumb_canvases.push((canvas, path.clone()));
                    ui.text(
                        tile,
                        Label::new(&truncate_clean(name, 18), f.tab, 10.0, p.muted),
                        Style::new().w(Len::Fill(1.0)),
                    );
                }
                if chunk.len() == 1 {
                    ui.column(row, Style::new().w(Len::Fill(1.0)));
                }
            }
        }

        // 4. Repo Coordination Card (Area Claims + Overlap Alert + Global Build Lock)
        if let Some(lock) = &self.snapshot.build_lock {
            ui.set_text(
                ids.aux_lock_badge,
                &format!("locked · {}", truncate_clean(&lock.holder, 16)),
            );
            ui.set_color(ids.aux_lock_badge, p.amber);
            ui.text(
                ids.aux_coord_body,
                Label::new(
                    &format!(
                        "Lock: {} ({})",
                        lock.repo,
                        truncate_clean(&lock.command, 20)
                    ),
                    f.tab_med,
                    11.0,
                    p.red,
                )
                .ellipsis(Ellipsis::End),
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(7.0, 4.0, 7.0, 4.0)
                    .radius(RADII.badge)
                    .fill(p.red_bg),
            );
        } else {
            ui.set_text(ids.aux_lock_badge, "lock free");
            ui.set_color(ids.aux_lock_badge, p.green);
            ui.text(
                ids.aux_coord_body,
                Label::new("Build lock: FREE", f.tab, 11.0, p.green).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
        }

        let repo_overlaps: Vec<_> = self
            .snapshot
            .overlaps
            .iter()
            .filter(|o| {
                focus_repo
                    .as_deref()
                    .is_none_or(|r| o.repo.eq_ignore_ascii_case(r))
            })
            .collect();
        if !repo_overlaps.is_empty() {
            ui.text(
                ids.aux_coord_body,
                Label::new(
                    &format!(
                        "⚠ {} claim overlap{} in this repo!",
                        repo_overlaps.len(),
                        if repo_overlaps.len() == 1 { "" } else { "s" }
                    ),
                    f.sans_semi,
                    11.0,
                    p.red,
                )
                .ellipsis(Ellipsis::End),
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(7.0, 4.0, 7.0, 4.0)
                    .radius(RADII.badge)
                    .fill(p.red_bg)
                    .border(1.0, p.red.alpha(140)),
            );
        }

        let repo_claims: Vec<_> = self
            .snapshot
            .claims
            .iter()
            .filter(|c| {
                focus_repo
                    .as_deref()
                    .is_none_or(|r| c.repo.eq_ignore_ascii_case(r))
            })
            .collect();
        if repo_claims.is_empty() {
            let msg = match &focus_repo {
                Some(r) => format!("No active area claims in {r}."),
                None => "No active area claims.".to_string(),
            };
            ui.text(
                ids.aux_coord_body,
                Label::new(&msg, f.sans, 11.5, p.muted),
                Style::new().w(Len::Fill(1.0)),
            );
        } else {
            for c in repo_claims.iter().take(4) {
                let (prov_ink, prov_bg, _) = provider_colors(c.provider, &p);
                let crow = ui.row(
                    ids.aux_coord_body,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .pad(6.0, 4.0, 6.0, 4.0)
                        .gap(6.0)
                        .cross(Align::Center)
                        .radius(RADII.badge)
                        .fill(p.surface),
                );
                ui.text(
                    crow,
                    Label::new(c.provider.short(), f.sans_semi, 9.5, prov_ink),
                    Style::new()
                        .pad(4.0, 1.5, 4.0, 1.5)
                        .radius(RADII.badge)
                        .fill(prov_bg),
                );
                ui.text(
                    crow,
                    Label::new(&c.area, f.tab, 11.0, p.body).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
        }

        self.refresh_team_section(ui, ids);
        self.sync_aux_sections(ui, ids, sel_cloned.as_ref());
        self.render_bg_tasks_list(ui, ids, now);
    }

}
