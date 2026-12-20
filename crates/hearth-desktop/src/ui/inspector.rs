#[allow(unused_imports)]
use super::*;

/// A session's last turn and active time for the Inspector. The transcript gives them, but when Hearth ran the last
/// turn itself its run ledger has the wall-clock time the user waited (the CLI starting, signing in and writing
/// out included), which the transcript cannot see: that wins when it is longer.
pub(super) fn session_times(sel: &SessionRecord, ledger_runs: &[hearth_core::LedgerRun]) -> (Option<f64>, f64) {
    let transcript_turn = sel.last_turn_secs;
    let latest_run = ledger_runs
        .iter()
        .filter(|r| r.session_id == sel.id && r.duration_secs > 0.0)
        .max_by_key(|r| r.timestamp);
    // The run covers the last turn when it ended no earlier than the transcript's last step (a little slack for
    // clocks and the CLI's last write).
    let covers_last_turn = |r: &&hearth_core::LedgerRun| {
        sel.updated_at.is_none_or(|u| r.timestamp >= u - chrono::Duration::seconds(5))
    };
    match latest_run.filter(covers_last_turn) {
        Some(run) if run.duration_secs > transcript_turn.unwrap_or(0.0) => {
            let extra = run.duration_secs - transcript_turn.unwrap_or(0.0);
            (Some(run.duration_secs), sel.active_secs + extra)
        }
        _ => (transcript_turn, sel.active_secs),
    }
}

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
        ids.aux_image_preview_buttons.clear();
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

            let (last_turn, active) = session_times(sel, &self.snapshot.ledger_runs);
            let turn_str = last_turn.map(format_duration).unwrap_or_else(|| "-".to_string());
            ui.set_text(ids.aux_turn_val, &turn_str);
            ui.set_text(ids.aux_active_val, &format_duration(active));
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

        // 3. Unified Session Artifacts: up to 6 conversation images as thumbnails, then file rows (the local scan's
        //    docs/HTML/plans and the artifacts index's non-image rows of this session, newest first).
        let (files, n_files): (Vec<AuxFileRow>, usize) = match sel_cloned.as_ref() {
            Some(sel) if self.bg_tasks.session_id.as_deref() == Some(sel.id.as_str()) => {
                aux_file_rows(&sel.id, &self.bg_tasks.artifacts, &self.bg_tasks.indexed, now)
            }
            _ => (Vec::new(), 0),
        };
        self.render_aux_file_rows(ui, ids, &files, n_files);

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
        ui.set_text(ids.aux_artifacts_count, &aux_artifacts_summary(n_images, n_files));
        if artifact_paths.is_empty() && files.is_empty() {
            ui.text(
                ids.aux_artifacts_grid,
                Label::new("No artifacts in this session", f.sans, TEXT_SECONDARY, p.muted),
                Style::new(),
            );
        } else if !artifact_paths.is_empty() {
            // Only what the lightbox decodes opens there (Prev / Next walk those); other thumbnails keep the menu.
            let all_aux_paths: Vec<PathBuf> = artifact_paths
                .iter()
                .map(|(p, _)| p.clone())
                .filter(|p| is_lightbox_image(p))
                .collect();
            for (path, _) in &artifact_paths {
                self.request_thumbnail(path);
            }
            for chunk in artifact_paths.chunks(2) {
                let row = ui.row(
                    ids.aux_artifacts_grid,
                    Style::new().w(Len::Fill(1.0)).gap(6.0),
                );
                for (path, name) in chunk.iter() {
                    let thumbs_ref = Rc::clone(&self.thumbs_shared);
                    let path_key = path.clone();
                    let lightbox_idx = all_aux_paths.iter().position(|p| p == path);
                    let mut tile_style = Style::new().w(Len::Fill(1.0)).gap(3.0);
                    if lightbox_idx.is_some() {
                        tile_style = tile_style.clickable();
                    }
                    let tile = ui.column(row, tile_style);
                    if let Some(idx) = lightbox_idx {
                        ui.set_name(tile, &format!("Open image {name}"));
                        ids.aux_image_preview_buttons
                            .push((tile, all_aux_paths.clone(), idx));
                    } else {
                        ui.set_name(tile, &format!("Image {name}, no in-app preview"));
                    }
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
                                    let run = text::shape(f.sans, TEXT_HEADER, "No preview");
                                    c.draw_text(
                                        &run,
                                        r.x + (r.w - run.width) / 2.0,
                                        r.y + r.h / 2.0 + 3.0,
                                        p.muted,
                                    );
                                }
                                None => {
                                    let run = text::shape(f.sans, TEXT_HEADER, "Loading…");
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
                        Label::new(&truncate_clean(name, 18), f.tab, TEXT_SECONDARY, p.muted),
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
                    TEXT_SECONDARY,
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
                Label::new("Build lock: FREE", f.tab, TEXT_SECONDARY, p.green).ellipsis(Ellipsis::End),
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
                    TEXT_SECONDARY,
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
                Label::new(&msg, f.sans, TEXT_SECONDARY, p.muted),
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
                    Label::new(c.provider.short(), f.sans_semi, TEXT_HEADER, prov_ink),
                    Style::new()
                        .pad(4.0, 1.5, 4.0, 1.5)
                        .radius(RADII.badge)
                        .fill(prov_bg),
                );
                ui.text(
                    crow,
                    Label::new(&c.area, f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
        }

        self.refresh_team_section(ui, ids);
        self.sync_aux_sections(ui, ids, sel_cloned.as_ref());
        self.render_bg_tasks_list(ui, ids, now);
    }

    /// Opens what a click on an Inspector ARTIFACTS entry shows, as the Gallery does: a thumbnail in the image
    /// lightbox (with the section's other images for Prev / Next), a file row in the in-app preview. Returns `false`
    /// when `id` is neither.
    pub fn handle_aux_artifact_click(&mut self, ui: &mut Ui, ids: &Ids, id: Id) -> bool {
        if let Some((_, images, idx)) = ids
            .aux_image_preview_buttons
            .iter()
            .find(|(bid, _, _)| *bid == id)
            .cloned()
        {
            self.open_lightbox(ui, ids, images, idx);
            return true;
        }
        if let Some((_, path)) = ids
            .aux_artifact_open_buttons
            .iter()
            .find(|(bid, _)| *bid == id)
            .cloned()
        {
            self.open_artifact_preview(ui, ids, &path);
            return true;
        }
        false
    }

    /// The context menu's Open on an Inspector artifact: a thumbnail opens as its click does (lightbox with the
    /// section's images for Prev / Next), anything else through [`Self::open_artifact_preview`].
    pub fn open_aux_artifact(&mut self, ui: &mut Ui, ids: &Ids, path: &Path) {
        let entry = ids
            .aux_image_preview_buttons
            .iter()
            .find(|(_, images, idx)| images.get(*idx).is_some_and(|p| p == path))
            .cloned();
        match entry {
            Some((_, images, idx)) => self.open_lightbox(ui, ids, images, idx),
            None => self.open_artifact_preview(ui, ids, path),
        }
    }

    /// The ARTIFACTS section's file rows: kind tag, title (ellipsized) and age. A row opens on click only when
    /// Hearth can preview it; every row keeps the artifact context menu (Reveal, Copy Path).
    fn render_aux_file_rows(&self, ui: &mut Ui, ids: &mut Ids, files: &[AuxFileRow], total: usize) {
        let p = self.palette;
        let f = fonts();
        for file in files.iter().take(MAX_AUX_FILE_ROWS) {
            let (badge_ink, badge_bg) = aux_badge_colors(&file.badge, &p);
            let mut style = Style::new()
                .w(Len::Fill(1.0))
                .h(Len::Px(26.0))
                .pad(7.0, 0.0, 7.0, 0.0)
                .gap(6.0)
                .cross(Align::Center)
                .radius(RADII.badge)
                .fill(p.surface);
            if file.openable {
                style = style.clickable();
            }
            let row = ui.row(ids.aux_artifacts_docs, style);
            // No tooltips in Hyperpane: the accessible name carries the full path.
            let name = if file.openable {
                format!("Open artifact {} ({})", file.label, file.path.display())
            } else {
                format!("Artifact {} ({}), no in-app preview", file.label, file.path.display())
            };
            ui.set_name(row, &name);
            ui.text(
                row,
                Label::new(&file.badge, f.sans_semi, TEXT_HEADER, badge_ink),
                Style::new()
                    .pad(4.0, 1.5, 4.0, 1.5)
                    .radius(RADII.badge)
                    .fill(badge_bg),
            );
            let title_ink = if file.openable { p.ink } else { p.body };
            ui.text(
                row,
                Label::new(&file.label, f.sans_med, TEXT_SECONDARY, title_ink).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
            ui.text(row, Label::new(&file.meta, f.tab, TEXT_HEADER, p.muted), Style::new());
            if file.openable {
                ids.aux_artifact_open_buttons.push((row, file.path.clone()));
            }
            ids.set_context_target(
                row,
                ContextMenuTarget::InspectorArtifact {
                    path: file.path.clone(),
                },
            );
        }
        let shown = files.len().min(MAX_AUX_FILE_ROWS);
        if total > shown {
            ui.text(
                ids.aux_artifacts_docs,
                Label::new(
                    &format!("+{} more", total - shown),
                    f.tab,
                    TEXT_SECONDARY,
                    p.muted,
                ),
                Style::new().pad(7.0, 0.0, 7.0, 0.0),
            );
        }
    }
}

/// File rows shown in the Inspector's ARTIFACTS section before the rest are summed up as "+N more".
const MAX_AUX_FILE_ROWS: usize = 8;

/// One file row of the Inspector's ARTIFACTS section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AuxFileRow {
    pub(super) path: PathBuf,
    /// The kind tag: the scan's badge (`MD`, `HTML`, ...) or the index's kind upper-cased (`PLAN`, `DOC`, ...).
    pub(super) badge: String,
    pub(super) label: String,
    pub(super) meta: String,
    /// The file's modification time, for the newest-first order.
    pub(super) when: Option<DateTime<Utc>>,
    /// `true` when a click opens it in Hearth (see [`previewable_in_app`]).
    pub(super) openable: bool,
}

/// Index rows fetched for the Inspector: enough to fill its rows after the scan's duplicates are dropped.
pub(super) const AUX_INDEX_LIMIT: usize = 200;

/// Drops the index rows that name a file the local scan already lists, by core's path key of the real path (links
/// and junctions followed, so an alias does not list a file twice), and lowers the total to match. Runs on the
/// worker thread: following links touches the disk.
pub(super) fn drop_scanned_duplicates(
    mut files: hearth_core::SessionFiles,
    scanned: &[hearth_core::SessionArtifact],
) -> hearth_core::SessionFiles {
    use hearth_core::artifact_scan::normalize_path_key;
    use hearth_core::path_key::canonical_path;
    let keys: HashSet<String> = scanned.iter().map(|a| normalize_path_key(&canonical_path(&a.path))).collect();
    let before = files.rows.len();
    // Index paths are stored canonical already.
    files.rows.retain(|r| !keys.contains(&normalize_path_key(Path::new(&r.path))));
    files.total = files.total.saturating_sub(before - files.rows.len());
    files
}

/// The selected session's file rows, newest first, and how many there are in all: the local scan's artifacts and
/// the index's non-image rows of that session (the worker already dropped the ones the scan lists; another
/// session's row is never shown, even if one slipped into `indexed`).
pub(super) fn aux_file_rows(
    session_id: &str,
    scanned: &[hearth_core::SessionArtifact],
    indexed: &hearth_core::SessionFiles,
    now: DateTime<Utc>,
) -> (Vec<AuxFileRow>, usize) {
    let mut rows = Vec::new();
    for a in scanned {
        let meta = match a.updated_at {
            Some(ts) => format_ago(Some(ts), now),
            None => fmt_bytes(a.size_bytes),
        };
        rows.push(AuxFileRow {
            path: a.path.clone(),
            badge: a.kind.badge().to_string(),
            label: a.name.clone(),
            meta,
            when: a.updated_at,
            openable: previewable_in_app(&a.path),
        });
    }
    let mut index_total = indexed.total;
    for a in &indexed.rows {
        if a.session_id != session_id || a.missing || a.kind.eq_ignore_ascii_case("image") {
            index_total = index_total.saturating_sub(1);
            continue;
        }
        let path = PathBuf::from(&a.path);
        let label = if a.title.trim().is_empty() {
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&a.path)
                .to_string()
        } else {
            a.title.trim().to_string()
        };
        let when = a
            .mtime
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc));
        let meta = match when {
            Some(t) => format_ago(Some(t), now),
            None => fmt_bytes(a.size),
        };
        rows.push(AuxFileRow {
            openable: previewable_in_app(&path),
            path,
            badge: a.kind.to_ascii_uppercase(),
            label,
            meta,
            when,
        });
    }
    // Newest first; files without a time last, in their listed order.
    rows.sort_by(|a, b| b.when.cmp(&a.when));
    let total = scanned.len() + index_total.max(rows.len() - scanned.len());
    (rows, total)
}

/// The ARTIFACTS header: "3 images · 5 files", "5 files", "1 image", or "0 images" when there is nothing.
pub(super) fn aux_artifacts_summary(n_images: usize, n_files: usize) -> String {
    let images = format!("{n_images} image{}", if n_images == 1 { "" } else { "s" });
    let files = format!("{n_files} file{}", if n_files == 1 { "" } else { "s" });
    match (n_images > 0, n_files > 0) {
        (true, true) => format!("{images} · {files}"),
        (false, true) => files,
        _ => images,
    }
}

fn aux_badge_colors(badge: &str, p: &Palette) -> (Color, Color) {
    match badge {
        "MD" | "PLAN" => (p.google, p.google_soft),
        "HTML" => (p.accent, p.ember_soft),
        "JSON" | "DATA" => (p.amber, p.amber_bg),
        "CODE" | "DIAGRAM" => (p.opencode, p.opencode_soft),
        _ => (p.body, p.surface_alt),
    }
}
