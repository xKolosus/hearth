//! The small picture of each project: the one the person chose, else the icon found in its folder, else its initials on a
//! calm tile. Files are looked for and read on a thread of their own; until one is in, the initials stand there.

use crate::theme::{fonts, TEXT_HEADER};
use hyperpane::canvas::{Canvas, Color, Image, Rect};
use hyperpane::text;
use hyperpane::widgets::{Id, Kind, Style, Ui};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Kept at twice the size of the largest place it is drawn in.
const SIDE: u32 = 32;
/// A file bigger than this is no icon. One the person chose may be a photo.
const FOUND_BYTES: u64 = 2 * 1024 * 1024;
const CHOSEN_BYTES: u64 = 16 * 1024 * 1024;
const FOUND_PIXELS: u64 = 1_048_576;
const PIXELS: u64 = 16_000_000;

/// Where a project's picture comes from.
#[derive(Clone, PartialEq)]
struct Source {
    folder: Option<PathBuf>,
    chosen: Option<PathBuf>,
}

/// Straight RGBA: an `Image` cannot cross threads.
type Pixels = (u32, u32, Vec<u8>);

struct Entry {
    /// `None` once it has to be read again.
    source: Option<Source>,
    image: Option<Image>,
    waits: bool,
}

type Worker = (Sender<(String, Source)>, Receiver<(String, Source, Option<Pixels>)>);

/// The pictures by project, its name in lowercase.
pub struct ProjectIcons {
    made: Rc<RefCell<HashMap<String, Entry>>>,
    /// The places they are drawn in, painted again when their picture comes in.
    places: RefCell<Vec<(Id, String)>>,
    worker: RefCell<Option<Worker>>,
    /// Reads at once, on this thread: for tests.
    sync: bool,
}

impl ProjectIcons {
    pub fn new(sync: bool) -> ProjectIcons {
        ProjectIcons { made: Default::default(), places: Default::default(), worker: Default::default(), sync }
    }

    /// Puts the picture of `project` in `parent`, `size` wide and high. `folder` is where the project is, `chosen` the
    /// image the person picked. It says nothing to a screen reader: the project's name stands beside it.
    pub fn add(&self, ui: &mut Ui, parent: Id, project: &str, folder: Option<&Path>, chosen: Option<&Path>, size: f32) -> Id {
        let key = project.to_lowercase();
        self.want(&key, Source { folder: folder.map(Path::to_path_buf), chosen: chosen.map(Path::to_path_buf) });
        let (made, of, name) = (Rc::clone(&self.made), key.clone(), project.to_string());
        let id = ui.custom(
            parent,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| match made.borrow().get(&of).and_then(|e| e.image.as_ref()) {
                Some(image) => {
                    let k = (r.w / image.width as f32).min(r.h / image.height as f32);
                    let (w, h) = (image.width as f32 * k, image.height as f32 * k);
                    c.draw_image(image, Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h));
                }
                None => draw_initials(c, r, &name),
            }),
            Style::new().size(size, size),
        );
        self.places.borrow_mut().push((id, key));
        id
    }

    /// The list they stand in is about to be built again.
    pub fn forget_places(&self) {
        self.places.borrow_mut().clear();
    }

    /// Reads the picture of `project` again when it is next drawn, though its path is the same.
    pub fn read_again(&self, project: &str) {
        if let Some(entry) = self.made.borrow_mut().get_mut(&project.to_lowercase()) {
            entry.source = None;
            entry.waits = false;
        }
    }

    /// One is still being looked for.
    pub fn is_waiting(&self) -> bool {
        self.made.borrow().values().any(|e| e.waits)
    }

    /// Takes in what was read since. True when a picture on screen changed.
    pub fn drain(&self, ui: &mut Ui) -> bool {
        let came: Vec<_> = self.worker.borrow().as_ref().map(|(_, done)| done.try_iter().collect()).unwrap_or_default();
        let mut changed = false;
        for (key, source, pixels) in came {
            let mut made = self.made.borrow_mut();
            // One chosen since then has its own answer on the way.
            let Some(entry) = made.get_mut(&key).filter(|e| e.source.as_ref() == Some(&source)) else { continue };
            entry.waits = false;
            if entry.image.is_none() && pixels.is_none() {
                continue;
            }
            entry.image = pixels.map(image);
            drop(made);
            for (id, _) in self.places.borrow().iter().filter(|(_, of)| *of == key) {
                if matches!(ui.nodes.get(*id).map(|n| &n.kind), Some(Kind::Paint(_))) {
                    ui.mark_dirty(*id);
                    changed = true;
                }
            }
        }
        changed
    }

    /// The old picture stays until the new one is in.
    fn want(&self, key: &str, source: Source) {
        let mut made = self.made.borrow_mut();
        let entry = made.entry(key.to_string()).or_insert(Entry { source: None, image: None, waits: false });
        if entry.source.as_ref() == Some(&source) {
            return;
        }
        entry.source = Some(source.clone());
        if source.folder.is_none() && source.chosen.is_none() {
            (entry.image, entry.waits) = (None, false);
        } else if self.sync {
            entry.image = load(&source).map(image);
        } else {
            entry.waits = self.send(key.to_string(), source);
        }
    }

    /// Whether an answer will come.
    fn send(&self, key: String, source: Source) -> bool {
        let mut worker = self.worker.borrow_mut();
        if worker.is_none() {
            let (ask, asked) = channel::<(String, Source)>();
            let (tell, told) = channel();
            let begun = std::thread::Builder::new().name("project-icons".into()).spawn(move || {
                for (key, source) in asked {
                    let pixels = load(&source);
                    if tell.send((key, source, pixels)).is_err() {
                        return;
                    }
                }
            });
            *worker = begun.is_ok().then_some((ask, told));
        }
        worker.as_ref().is_some_and(|(ask, _)| ask.send((key, source)).is_ok())
    }
}

/// Whether Hearth can draw this file. Reads it: not on the window's thread.
pub fn can_show(path: &Path) -> bool {
    read_chosen(path).is_some()
}

fn image((w, h, rgba): Pixels) -> Image {
    Image::premultiplied(w, h, rgba)
}

fn load(source: &Source) -> Option<Pixels> {
    source.chosen.as_deref().and_then(read_chosen).or_else(|| find(source.folder.as_deref()?))
}

fn read_chosen(path: &Path) -> Option<Pixels> {
    if !crate::format::is_safe_local_path(path) {
        return None;
    }
    decode(&read_up_to(path, CHOSEN_BYTES)?, PIXELS).map(shrink)
}

/// The icon in a project's own folder. From a worktree or a folder inside it, that is the repository's main folder.
fn find(folder: &Path) -> Option<Pixels> {
    if !crate::format::is_safe_local_path(folder) {
        return None;
    }
    let main = hearth_core::repo::main_folder(folder).filter(|main| crate::format::is_safe_local_path(main));
    let root = main.unwrap_or_else(|| folder.to_path_buf());
    let name = root.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    places_to_look(&name).iter().find_map(|at| {
        let pixels = decode(&read_up_to(&inside(&root, at)?, FOUND_BYTES)?, FOUND_PIXELS)?;
        // A wordmark would be a line at this size.
        let (long, short) = (pixels.0.max(pixels.1), pixels.0.min(pixels.1));
        (long <= short * 2).then(|| shrink(pixels))
    })
}

fn places_to_look(name: &str) -> Vec<String> {
    let fixed = |all: &[&str]| all.iter().map(|at| at.to_string()).collect::<Vec<_>>();
    let mut all = vec![format!("assets/{name}-32.png")];
    all.extend(fixed(&["assets/icon-32.png", "assets/icon.png", "assets/logo.png"]));
    all.extend([format!("assets/{name}-icon.png"), format!("assets/{name}.png")]);
    all.extend(fixed(&["public/favicon.png", "app/icon.png", "icon.png", "logo.png", "docs/icon.png"]));
    all.push(format!("assets/{name}.svg"));
    all.extend(fixed(&["assets/icon.svg", "assets/logo.svg", "public/favicon.svg", "app/icon.svg"]));
    all.extend(fixed(&["icon.svg", "logo.svg", "favicon.svg"]));
    all.push(format!("docs/brand/{name}-night.svg"));
    all.push(format!("docs/brand/{name}.svg"));
    all.push("docs/icon.svg".into());
    all.extend(fixed(&["public/favicon.ico", "app/favicon.ico", "favicon.ico", "assets/icon.ico"]));
    all.push(format!("assets/{name}.ico"));
    all
}

/// `at` under `root`, unless a link on the way leads somewhere else.
fn inside(root: &Path, at: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in Path::new(at).components() {
        let Component::Normal(part) = part else { return None };
        path.push(part);
        if std::fs::symlink_metadata(&path).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    Some(path)
}

fn read_up_to(path: &Path, most: u64) -> Option<Vec<u8>> {
    let about = std::fs::metadata(path).ok()?;
    if !about.is_file() || about.len() == 0 || about.len() > most {
        return None;
    }
    let mut bytes = Vec::with_capacity(about.len() as usize);
    std::fs::File::open(path).ok()?.take(most).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// PNG, JPEG, SVG, or an ICO that holds PNGs, told by how the file begins and not by its name.
fn decode(bytes: &[u8], max_pixels: u64) -> Option<Pixels> {
    if is_markup(bytes) {
        return crate::svg_icon::raster_svg(bytes, SIDE);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return decode_jpeg(bytes, max_pixels);
    }
    let png = if bytes.starts_with(&[0, 0, 1, 0]) { png_in_ico(bytes)? } else { bytes };
    let (w, h) = png_size(png)?;
    if w == 0 || h == 0 || w as u64 * h as u64 > max_pixels {
        return None;
    }
    let image = hyperpane::image::decode_png(png).ok()?;
    Some((image.width, image.height, image.rgba))
}

/// Whether it begins as an SVG does: with a tag, a comment or a declaration. No other kind of picture does, and
/// `raster_svg` refuses markup that is no SVG.
fn is_markup(bytes: &[u8]) -> bool {
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    text.iter().take(256).find(|b| !b.is_ascii_whitespace()) == Some(&b'<')
}

fn decode_jpeg(bytes: &[u8], max_pixels: u64) -> Option<Pixels> {
    let mut decoder = zune_jpeg::JpegDecoder::new(bytes);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    let n = w as u64 * h as u64;
    if n == 0 || n > max_pixels {
        return None;
    }
    let pixels = decoder.decode().ok()?;
    let rgba: Vec<u8> = match pixels.len() / n as usize {
        1 => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        3 => pixels.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        4 => pixels,
        _ => return None,
    };
    (rgba.len() as u64 == n * 4).then_some((w, h, rgba))
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

/// The smallest PNG of an ICO that fills [`SIDE`], else the largest.
fn png_in_ico(bytes: &[u8]) -> Option<&[u8]> {
    let count = u16::from_le_bytes(bytes.get(4..6)?.try_into().ok()?).min(64) as usize;
    let number = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
    let frames = (0..count).filter_map(|i| {
        let line = 6 + i * 16;
        let (len, start) = (number(line + 8)?, number(line + 12)?);
        let png = bytes.get(start..start.checked_add(len)?)?;
        Some((png_size(png)?.0, png))
    });
    frames.min_by_key(|(w, _)| if *w >= SIDE { (0, *w) } else { (1, u32::MAX - w) }).map(|(_, png)| png)
}

/// Down to [`SIDE`], each pixel the mean of those it covers. Weighed by how opaque they are, so that what is under a clear
/// edge does not colour it.
fn shrink((w, h, rgba): Pixels) -> Pixels {
    let k = (SIDE as f32 / w as f32).min(SIDE as f32 / h as f32);
    if k >= 1.0 {
        return (w, h, rgba);
    }
    let (tw, th) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    // The source pixels under each target one, with the share of each.
    let spans = |from: u32, to: u32| -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        let span = |i: u32| -> Vec<(usize, f32)> {
            let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(from as f32));
            (a as u32..(b.ceil() as u32).min(from)).map(|x| (x as usize, (b.min(x as f32 + 1.0) - a.max(x as f32)).max(0.0))).collect()
        };
        (0..to).map(span).collect()
    };
    let (across, down) = (spans(w, tw), spans(h, th));
    let mut small = Vec::with_capacity((tw * th * 4) as usize);
    for rows in &down {
        for cols in &across {
            let (mut sum, mut opaque, mut all) = ([0f32; 3], 0f32, 0f32);
            for &(y, sy) in rows {
                for &(x, sx) in cols {
                    let p = &rgba[(y * w as usize + x) * 4..][..4];
                    let share = sx * sy;
                    let weight = share * p[3] as f32;
                    (0..3).for_each(|i| sum[i] += p[i] as f32 * weight);
                    opaque += weight;
                    all += share;
                }
            }
            small.extend(sum.map(|s| if opaque > 0.0 { (s / opaque).round() as u8 } else { 0 }));
            small.push(if all > 0.0 { (opaque / all).round() as u8 } else { 0 });
        }
    }
    (tw, th, small)
}

/// The first letters of the first two words of a name: "kolosus-site" is KS, "hearth" is H.
fn initials(name: &str) -> String {
    let mut found = String::new();
    let mut before = ' ';
    for c in name.chars() {
        let begins = c.is_alphanumeric() && (!before.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase()));
        if begins && found.chars().count() < 2 {
            // One letter each: some have a capital of two ("ß").
            found.extend(c.to_uppercase().next());
        }
        before = c;
    }
    if found.is_empty() { "?".into() } else { found }
}

/// Dim tiles with light letters, all at home on the charcoal of the window.
const TONES: [(u32, u32); 8] = [
    (0x2A2F3A, 0xA9B8D6),
    (0x2B3331, 0xA3C4B4),
    (0x352E29, 0xD2B096),
    (0x322B36, 0xC0A9CF),
    (0x34322A, 0xC9C08F),
    (0x28323A, 0x98BFD0),
    (0x36292D, 0xD3A3AD),
    (0x2C2C34, 0xB4B7C4),
];

/// Always the same for a name, on every PC and in every version.
fn tone(name: &str) -> (u32, u32) {
    let hash = name.to_lowercase().bytes().fold(0x811C_9DC5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    TONES[(hash >> 16) as usize % TONES.len()]
}

fn draw_initials(c: &mut dyn Canvas, r: Rect, name: &str) {
    let (fill, ink) = tone(name);
    c.fill_round_rect(r, r.h * 0.25, Color::hex(fill));
    let letters = initials(name);
    let mut run = text::shape(fonts().sans_semi, TEXT_HEADER, &letters);
    // Never smaller than the smallest text there is: a second letter that does not fit is left out.
    if run.width > r.w * 0.88 {
        run = text::shape(fonts().sans_semi, TEXT_HEADER, &letters.chars().take(1).collect::<String>());
    }
    // Capitals stand 0.7 of the size high.
    c.draw_text(&run, r.x + (r.w - run.width) / 2.0, r.y + r.h / 2.0 + run.size * 0.35, Color::hex(ink));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform_os::write_png;
    use std::time::{Duration, Instant};

    /// A folder that is gone after the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("hearth_project_icons_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        /// A square of one colour at `at`.
        fn paint(&self, at: &str, side: u32, ink: [u8; 4]) -> PathBuf {
            let path = self.0.join(at);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            write_png(&path, side, side, &ink.repeat((side * side) as usize)).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const RED: [u8; 4] = [200, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 200, 255];

    fn colour(found: Option<Pixels>) -> Option<[u8; 4]> {
        found.map(|(_, _, rgba)| rgba[..4].try_into().unwrap())
    }

    fn window() -> Ui {
        Ui::new(crate::theme::theme_for(&crate::theme::DARK))
    }

    fn drawn(icons: &ProjectIcons, project: &str) -> Option<[u8; 4]> {
        icons.made.borrow().get(project).and_then(|e| e.image.as_ref()).map(|i| i.straight_rgba()[..4].try_into().unwrap())
    }

    #[test]
    fn a_name_gives_one_or_two_capitals_and_always_the_same_tone() {
        for (name, want) in [("hearth", "H"), ("kolosus-site", "KS"), ("loreDesign", "LD"), ("a_b_c", "AB"), ("árbol", "Á"), ("--", "?"), ("3d.viewer", "3V")] {
            assert_eq!(initials(name), want, "{name}");
        }
        assert_eq!(tone("Hearth"), tone("hearth"));
        let kinds: std::collections::HashSet<_> = ["hearth", "lore", "parrots", "gatafy", "hyperpane", "kolosus-site"].map(tone).into();
        assert!(kinds.len() >= 3, "names differ in tone: {}", kinds.len());
    }

    #[test]
    fn the_icon_in_the_folder_is_found_in_order_and_made_small() {
        let dir = Folder::new("order");
        assert!(find(&dir.0).is_none());
        dir.paint("docs/icon.png", 40, BLUE);
        assert_eq!(colour(find(&dir.0)), Some(BLUE));
        dir.paint("assets/icon.png", 128, RED);
        let (w, h, rgba) = find(&dir.0).unwrap();
        assert_eq!((w, h, rgba.len()), (SIDE, SIDE, (SIDE * SIDE * 4) as usize));
        assert_eq!(rgba[..4], RED, "assets before docs");
    }

    #[test]
    fn a_file_that_is_too_big_broken_or_a_wordmark_is_passed_over() {
        let dir = Folder::new("odd");
        dir.paint("logo.png", 32, BLUE);
        std::fs::create_dir_all(dir.0.join("assets")).unwrap();
        std::fs::write(dir.0.join("assets/icon-32.png"), b"\x89PNG\r\n\x1a\nnot really").unwrap();
        std::fs::write(dir.0.join("assets/icon.png"), vec![0u8; FOUND_BYTES as usize + 1]).unwrap();
        write_png(&dir.0.join("assets/logo.png"), 120, 20, &RED.repeat(120 * 20)).unwrap();
        assert_eq!(colour(find(&dir.0)), Some(BLUE));
        assert!(inside(&dir.0, "../logo.png").is_none());
    }

    #[test]
    fn an_ico_gives_the_png_that_fits_and_a_cut_one_gives_nothing() {
        let dir = Folder::new("ico");
        let frames = [(16, RED), (48, BLUE), (128, RED)].map(|(side, ink)| std::fs::read(dir.paint("frame.png", side, ink)).unwrap());
        let mut ico = vec![0, 0, 1, 0, 3, 0];
        let mut start = 6 + 16 * 3;
        for png in &frames {
            ico.extend([0u8; 8]);
            ico.extend((png.len() as u32).to_le_bytes());
            ico.extend((start as u32).to_le_bytes());
            start += png.len();
        }
        frames.iter().for_each(|png| ico.extend(png));
        std::fs::create_dir_all(dir.0.join("public")).unwrap();
        std::fs::write(dir.0.join("public/favicon.ico"), &ico).unwrap();
        assert_eq!(colour(find(&dir.0)), Some(BLUE), "48 is the smallest that fills 32");
        for cut in [3, 5, 20, 53, 60] {
            assert!(decode(&ico[..cut], FOUND_PIXELS).is_none(), "cut at {cut}");
        }
        ico[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&ico, FOUND_PIXELS).is_some(), "a place outside the file is passed over");
    }

    /// A drawing filled with one colour, `w` by `h`.
    fn drawing(dir: &Folder, at: &str, (w, h): (u32, u32), ink: &str) -> PathBuf {
        let path = dir.0.join(at);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // As some editors write it: a mark for the encoding, a declaration and a comment before the drawing.
        let begin = "\u{FEFF}\r\n<?xml version=\"1.0\"?>\n<!-- made by hand -->\n";
        std::fs::write(&path, format!(r#"{begin}<svg viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" fill="{ink}"/></svg>"#)).unwrap();
        path
    }

    #[test]
    fn an_svg_is_found_after_the_pngs_and_a_chosen_one_wins() {
        let dir = Folder::new("svg");
        // A wordmark and a page that is no drawing are passed over.
        drawing(&dir, "assets/logo.svg", (120, 20), "#c80000");
        std::fs::write(dir.0.join("assets/icon.svg"), "<html><body>404</body></html>").unwrap();
        assert!(find(&dir.0).is_none());
        drawing(&dir, "public/favicon.svg", (24, 24), "#0000c8");
        let (w, h, rgba) = find(&dir.0).unwrap();
        assert_eq!((w, h, rgba.len()), (SIDE, SIDE, (SIDE * SIDE * 4) as usize));
        assert!(rgba.chunks_exact(4).all(|p| p == BLUE));
        let mine = drawing(&dir, "mine/red.svg", (24, 24), "#c80000");
        assert!(can_show(&mine) && !can_show(&dir.0.join("assets/icon.svg")));
        assert_eq!(colour(load(&Source { folder: Some(dir.0.clone()), chosen: Some(mine) })), Some(RED));
        // A drawing comes before an old .ico, and after any PNG.
        std::fs::write(dir.0.join("public/favicon.ico"), b"\0\0\x01\0").unwrap();
        assert_eq!(colour(find(&dir.0)), Some(BLUE));
        dir.paint("docs/icon.png", 32, RED);
        assert_eq!(colour(find(&dir.0)), Some(RED));
    }

    #[test]
    fn what_is_under_a_clear_edge_does_not_colour_it() {
        // Clear white beside opaque red, two to one.
        let line = [[255, 255, 255, 0], RED].concat().repeat(32);
        let (w, h, small) = shrink((64, 64, line.repeat(64)));
        assert_eq!((w, h), (32, 32));
        assert_eq!(small[..4], [200, 0, 0, 128]);
        assert_eq!(shrink((8, 8, RED.repeat(64))).0, 8, "never made bigger");
    }

    #[test]
    fn the_chosen_picture_wins_and_a_broken_one_falls_back_to_the_folder() {
        let dir = Folder::new("chosen");
        dir.paint("icon.png", 32, BLUE);
        let mine = dir.paint("mine/red.png", 64, RED);
        let source = |chosen: &Path| Source { folder: Some(dir.0.clone()), chosen: Some(chosen.to_path_buf()) };
        assert_eq!(colour(load(&source(&mine))), Some(RED));
        assert_eq!(colour(load(&source(&dir.0.join("gone.png")))), Some(BLUE));
        assert!(can_show(&mine) && !can_show(&dir.0));
        assert!(!can_show(Path::new(r"\\server\share\icon.png")), "a path to another PC is not opened");
    }

    #[test]
    fn a_picture_comes_in_behind_the_initials_and_a_late_one_is_dropped() {
        let dir = Folder::new("late");
        dir.paint("icon.png", 32, BLUE);
        let mine = dir.paint("mine.png", 32, RED);
        let (mut ui, icons) = (window(), ProjectIcons::new(false));
        let root = ui.root;
        icons.add(&mut ui, root, "Orchard", Some(&dir.0), None, 16.0);
        assert!(icons.is_waiting() && drawn(&icons, "orchard").is_none(), "its initials stand there meanwhile");
        // Another is chosen before the first is in.
        icons.add(&mut ui, root, "Orchard", Some(&dir.0), Some(&mine), 14.0);
        let begun = Instant::now();
        while icons.is_waiting() && begun.elapsed() < Duration::from_secs(20) {
            icons.drain(&mut ui);
            assert_ne!(drawn(&icons, "orchard"), Some(BLUE), "the first answer is no longer wanted");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(drawn(&icons, "orchard"), Some(RED));
        // Gone from the list, its place is not painted again.
        icons.forget_places();
        assert!(!icons.drain(&mut ui));
    }

    #[test]
    fn a_changed_file_is_read_again_only_when_asked() {
        let dir = Folder::new("again");
        let mine = dir.paint("mine.png", 32, RED);
        let (mut ui, icons) = (window(), ProjectIcons::new(true));
        let root = ui.root;
        icons.add(&mut ui, root, "orchard", None, Some(&mine), 16.0);
        dir.paint("mine.png", 32, BLUE);
        icons.add(&mut ui, root, "orchard", None, Some(&mine), 16.0);
        assert_eq!(drawn(&icons, "orchard"), Some(RED));
        icons.read_again("Orchard");
        icons.add(&mut ui, root, "orchard", None, Some(&mine), 16.0);
        assert_eq!(drawn(&icons, "orchard"), Some(BLUE));
        icons.add(&mut ui, root, "orchard", None, None, 16.0);
        assert_eq!(drawn(&icons, "orchard"), None, "back to its initials");
    }
}
