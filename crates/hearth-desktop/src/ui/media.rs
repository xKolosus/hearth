#[allow(unused_imports)]
use super::*;

impl RelayUiState {
    fn ensure_thumb_worker(&mut self) {
        if self.thumb_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<PathBuf>();
        let (res_tx, res_rx) = mpsc::channel::<(PathBuf, Option<DecodedThumb>)>();
        thread::spawn(move || {
            while let Ok(path) = req_rx.recv() {
                let decoded = decode_thumbnail_bytes(&path);
                if res_tx.send((path, decoded)).is_err() {
                    break;
                }
            }
        });
        self.thumb_req_tx = Some(req_tx);
        self.thumb_res_rx = Some(res_rx);
    }

    fn insert_thumb(&mut self, path: PathBuf, decoded: Option<Rc<Image>>) {
        if self.thumbs.len() >= MAX_THUMB_CACHE && !self.thumbs.contains_key(&path) {
            self.thumbs.clear();
            self.thumbs_shared.borrow_mut().clear();
        }
        self.thumbs_shared
            .borrow_mut()
            .insert(path.clone(), decoded.clone());
        self.thumbs.insert(path, decoded);
    }

    /// Requests a thumbnail without blocking the UI thread (unless `thumb_sync_mode` is enabled).
    pub fn request_thumbnail(&mut self, path: &Path) {
        if self.thumbs.contains_key(path) || self.thumbs_pending.contains(path) {
            return;
        }
        if self.thumb_sync_mode {
            self.load_thumbnail(path);
            return;
        }
        self.ensure_thumb_worker();
        let pb = path.to_path_buf();
        self.thumbs_pending.insert(pb.clone());
        if let Some(tx) = &self.thumb_req_tx {
            let _ = tx.send(pb);
        }
    }

    pub fn has_pending_thumbnails(&self) -> bool {
        !self.thumbs_pending.is_empty()
    }

    /// Drains any thumbnails decoded by the background worker and marks their canvases dirty
    /// without rebuilding the view. Returns true if any thumbnail arrived.
    pub fn drain_thumbnails(&mut self, ui: &mut Ui, ids: &Ids) -> bool {
        let mut arrived: Vec<(PathBuf, Option<DecodedThumb>)> = Vec::new();
        if let Some(rx) = &self.thumb_res_rx {
            while let Ok(item) = rx.try_recv() {
                arrived.push(item);
            }
        }
        if arrived.is_empty() {
            return false;
        }
        let mut dirty_paths: HashSet<PathBuf> = HashSet::new();
        for (path, decoded) in arrived {
            self.thumbs_pending.remove(&path);
            let img = decoded
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            self.insert_thumb(path.clone(), img);
            dirty_paths.insert(path);
        }
        for (canvas_id, path) in ids
            .feed_thumb_canvases
            .iter()
            .chain(ids.aux_thumb_canvases.iter())
            .chain(ids.gallery_thumb_canvases.iter())
            .chain(ids.composer_thumb_canvases.iter())
        {
            if dirty_paths.contains(path) {
                ui.mark_dirty(*canvas_id);
            }
        }
        true
    }

    /// Synchronously decodes all pending thumbnails (used by `--screenshot` offscreen capture).
    pub fn preload_thumbnails_sync(&mut self, ui: &mut Ui, ids: &Ids) {
        let pending: Vec<PathBuf> = self.thumbs_pending.drain().collect();
        for path in pending {
            let img = decode_thumbnail_bytes(&path)
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            self.insert_thumb(path, img);
        }
        for (canvas_id, _) in ids
            .feed_thumb_canvases
            .iter()
            .chain(ids.aux_thumb_canvases.iter())
            .chain(ids.gallery_thumb_canvases.iter())
            .chain(ids.composer_thumb_canvases.iter())
        {
            ui.mark_dirty(*canvas_id);
        }
    }

    pub(super) fn load_thumbnail(&mut self, path: &Path) {
        if self.thumbs.contains_key(path) {
            return;
        }
        let decoded = decode_thumbnail_bytes(path)
            .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
        self.insert_thumb(path.to_path_buf(), decoded);
    }


    // -------------------------------------------------------------------------
    // Full-Detail Image Lightbox with Related-Images Prev / Next Navigation
    // -------------------------------------------------------------------------
    fn ensure_lightbox_worker(&mut self) {
        if self.lightbox_req_tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<(u64, PathBuf)>();
        let (res_tx, res_rx) = mpsc::channel::<LightboxResponse>();
        thread::spawn(move || {
            while let Ok((req_id, path)) = req_rx.recv() {
                let decoded = decode_lightbox_bytes(&path);
                if res_tx.send(LightboxResponse { req_id, decoded }).is_err() {
                    break;
                }
            }
        });
        self.lightbox_req_tx = Some(req_tx);
        self.lightbox_res_rx = Some(res_rx);
    }

    pub fn open_lightbox(
        &mut self,
        ui: &mut Ui,
        ids: &Ids,
        images: Vec<PathBuf>,
        index: usize,
    ) {
        if images.is_empty() {
            return;
        }
        let clamped = index.min(images.len() - 1);
        self.lightbox_open = true;
        {
            let mut lb = self.lightbox.borrow_mut();
            lb.images = images;
            lb.index = clamped;
            lb.decoded = None;
        }
        ui.set_visible(ids.workspace_body, false);
        ui.set_visible(ids.lightbox_view, true);
        self.load_current_lightbox_image(ui, ids);
        ui.damage_all();
    }

    pub fn close_lightbox(&mut self, ui: &mut Ui, ids: &Ids) {
        if !self.lightbox_open {
            return;
        }
        self.lightbox_open = false;
        {
            // Immediately release full-res RGBA buffer when closing lightbox
            let mut lb = self.lightbox.borrow_mut();
            lb.decoded = None;
            lb.images.clear();
            lb.loading = false;
        }
        ui.set_visible(ids.lightbox_view, false);
        ui.set_visible(ids.workspace_body, true);
        ui.damage_all();
    }

    pub fn step_lightbox(&mut self, ui: &mut Ui, ids: &Ids, delta: isize) {
        if !self.lightbox_open {
            return;
        }
        let len = self.lightbox.borrow().images.len();
        if len <= 1 {
            return;
        }
        {
            let mut lb = self.lightbox.borrow_mut();
            lb.index = (lb.index as isize + delta).rem_euclid(len as isize) as usize;
            lb.decoded = None;
        }
        self.load_current_lightbox_image(ui, ids);
        ui.damage_all();
    }

    pub fn current_lightbox_path(&self) -> Option<PathBuf> {
        let lb = self.lightbox.borrow();
        lb.images.get(lb.index).cloned()
    }

    fn load_current_lightbox_image(&mut self, ui: &mut Ui, ids: &Ids) {
        let (path, idx, total, req_id) = {
            let mut lb = self.lightbox.borrow_mut();
            let Some(p) = lb.images.get(lb.index).cloned() else {
                return;
            };
            lb.req_id = lb.req_id.wrapping_add(1);
            lb.loading = true;
            (p, lb.index, lb.images.len(), lb.req_id)
        };
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image");
        ui.set_text(ids.lightbox_title, &format!("{fname}  ·  {}", path.display()));
        ui.set_text(ids.lightbox_counter, &format!("{} / {total}", idx + 1));
        ui.set_visible(ids.btn_lightbox_prev, total > 1);
        ui.set_visible(ids.btn_lightbox_next, total > 1);

        if self.thumb_sync_mode {
            let decoded = decode_lightbox_bytes(&path)
                .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
            let mut lb = self.lightbox.borrow_mut();
            lb.decoded = decoded;
            lb.loading = false;
            ui.mark_dirty(ids.lightbox_canvas);
            return;
        }
        self.ensure_lightbox_worker();
        if let Some(tx) = &self.lightbox_req_tx {
            let _ = tx.send((req_id, path));
        }
        ui.mark_dirty(ids.lightbox_canvas);
    }

    pub fn drain_lightbox(&mut self, ui: &mut Ui, ids: &Ids) -> bool {
        let mut latest: Option<LightboxResponse> = None;
        if let Some(rx) = &self.lightbox_res_rx {
            while let Ok(r) = rx.try_recv() {
                latest = Some(r);
            }
        }
        let Some(resp) = latest else {
            return false;
        };
        let mut lb = self.lightbox.borrow_mut();
        if lb.req_id != resp.req_id {
            return false;
        }
        lb.loading = false;
        lb.decoded = resp
            .decoded
            .map(|t| Rc::new(Image::premultiplied(t.width, t.height, t.rgba)));
        if let Some(img) = &lb.decoded {
            if let Some(path) = lb.images.get(lb.index) {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("image");
                ui.set_text(
                    ids.lightbox_title,
                    &format!("{fname} ({}×{})  ·  {}", img.width, img.height, path.display()),
                );
            }
        }
        drop(lb);
        ui.mark_dirty(ids.lightbox_canvas);
        true
    }
}

pub(super) fn decode_lightbox_bytes(path: &Path) -> Option<DecodedThumb> {
    let bytes = read_safe_image_bytes(path)?;
    let img = decode_image_any(path, &bytes)?;
    let t = if img.width > 1920 || img.height > 1080 {
        hyperpane::image::thumbnail(&img, 1920, 1080)
    } else {
        img
    };
    Some(DecodedThumb {
        width: t.width,
        height: t.height,
        rgba: t.rgba,
    })
}


fn read_safe_image_bytes(path: &Path) -> Option<Vec<u8>> {
    // S1: never read UNC / remote paths automatically from transcripts.
    if !crate::format::is_safe_local_path(path) {
        return None;
    }
    // S7: stat before reading and enforce 32 MB cap so panic=abort can never OOM.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_FILE_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

fn png_dimensions_within_cap(bytes: &[u8]) -> bool {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return false;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as u64;
    w > 0 && h > 0 && w.saturating_mul(h) <= MAX_IMAGE_PIXELS
}

pub(super) fn decode_thumbnail_bytes(path: &Path) -> Option<DecodedThumb> {
    let bytes = read_safe_image_bytes(path)?;
    let img = decode_image_any(path, &bytes)?;
    let t = hyperpane::image::thumbnail(&img, 280, 160);
    Some(DecodedThumb {
        width: t.width,
        height: t.height,
        rgba: t.rgba,
    })
}

/// The image types [`decode_image_any`] decodes (JPEG through zune-jpeg, PNG through Hyperpane): thumbnails and the
/// lightbox show these, and only these open in the lightbox. WebP, GIF and SVG are not among them.
pub(super) const DECODABLE_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

/// `true` when the extension is one [`decode_image_any`] decodes.
pub(super) fn is_decodable_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| DECODABLE_IMAGE_EXTENSIONS.iter().any(|d| e.eq_ignore_ascii_case(d)))
}

pub(super) fn decode_image_any(path: &Path, bytes: &[u8]) -> Option<Image> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "jpg" || ext == "jpeg" {
        let mut decoder = zune_jpeg::JpegDecoder::new(bytes);
        decoder.decode_headers().ok()?;
        let info = decoder.info()?;
        let (w, h) = (info.width as u64, info.height as u64);
        if w == 0 || h == 0 || w.saturating_mul(h) > MAX_IMAGE_PIXELS {
            return None;
        }
        let pixels = decoder.decode().ok()?;
        let px = usize::try_from(w.saturating_mul(h)).ok()?;
        let rgba: Vec<u8> = if pixels.len() == px.saturating_mul(3) {
            pixels
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect()
        } else if pixels.len() == px.saturating_mul(4) {
            pixels
        } else if pixels.len() == px {
            pixels.iter().flat_map(|&g| [g, g, g, 255]).collect()
        } else {
            return None;
        };
        return Some(Image::new(w as u32, h as u32, rgba));
    }
    if !png_dimensions_within_cap(bytes) {
        return None;
    }
    hyperpane::image::decode_png(bytes).ok()
}
