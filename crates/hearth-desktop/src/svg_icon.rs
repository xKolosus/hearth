//! A small SVG drawing as pixels, for the picture of a project. It knows the plain shapes that icons are made of; text,
//! filters, masks and style sheets are left out, and a gradient becomes its mean colour.
//!
//! The file may come from anyone's repository. Nothing in it is fetched, opened or expanded, every count has a limit, and
//! a drawing over a limit is not drawn at all rather than half. Nothing here may panic: a release build would end.

use std::collections::HashMap;
use std::ops::Range;

pub const SVG_MAX_BYTES: usize = 256 * 1024;
const MAX_SHAPES: usize = 256;
/// Of one path, and the points of one polygon.
const MAX_COMMANDS: usize = 2048;
const MAX_GROUPS: usize = 16;
/// Samples looked at for one drawing: a real icon needs a small part of it.
const MAX_WORK: u64 = 64_000_000;
/// Larger pictures than this are not made, whatever is asked.
const MAX_SIDE: u32 = 128;
/// Samples across one pixel, and down it.
const PER_PIXEL: usize = 4;
/// No number in a file may be larger, so that no product of them stops being a number.
const MAX_NUMBER: f64 = 1e9;
/// What `currentColor` is, unless the file says: light, for the dark rail it stands on.
const INK: [f32; 4] = [230.0, 231.0, 236.0, 1.0];
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

type Point = (f64, f64);
type Attrs<'a> = [(&'a str, &'a str)];

/// Straight RGBA of the drawing, as large as fits in `side` by `side`. `None` when it is no SVG, is broken, passes a
/// limit or shows nothing.
pub fn raster_svg(bytes: &[u8], side: u32) -> Option<(u32, u32, Vec<u8>)> {
    if side == 0 || bytes.len() > SVG_MAX_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<svg") {
        return None;
    }
    let gradients = Gradients::read(text);
    let mut tags = Tags { text, at: 0 };
    let root = tags.next()?;
    if root.name != "svg" || root.kind != TagKind::Open || is_hidden(&root.attrs) {
        return None;
    }
    let [left, top, w, h] = view_box(&root.attrs)?;
    let k = side.min(MAX_SIDE) as f64 / w.max(h);
    let (wide, high) = (((w * k).round() as usize).max(1), ((h * k).round() as usize).max(1));
    let mut sheet = Sheet::new(wide * PER_PIXEL, high * PER_PIXEL);
    let (sx, sy) = (sheet.w as f64 / w, sheet.h as f64 / h);
    let mut groups = vec![State::new([sx, 0.0, 0.0, sy, -left * sx, -top * sy]).child(&root.attrs, &gradients)];
    let (mut inside_skipped, mut shapes) = (0usize, 0usize);
    // Ends when the outermost group closes; a file that stops before that is broken.
    while let Some(state) = groups.last().copied() {
        let tag = tags.next()?;
        if tag.kind == TagKind::Close {
            if inside_skipped > 0 {
                inside_skipped -= 1;
            } else {
                groups.pop();
            }
            continue;
        }
        let opens = tag.kind == TagKind::Open;
        if tag.name == "style" && opens && has_style_body(tags.text.get(tags.at..).unwrap_or("")) {
            return None;
        }
        if inside_skipped > 0 {
            inside_skipped += usize::from(opens);
            continue;
        }
        if tag.name == "use" {
            return None;
        }
        let hidden = is_hidden(&tag.attrs);
        if matches!(tag.name, "g" | "a") && !hidden {
            if opens {
                if groups.len() > MAX_GROUPS {
                    return None;
                }
                groups.push(state.child(&tag.attrs, &gradients));
            }
            continue;
        }
        // Whatever stands inside anything else is no part of the drawing: definitions, masks, titles, scripts.
        inside_skipped = usize::from(opens);
        if hidden || !is_shape(tag.name) {
            continue;
        }
        shapes += 1;
        if shapes > MAX_SHAPES {
            return None;
        }
        let state = state.child(&tag.attrs, &gradients);
        let mut outline = Outline::new(state.matrix);
        trace(&tag, (w, h), &mut outline)?;
        sheet.paint(&outline, &state)?;
    }
    let rgba = sheet.pixels();
    rgba.chunks_exact(4).any(|p| p[3] > 0).then_some((wide as u32, high as u32, rgba))
}

// ---- The file's tags -------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagKind {
    Open,
    Close,
    /// Opened and closed in one.
    Empty,
}

struct Tag<'a> {
    name: &'a str,
    attrs: Vec<(&'a str, &'a str)>,
    kind: TagKind,
}

/// The tags in order. Comments, declarations and the text between tags are passed over, so an entity is never expanded.
/// It ends early at a tag that is cut off or badly written.
struct Tags<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let begin = self.at + self.text.get(self.at..)?.find('<')?;
            let rest = self.text.get(begin..)?;
            let past = |end: &str| rest.find(end).map(|i| i + end.len());
            let len = if rest.starts_with("<!--") {
                past("-->")?
            } else if rest.starts_with("<![CDATA[") {
                past("]]>")?
            } else if rest.starts_with("<?") {
                past("?>")?
            } else if rest.starts_with("<!") {
                declaration_len(rest)?
            } else {
                let (tag, len) = read_tag(rest)?;
                self.at = begin + len;
                return Some(tag);
            };
            self.at = begin + len;
        }
    }
}

/// `<!DOCTYPE …>`, with what it declares between square brackets.
fn declaration_len(text: &str) -> Option<usize> {
    let (mut quote, mut depth) = (None, 0usize);
    for (i, b) in text.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => depth += 1,
            (None, b']') => depth = depth.saturating_sub(1),
            (None, b'>') if depth == 0 => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// The tag `text` begins with, and its length.
fn read_tag(text: &str) -> Option<(Tag<'_>, usize)> {
    let bytes = text.as_bytes();
    let spaces = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let word = |mut i: usize| {
        while bytes.get(i).is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>' | b'=')) {
            i += 1;
        }
        i
    };
    let mut kind = if bytes.get(1) == Some(&b'/') { TagKind::Close } else { TagKind::Open };
    let begin = if kind == TagKind::Close { 2 } else { 1 };
    let mut i = word(begin);
    let name = text.get(begin..i)?;
    // "svg:rect" is a rect.
    let name = name.rsplit(':').next().unwrap_or(name);
    let mut attrs = Vec::new();
    loop {
        i = spaces(i);
        match bytes.get(i)? {
            b'>' => return Some((Tag { name, attrs, kind }, i + 1)),
            b'/' => {
                if kind == TagKind::Open {
                    kind = TagKind::Empty;
                }
                i += 1;
            }
            _ => {
                let end = word(i);
                let attr = text.get(i..end)?;
                i = spaces(end);
                if bytes.get(i) != Some(&b'=') {
                    continue;
                }
                i = spaces(i + 1);
                let quote = *bytes.get(i)?;
                if !matches!(quote, b'"' | b'\'') {
                    return None;
                }
                let value = text.get(i + 1..)?;
                let value = value.get(..value.find(quote as char)?)?;
                attrs.push((attr, value));
                i += value.len() + 2;
            }
        }
    }
}

fn get<'a>(attrs: &Attrs<'a>, name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// The attributes, then what `style` says: it wins.
fn props<'a>(attrs: &'a Attrs<'a>) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
    let styles = attrs.iter().filter(|(n, _)| *n == "style");
    let styles = styles.flat_map(|(_, v)| v.split(';').filter_map(|line| line.split_once(':')));
    attrs.iter().copied().chain(styles).map(|(n, v)| (n.trim(), v.trim()))
}

fn is_hidden(attrs: &Attrs) -> bool {
    props(attrs).any(|(n, v)| n == "display" && v == "none")
}

/// True when a `<style>` block holds anything other than whitespace before its closing tag: icons that rely on CSS
/// rules would otherwise lose their colours and paint as dark blobs on the rail.
fn has_style_body(rest: &str) -> bool {
    let end = rest.find("</").unwrap_or(rest.len());
    !rest[..end].trim().is_empty()
}

// ---- Numbers ---------------------------------------------------------------------------------------------------------

/// Reads numbers one after the other, with spaces, commas or nothing between them: "1-.5.5" is three.
struct Numbers<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Numbers<'a> {
    fn new(text: &'a str) -> Numbers<'a> {
        Numbers { text, at: 0 }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    /// The next byte that separates nothing. It is not taken.
    fn peek(&mut self) -> Option<u8> {
        while self.byte(self.at).is_some_and(|b| b.is_ascii_whitespace() || b == b',') {
            self.at += 1;
        }
        self.byte(self.at)
    }

    fn digits(&self, mut at: usize) -> usize {
        while self.byte(at).is_some_and(|b| b.is_ascii_digit()) {
            at += 1;
        }
        at
    }

    fn sign(&self, at: usize) -> usize {
        at + usize::from(matches!(self.byte(at), Some(b'+' | b'-')))
    }

    fn number(&mut self) -> Option<f64> {
        self.peek()?;
        let mut end = self.digits(self.sign(self.at));
        if self.byte(end) == Some(b'.') {
            end = self.digits(end + 1);
        }
        if matches!(self.byte(end), Some(b'e' | b'E')) {
            let from = self.sign(end + 1);
            let to = self.digits(from);
            // "2em" is a 2.
            if to > from {
                end = to;
            }
        }
        let value: f64 = self.text.get(self.at..end)?.parse().ok()?;
        self.at = end;
        (value.abs() <= MAX_NUMBER).then_some(value)
    }

    /// A number, or so many hundredths of `whole`.
    fn length(&mut self, whole: f64) -> Option<f64> {
        let value = self.number()?;
        if self.byte(self.at) != Some(b'%') {
            return Some(value);
        }
        self.at += 1;
        Some(value * whole / 100.0)
    }

    fn point(&mut self) -> Option<Point> {
        Some((self.number()?, self.number()?))
    }

    /// In an arc: one digit, and the next number may follow at once.
    fn flag(&mut self) -> Option<bool> {
        let flag = match self.peek()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.at += 1;
        Some(flag)
    }
}

fn length(text: &str, whole: f64) -> Option<f64> {
    Numbers::new(text).length(whole)
}

/// Left, top, width and height of what is shown.
fn view_box(attrs: &Attrs) -> Option<[f64; 4]> {
    let said = get(attrs, "viewBox").and_then(|text| {
        let mut n = Numbers::new(text);
        Some([n.number()?, n.number()?, n.number()?, n.number()?])
    });
    let size = |name: &str| get(attrs, name).and_then(|text| length(text, 100.0)).unwrap_or(100.0);
    let area = said.unwrap_or_else(|| [0.0, 0.0, size("width"), size("height")]);
    (area[2] >= 1e-6 && area[3] >= 1e-6).then_some(area)
}

// ---- Places ----------------------------------------------------------------------------------------------------------

/// `[a b c d e f]` as in `matrix(…)`.
type Matrix = [f64; 6];

/// First `n`, then `m`.
fn times(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

fn moved(m: Matrix, (x, y): Point) -> Point {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// `None` when any part of it is not understood.
fn transform(text: &str) -> Option<Matrix> {
    let mut all = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut rest = text;
    while let Some((name, after)) = rest.split_once('(') {
        let (inside, after) = after.split_once(')')?;
        rest = after;
        let mut numbers = Numbers::new(inside);
        let first = numbers.number()?;
        let mut more = || numbers.number();
        let step = match name.trim_matches(|c: char| c.is_whitespace() || c == ',') {
            "matrix" => [first, more()?, more()?, more()?, more()?, more()?],
            "translate" => [1.0, 0.0, 0.0, 1.0, first, more().unwrap_or(0.0)],
            "scale" => [first, 0.0, 0.0, more().unwrap_or(first), 0.0, 0.0],
            "rotate" => {
                let (sin, cos) = first.to_radians().sin_cos();
                let (x, y) = (more().unwrap_or(0.0), more().unwrap_or(0.0));
                [cos, sin, -sin, cos, x - cos * x + sin * y, y - sin * x - cos * y]
            }
            "skewX" => [1.0, 0.0, first.to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, first.to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => return None,
        };
        all = times(all, step);
    }
    Some(all)
}

// ---- Colours ---------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Paint {
    Clear,
    Current,
    /// Red, green and blue to 255, and how opaque to 1.
    Ink([f32; 4]),
}

const NAMED: [(&str, u32); 38] = [
    ("black", 0x000000),
    ("white", 0xFFFFFF),
    ("red", 0xFF0000),
    ("orange", 0xFFA500),
    ("yellow", 0xFFFF00),
    ("green", 0x008000),
    ("blue", 0x0000FF),
    ("purple", 0x800080),
    ("gray", 0x808080),
    ("grey", 0x808080),
    ("cyan", 0x00FFFF),
    ("aqua", 0x00FFFF),
    ("magenta", 0xFF00FF),
    ("fuchsia", 0xFF00FF),
    ("lime", 0x00FF00),
    ("navy", 0x000080),
    ("teal", 0x008080),
    ("maroon", 0x800000),
    ("olive", 0x808000),
    ("silver", 0xC0C0C0),
    ("pink", 0xFFC0CB),
    ("brown", 0xA52A2A),
    ("gold", 0xFFD700),
    ("indigo", 0x4B0082),
    ("violet", 0xEE82EE),
    ("crimson", 0xDC143C),
    ("coral", 0xFF7F50),
    ("tomato", 0xFF6347),
    ("orangered", 0xFF4500),
    ("darkorange", 0xFF8C00),
    ("salmon", 0xFA8072),
    ("turquoise", 0x40E0D0),
    ("skyblue", 0x87CEEB),
    ("royalblue", 0x4169E1),
    ("lightgray", 0xD3D3D3),
    ("lightgrey", 0xD3D3D3),
    ("darkgray", 0xA9A9A9),
    ("darkgrey", 0xA9A9A9),
];

fn ink(rgb: u32) -> Paint {
    let part = |shift: u32| ((rgb >> shift) & 0xFF) as f32;
    Paint::Ink([part(16), part(8), part(0), 1.0])
}

/// `None` when it is no colour: what was inherited stays.
fn colour(text: &str) -> Option<Paint> {
    let text = text.trim().to_ascii_lowercase();
    match text.as_str() {
        "none" | "transparent" => return Some(Paint::Clear),
        "currentcolor" => return Some(Paint::Current),
        _ => {}
    }
    if let Some(hex) = text.strip_prefix('#') {
        let digits: Vec<u32> = hex.chars().take(9).map(|c| c.to_digit(16)).collect::<Option<_>>()?;
        let parts: Vec<f32> = match digits.len() {
            3 | 4 => digits.iter().map(|d| (d * 17) as f32).collect(),
            6 | 8 => digits.chunks_exact(2).map(|d| (d[0] * 16 + d[1]) as f32).collect(),
            _ => return None,
        };
        let opaque = parts.get(3).map_or(1.0, |a| a / 255.0);
        return Some(Paint::Ink([parts[0], parts[1], parts[2], opaque]));
    }
    if let Some(inside) = text.strip_prefix("rgba(").or_else(|| text.strip_prefix("rgb(")) {
        // The new way of writing it has a slash before the last.
        let inside = inside.replace('/', " ");
        let mut numbers = Numbers::new(&inside);
        let mut part = || numbers.length(255.0).map(|v| v.clamp(0.0, 255.0) as f32);
        let (r, g, b) = (part()?, part()?, part()?);
        let opaque = numbers.length(1.0).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        return Some(Paint::Ink([r, g, b, opaque]));
    }
    NAMED.iter().find(|(name, _)| *name == text).map(|(_, rgb)| ink(*rgb))
}

/// The gradients of the file, each as one colour: at the size of an icon that is close enough.
struct Gradients<'a> {
    /// The mean colour, and the gradient whose colours it borrows when it has none.
    by_id: HashMap<&'a str, (Option<[f32; 4]>, Option<&'a str>)>,
}

impl<'a> Gradients<'a> {
    fn read(text: &'a str) -> Gradients<'a> {
        let mut by_id = HashMap::new();
        let mut open: Option<(&str, Option<&str>)> = None;
        let (mut sum, mut stops) = ([0f32; 4], 0f32);
        for tag in (Tags { text, at: 0 }) {
            match (tag.name, tag.kind) {
                ("linearGradient" | "radialGradient", kind) => {
                    if let Some((id, link)) = open.take() {
                        by_id.insert(id, ((stops > 0.0).then(|| sum.map(|s| s / stops)), link));
                    }
                    (sum, stops) = ([0.0; 4], 0.0);
                    if kind == TagKind::Close {
                        continue;
                    }
                    let Some(id) = get(&tag.attrs, "id") else { continue };
                    let link = get(&tag.attrs, "href").or_else(|| get(&tag.attrs, "xlink:href"));
                    let link = link.and_then(|to| to.trim().strip_prefix('#'));
                    if kind == TagKind::Empty {
                        by_id.insert(id, (None, link));
                    } else {
                        open = Some((id, link));
                    }
                }
                ("stop", TagKind::Open | TagKind::Empty) => {
                    let (mut paint, mut opaque) = (Paint::Ink(BLACK), 1.0);
                    for (name, value) in props(&tag.attrs) {
                        match name {
                            "stop-color" => paint = colour(value).unwrap_or(paint),
                            "stop-opacity" => opaque = share(value).unwrap_or(opaque),
                            _ => {}
                        }
                    }
                    let one = match paint {
                        Paint::Clear => [0.0; 4],
                        Paint::Current => INK,
                        Paint::Ink(ink) => ink,
                    };
                    (0..3).for_each(|i| sum[i] += one[i]);
                    sum[3] += one[3] * opaque;
                    stops += 1.0;
                }
                _ => {}
            }
        }
        Gradients { by_id }
    }

    fn ink(&self, id: &str) -> Option<[f32; 4]> {
        let (own, link) = self.by_id.get(id)?;
        // One step only: a chain could lead back to itself.
        own.or_else(|| self.by_id.get((*link)?)?.0)
    }

    /// A colour, or `url(#gradient)` with the colour to use without it. Any other address paints nothing.
    fn paint(&self, text: &str) -> Option<Paint> {
        let Some(rest) = text.trim().strip_prefix("url(") else { return colour(text) };
        let (at, instead) = rest.split_once(')')?;
        let id = at.trim_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\'')).strip_prefix('#');
        Some(id.and_then(|id| self.ink(id)).map(Paint::Ink).or_else(|| colour(instead)).unwrap_or(Paint::Clear))
    }
}

/// 0 to 1, or a percentage.
fn share(text: &str) -> Option<f32> {
    length(text, 1.0).map(|v| v.clamp(0.0, 1.0) as f32)
}

/// What a shape takes over from the groups it stands in.
#[derive(Clone, Copy)]
struct State {
    matrix: Matrix,
    fill: Paint,
    stroke: Paint,
    current: [f32; 4],
    width: f64,
    even_odd: bool,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
}

impl State {
    fn new(matrix: Matrix) -> State {
        State {
            matrix,
            fill: Paint::Ink(BLACK),
            stroke: Paint::Clear,
            current: INK,
            width: 1.0,
            even_odd: false,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
        }
    }

    fn child(mut self, attrs: &Attrs, gradients: &Gradients) -> State {
        if let Some(m) = get(attrs, "transform").and_then(transform) {
            self.matrix = times(self.matrix, m);
        }
        // The only one that adds up instead of taking the place of the group's.
        let mut own = 1.0;
        for (name, value) in props(attrs) {
            match name {
                "fill" => self.fill = gradients.paint(value).unwrap_or(self.fill),
                "stroke" => self.stroke = gradients.paint(value).unwrap_or(self.stroke),
                "color" => {
                    if let Some(Paint::Ink(ink)) = colour(value) {
                        self.current = ink;
                    }
                }
                "stroke-width" => self.width = length(value, 100.0).unwrap_or(self.width),
                "fill-rule" if value == "evenodd" => self.even_odd = true,
                "fill-rule" if value == "nonzero" => self.even_odd = false,
                "opacity" => own = share(value).unwrap_or(own),
                "fill-opacity" => self.fill_opacity = share(value).unwrap_or(self.fill_opacity),
                "stroke-opacity" => self.stroke_opacity = share(value).unwrap_or(self.stroke_opacity),
                _ => {}
            }
        }
        self.opacity *= own;
        self
    }

    /// `None` when it would not show.
    fn ink(&self, paint: Paint, opacity: f32) -> Option<[f32; 4]> {
        let [r, g, b, a] = match paint {
            Paint::Clear => return None,
            Paint::Current => self.current,
            Paint::Ink(ink) => ink,
        };
        let a = a * opacity * self.opacity;
        (a > 0.0).then_some([r, g, b, a])
    }
}

// ---- Shapes ----------------------------------------------------------------------------------------------------------

struct Line {
    points: Vec<Point>,
    closed: bool,
}

/// A shape as straight lines, already where they stand on the sheet.
struct Outline {
    matrix: Matrix,
    lines: Vec<Line>,
    /// Where the pen is, in the shape's own units.
    pen: Point,
    /// The next line begins where the pen is.
    lifted: bool,
}

impl Outline {
    fn new(matrix: Matrix) -> Outline {
        Outline { matrix, lines: Vec::new(), pen: (0.0, 0.0), lifted: true }
    }

    fn put(&mut self, (x, y): Point) {
        // Far outside is as good as anywhere outside, and what is no number is left out.
        if let Some(line) = self.lines.last_mut().filter(|_| x.is_finite() && y.is_finite()) {
            line.points.push((x.clamp(-1e7, 1e7), y.clamp(-1e7, 1e7)));
        }
    }

    fn start(&mut self, at: Point) {
        self.lines.push(Line { points: Vec::new(), closed: false });
        self.put(moved(self.matrix, at));
        (self.pen, self.lifted) = (at, false);
    }

    fn lower(&mut self) {
        if self.lifted {
            self.start(self.pen);
        }
    }

    fn line(&mut self, to: Point) {
        self.lower();
        self.put(moved(self.matrix, to));
        self.pen = to;
    }

    fn cubic(&mut self, c1: Point, c2: Point, to: Point) {
        self.lower();
        let [a, b, c, d] = [self.pen, c1, c2, to].map(|p| moved(self.matrix, p));
        let far = |p: Point, q: Point| (q.0 - p.0).hypot(q.1 - p.1);
        let around = far(a, b) + far(b, c) + far(c, d);
        let steps = ((around.sqrt() * 1.5).ceil() as usize).clamp(2, 32);
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let u = 1.0 - t;
            let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            self.put((
                k[0] * a.0 + k[1] * b.0 + k[2] * c.0 + k[3] * d.0,
                k[0] * a.1 + k[1] * b.1 + k[2] * c.1 + k[3] * d.1,
            ));
        }
        self.pen = to;
    }

    fn quadratic(&mut self, c: Point, to: Point) {
        let toward = |p: Point| (p.0 + (c.0 - p.0) * 2.0 / 3.0, p.1 + (c.1 - p.1) * 2.0 / 3.0);
        self.cubic(toward(self.pen), toward(to), to);
    }

    fn close(&mut self) {
        if let Some(line) = self.lines.last_mut() {
            line.closed = true;
        }
        self.lifted = true;
    }

    /// Along an ellipse turned by `turn`, from the angle `from` on for `by`; at most once around.
    fn around(&mut self, centre: Point, (rx, ry): Point, turn: f64, from: f64, by: f64) {
        use std::f64::consts::{FRAC_PI_2, TAU};
        let by = by.clamp(-TAU, TAU);
        let steps = ((by.abs() / FRAC_PI_2 - 1e-9).ceil() as usize).clamp(1, 4);
        let step = by / steps as f64;
        let reach = 4.0 / 3.0 * (step / 4.0).tan();
        let (sin, cos) = turn.sin_cos();
        let at = |x: f64, y: f64| {
            let (x, y) = (x * rx, y * ry);
            (centre.0 + cos * x - sin * y, centre.1 + sin * x + cos * y)
        };
        for i in 0..steps {
            let (s1, c1) = (from + step * i as f64).sin_cos();
            let (s2, c2) = (from + step * (i + 1) as f64).sin_cos();
            self.cubic(at(c1 - reach * s1, s1 + reach * c1), at(c2 + reach * s2, s2 - reach * c2), at(c2, s2));
        }
    }

    /// The arc of a path, from the pen to `to`: SVG 2, appendix B.2.4.
    fn arc(&mut self, (rx, ry): Point, degrees: f64, large: bool, sweep: bool, to: Point) {
        let from = self.pen;
        if from == to {
            return;
        }
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if rx < 1e-9 || ry < 1e-9 {
            return self.line(to);
        }
        let turn = degrees.to_radians();
        let (sin, cos) = turn.sin_cos();
        let (dx, dy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
        // Half the way, seen from a circle of radius 1.
        let (x, y) = ((cos * dx + sin * dy) / rx, (cos * dy - sin * dx) / ry);
        let half = x * x + y * y;
        if half <= 0.0 {
            return self.line(to);
        }
        // Radii too short to reach are made to.
        let grow = half.sqrt().max(1.0);
        (rx, ry) = (rx * grow, ry * grow);
        let (x, y, half) = (x / grow, y / grow, half / (grow * grow));
        let off = ((1.0 - half).max(0.0) / half).sqrt() * if large == sweep { -1.0 } else { 1.0 };
        let (cx, cy) = (off * y, -off * x);
        let centre = (
            cos * cx * rx - sin * cy * ry + (from.0 + to.0) / 2.0,
            sin * cx * rx + cos * cy * ry + (from.1 + to.1) / 2.0,
        );
        let begin = (y - cy).atan2(x - cx);
        let mut by = (-y - cy).atan2(-x - cx) - begin;
        if sweep && by < 0.0 {
            by += std::f64::consts::TAU;
        } else if !sweep && by > 0.0 {
            by -= std::f64::consts::TAU;
        }
        self.around(centre, (rx, ry), turn, begin, by);
        self.pen = to;
    }
}

fn is_shape(name: &str) -> bool {
    matches!(name, "rect" | "circle" | "ellipse" | "line" | "polygon" | "polyline" | "path")
}

/// `None` when it passes a limit. A shape without a size leaves the outline empty.
fn trace(tag: &Tag, (w, h): Point, out: &mut Outline) -> Option<()> {
    let of = |name: &str, whole: f64| get(&tag.attrs, name).and_then(|text| length(text, whole));
    let x = |name: &str| of(name, w).unwrap_or(0.0);
    let y = |name: &str| of(name, h).unwrap_or(0.0);
    match tag.name {
        "rect" => rect(out, (x("x"), y("y")), (x("width"), y("height")), (of("rx", w), of("ry", h))),
        "circle" => ellipse(out, (x("cx"), y("cy")), (x("r"), x("r"))),
        "ellipse" => ellipse(out, (x("cx"), y("cy")), (x("rx"), y("ry"))),
        "line" => {
            out.start((x("x1"), y("y1")));
            out.line((x("x2"), y("y2")));
        }
        "polygon" | "polyline" => {
            let mut numbers = Numbers::new(get(&tag.attrs, "points").unwrap_or(""));
            let mut count = 0;
            while let Some(p) = numbers.point() {
                count += 1;
                if count > MAX_COMMANDS {
                    return None;
                }
                if count == 1 {
                    out.start(p);
                } else {
                    out.line(p);
                }
            }
            if count > 0 && tag.name == "polygon" {
                out.close();
            }
        }
        "path" => return path(get(&tag.attrs, "d").unwrap_or(""), out),
        _ => {}
    }
    Some(())
}

fn ellipse(out: &mut Outline, (cx, cy): Point, (rx, ry): Point) {
    if rx > 0.0 && ry > 0.0 {
        out.start((cx + rx, cy));
        out.around((cx, cy), (rx, ry), 0.0, 0.0, std::f64::consts::TAU);
        out.close();
    }
}

fn rect(out: &mut Outline, (x, y): Point, (w, h): Point, round: (Option<f64>, Option<f64>)) {
    use std::f64::consts::{FRAC_PI_2, PI};
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // One given counts for both.
    let rx = round.0.or(round.1).unwrap_or(0.0).max(0.0).min(w / 2.0);
    let ry = round.1.or(round.0).unwrap_or(0.0).max(0.0).min(h / 2.0);
    let (right, bottom) = (x + w, y + h);
    if rx <= 0.0 || ry <= 0.0 {
        out.start((x, y));
        [(right, y), (right, bottom), (x, bottom)].into_iter().for_each(|p| out.line(p));
        return out.close();
    }
    out.start((x + rx, y));
    out.line((right - rx, y));
    out.around((right - rx, y + ry), (rx, ry), 0.0, -FRAC_PI_2, FRAC_PI_2);
    out.line((right, bottom - ry));
    out.around((right - rx, bottom - ry), (rx, ry), 0.0, 0.0, FRAC_PI_2);
    out.line((x + rx, bottom));
    out.around((x + rx, bottom - ry), (rx, ry), 0.0, FRAC_PI_2, FRAC_PI_2);
    out.line((x, y + ry));
    out.around((x + rx, y + ry), (rx, ry), 0.0, PI, FRAC_PI_2);
    out.close();
}

/// What the smooth curves go on from: the last control point, of a curve of the same kind.
#[derive(Clone, Copy)]
enum Bend {
    None,
    Cubic(Point),
    Quadratic(Point),
}

/// The `d` of a path, as far as it can be read. `None` when it has too many commands.
fn path(d: &str, out: &mut Outline) -> Option<()> {
    let mut numbers = Numbers::new(d);
    let (mut command, mut begin, mut bend) = (0u8, (0.0, 0.0), Bend::None);
    let mut count = 0;
    while let Some(next) = numbers.peek() {
        if next.is_ascii_alphabetic() {
            numbers.at += 1;
            // Nothing can be drawn before the first move.
            if command == 0 && !matches!(next, b'M' | b'm') {
                break;
            }
            command = next;
        } else if matches!(command, 0 | b'Z' | b'z') {
            break;
        }
        count += 1;
        if count > MAX_COMMANDS {
            return None;
        }
        let pen = out.pen;
        let from = if command.is_ascii_lowercase() { pen } else { (0.0, 0.0) };
        if path_step(command, from, &mut numbers, out, &mut begin, &mut bend).is_none() {
            break;
        }
        // More points after a move are lines.
        command = match command {
            b'M' => b'L',
            b'm' => b'l',
            other => other,
        };
    }
    Some(())
}

/// One command of a path; `from` is what its points count from. `None` when it cannot be read.
fn path_step(command: u8, from: Point, numbers: &mut Numbers, out: &mut Outline, begin: &mut Point, bend: &mut Bend) -> Option<()> {
    let pen = out.pen;
    let mirrored = |c: Point| (2.0 * pen.0 - c.0, 2.0 * pen.1 - c.1);
    let before = std::mem::replace(bend, Bend::None);
    let mut point = || numbers.point().map(|p| (from.0 + p.0, from.1 + p.1));
    match command.to_ascii_uppercase() {
        b'M' => {
            *begin = point()?;
            out.start(*begin);
        }
        b'L' => out.line(point()?),
        b'H' => out.line((from.0 + numbers.number()?, pen.1)),
        b'V' => out.line((pen.0, from.1 + numbers.number()?)),
        b'C' => {
            let (c1, c2, to) = (point()?, point()?, point()?);
            out.cubic(c1, c2, to);
            *bend = Bend::Cubic(c2);
        }
        b'S' => {
            let (c2, to) = (point()?, point()?);
            let c1 = if let Bend::Cubic(c) = before { mirrored(c) } else { pen };
            out.cubic(c1, c2, to);
            *bend = Bend::Cubic(c2);
        }
        b'Q' => {
            let (c, to) = (point()?, point()?);
            out.quadratic(c, to);
            *bend = Bend::Quadratic(c);
        }
        b'T' => {
            let to = point()?;
            let c = if let Bend::Quadratic(c) = before { mirrored(c) } else { pen };
            out.quadratic(c, to);
            *bend = Bend::Quadratic(c);
        }
        b'A' => {
            let (radii, turn) = (numbers.point()?, numbers.number()?);
            let (large, sweep) = (numbers.flag()?, numbers.flag()?);
            let to = numbers.point()?;
            out.arc(radii, turn, large, sweep, (from.0 + to.0, from.1 + to.1));
        }
        b'Z' => {
            out.close();
            out.pen = *begin;
        }
        _ => return None,
    }
    Some(())
}

// ---- The sheet -------------------------------------------------------------------------------------------------------

/// The samples of the picture, [`PER_PIXEL`] to a pixel each way.
struct Sheet {
    w: usize,
    h: usize,
    /// Colours already weighed by how opaque they are.
    ink: Vec<[f32; 4]>,
    /// What the shape at hand covers: where a line crosses itself it is no darker.
    covered: Vec<bool>,
    work_left: u64,
}

/// The samples whose centres lie from `from` up to `to`.
fn span(from: f64, to: f64, most: usize) -> Range<usize> {
    let at = |v: f64| ((v - 0.5).ceil().max(0.0) as usize).min(most);
    at(from)..at(to).max(at(from))
}

impl Sheet {
    fn new(w: usize, h: usize) -> Sheet {
        Sheet { w, h, ink: vec![[0.0; 4]; w * h], covered: vec![false; w * h], work_left: MAX_WORK }
    }

    /// `None` once the drawing has cost too much.
    fn spend(&mut self, work: usize) -> Option<()> {
        self.work_left = self.work_left.checked_sub(work as u64)?;
        Some(())
    }

    fn paint(&mut self, outline: &Outline, state: &State) -> Option<()> {
        if let Some(ink) = state.ink(state.fill, state.fill_opacity) {
            self.cover_inside(&outline.lines, state.even_odd)?;
            self.lay(ink);
        }
        let m = state.matrix;
        let half = state.width * (m[0] * m[3] - m[1] * m[2]).abs().sqrt() / 2.0;
        if let Some(ink) = state.ink(state.stroke, state.stroke_opacity).filter(|_| half > 0.0 && half.is_finite()) {
            // Thinner than a sample it would come out as dots.
            let half = half.clamp(0.5, 1e7);
            for line in &outline.lines {
                let next = line.points.iter().skip(1).chain(line.points.first().filter(|_| line.closed));
                for (a, b) in line.points.iter().zip(next) {
                    self.cover_line(*a, *b, half)?;
                }
            }
            self.lay(ink);
        }
        Some(())
    }

    fn cover_inside(&mut self, lines: &[Line], even_odd: bool) -> Option<()> {
        // A line that was left open is closed for the fill.
        let edges = || {
            lines.iter().flat_map(|line| line.points.iter().zip(line.points.iter().skip(1).chain(line.points.first())))
        };
        let count: usize = lines.iter().map(|line| line.points.len()).sum();
        let ys = || lines.iter().flat_map(|line| line.points.iter().map(|p| p.1));
        let rows = span(ys().fold(f64::MAX, f64::min), ys().fold(f64::MIN, f64::max), self.h);
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        for row in rows {
            self.spend(count)?;
            let y = row as f64 + 0.5;
            crossings.clear();
            crossings.extend(edges().filter(|(a, b)| (a.1 > y) != (b.1 > y)).map(|(a, b)| {
                let x = a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1);
                (x, if b.1 > a.1 { 1 } else { -1 })
            }));
            crossings.sort_by(|p, q| p.0.total_cmp(&q.0));
            let mut winding = 0;
            for (i, pair) in crossings.windows(2).enumerate() {
                winding += pair[0].1;
                let inside = if even_odd { i % 2 == 0 } else { winding != 0 };
                if inside {
                    let cols = span(pair[0].0, pair[1].0, self.w);
                    self.spend(cols.len())?;
                    self.covered[row * self.w..][cols].fill(true);
                }
            }
        }
        Some(())
    }

    /// A line with round ends, `half` a width to each side.
    fn cover_line(&mut self, a: Point, b: Point, half: f64) -> Option<()> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        let rows = span(a.1.min(b.1) - half, a.1.max(b.1) + half, self.h);
        let cols = span(a.0.min(b.0) - half, a.0.max(b.0) + half, self.w);
        self.spend(rows.len() * cols.len() + 1)?;
        for row in rows {
            let y = row as f64 + 0.5 - a.1;
            for col in cols.clone() {
                let x = col as f64 + 0.5 - a.0;
                let along = if length > 0.0 { ((x * dx + y * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let (ox, oy) = (x - dx * along, y - dy * along);
                if ox * ox + oy * oy <= half * half {
                    self.covered[row * self.w + col] = true;
                }
            }
        }
        Some(())
    }

    /// Puts `ink` on what is covered, over what was there, and uncovers it.
    fn lay(&mut self, [r, g, b, a]: [f32; 4]) {
        let over = [r * a, g * a, b * a, a];
        for (under, covered) in self.ink.iter_mut().zip(&mut self.covered) {
            if std::mem::take(covered) {
                (0..4).for_each(|i| under[i] = over[i] + under[i] * (1.0 - a));
            }
        }
    }

    fn pixels(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.ink.len() * 4 / (PER_PIXEL * PER_PIXEL));
        for y in (0..self.h).step_by(PER_PIXEL) {
            for x in (0..self.w).step_by(PER_PIXEL) {
                let mut sum = [0f32; 4];
                for row in y..(y + PER_PIXEL).min(self.h) {
                    for sample in &self.ink[row * self.w..][x..(x + PER_PIXEL).min(self.w)] {
                        (0..4).for_each(|i| sum[i] += sample[i]);
                    }
                }
                let opaque = sum[3];
                rgba.extend([sum[0], sum[1], sum[2]].map(|s| if opaque > 0.0 { (s / opaque).round() as u8 } else { 0 }));
                rgba.push((opaque * 255.0 / (PER_PIXEL * PER_PIXEL) as f32).round() as u8);
            }
        }
        rgba
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws what stands inside a square of 32 units, one to a pixel.
    fn draw(inside: &str) -> Option<Vec<u8>> {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">{inside}</svg>"#);
        raster_svg(svg.as_bytes(), 32).map(|(w, h, rgba)| {
            assert_eq!((w, h, rgba.len()), (32, 32, 32 * 32 * 4));
            rgba
        })
    }

    fn at(rgba: &[u8], x: usize, y: usize) -> [u8; 4] {
        rgba[(y * 32 + x) * 4..][..4].try_into().unwrap()
    }

    const TILE: [u8; 4] = [0x10, 0x20, 0x30, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    #[test]
    fn hearths_own_mark_is_drawn_in_its_colours() {
        let (w, h, rgba) = raster_svg(include_bytes!("../../../docs/brand/hearth.svg"), 32).unwrap();
        assert_eq!((w, h, rgba.len()), (32, 32, 32 * 32 * 4));
        assert_eq!(at(&rgba, 2, 16), [0x21, 0x1C, 0x19, 255], "the night tile");
        assert_eq!(at(&rgba, 7, 16), [0xF3, 0xEA, 0xDA, 255], "the front of the letter");
        assert!(at(&rgba, 0, 0)[3] < 128, "its corners are round");
    }

    #[test]
    fn each_kind_of_shape_lands_where_it_should() {
        let rgba = draw(
            r##"<rect width="100%" height="32" rx="8" fill="#102030"/>
            <g transform="translate(16 4)"><circle cx="4" cy="4" r="3" fill="red"/></g>
            <path fill="#0f0" fill-rule="evenodd" d="M4 4h10v10h-10zM7 7h4v4h-4z"/>
            <path d="M4 20a4 4 0 018 0z" style="fill: rgb(255, 255, 255)"/>
            <path stroke="currentColor" stroke-width="2" fill="none" d="M18 20C22 20 26 20 29 20"/>
            <rect x="18" y="24" width="8" height="4" fill="black" opacity=".5"/>"##,
        )
        .unwrap();
        assert_eq!(at(&rgba, 0, 0), CLEAR, "outside the round corner");
        assert_eq!(at(&rgba, 16, 1), TILE);
        assert_eq!(at(&rgba, 20, 8), RED, "moved with its group");
        assert_eq!(at(&rgba, 5, 5), [0, 255, 0, 255]);
        assert_eq!(at(&rgba, 8, 8), TILE, "the hole");
        assert_eq!(at(&rgba, 8, 18), [255; 4], "the arc bends up");
        assert_eq!(at(&rgba, 8, 21), TILE);
        assert_eq!(at(&rgba, 4, 16), TILE, "and is round");
        assert_eq!(at(&rgba, 24, 19), [0xE6, 0xE7, 0xEC, 255], "currentColor is light");
        assert_eq!(at(&rgba, 24, 22), TILE);
        assert_eq!(at(&rgba, 20, 26), [8, 16, 24, 255], "half of black over the tile");
    }

    #[test]
    fn curves_polygons_lines_and_turns_are_understood() {
        let red = |inside: &str, x: usize, y: usize| at(&draw(inside).unwrap(), x, y) == RED;
        assert!(red(r#"<polygon points="2,2 30,2 30,30 2,30" fill="red"/>"#, 16, 16));
        assert!(red(r#"<ellipse cx="16" cy="16" rx="14" ry="4" fill="red"/>"#, 4, 16));
        assert!(!red(r#"<ellipse cx="16" cy="16" rx="14" ry="4" fill="red"/>"#, 16, 4));
        assert!(red(r#"<line x1="4" y1="16" x2="28" y2="16" stroke="red" stroke-width="4"/>"#, 16, 16));
        assert!(red(r#"<polyline points="4 4 4 28 28 28" fill="none" stroke="red" stroke-width="4"/>"#, 4, 16));
        // A bow down, then its mirror up.
        for curve in ["Q8 32 16 16T32 16", "C4 32 12 32 16 16S28 0 32 16"] {
            let wave = draw(&format!(r#"<path fill="red" d="M0 16{curve}"/>"#)).unwrap();
            assert_eq!([at(&wave, 7, 18), at(&wave, 24, 13)], [RED; 2], "{curve}");
            assert_eq!([at(&wave, 7, 13), at(&wave, 24, 18)], [CLEAR; 2], "{curve}");
        }
        assert!(red(r#"<rect x="14" y="2" width="4" height="28" fill="red" transform="rotate(90 16 16)"/>"#, 4, 16));
        assert!(red(r#"<rect width="8" height="8" fill="red" transform="matrix(2 0 0 2 16 16)"/>"#, 30, 30));
        assert!(red(r#"<rect width="1.6e1" height="16" fill="red" transform="translate(16) scale(1)"/>"#, 30, 2));
        // Two squares wound the same way: the inner is a hole only for evenodd.
        let nested = "M2 2h28v28h-28zM10 10h12v12h-12z";
        assert!(red(&format!(r#"<path fill="red" d="{nested}"/>"#), 16, 16));
        assert!(!red(&format!(r#"<path fill="red" fill-rule="evenodd" d="{nested}"/>"#), 16, 16));
    }

    #[test]
    fn numbers_may_touch_and_a_broken_one_ends_the_path() {
        let mut n = Numbers::new("1-.5.5,2e1 3em");
        assert_eq!([(); 5].map(|_| n.number()), [Some(1.0), Some(-0.5), Some(0.5), Some(20.0), Some(3.0)]);
        assert_eq!(n.number(), None);
        for odd in ["NaN", "inf", "-", ".", "", "1e999", "é"] {
            assert_eq!(Numbers::new(odd).number(), None, "{odd}");
        }
        let rgba = draw(r#"<path fill="red" d="M0 0H32V32H0L NaN 5 L 900 900"/>"#).unwrap();
        assert_eq!(at(&rgba, 16, 16), RED, "what came before it is drawn");
    }

    #[test]
    fn colours_are_read_in_every_usual_way() {
        let red = Some(Paint::Ink([255.0, 0.0, 0.0, 1.0]));
        for text in ["red", " RED ", "#f00", "#F00F", "#ff0000", "#ff0000ff", "rgb(255,0,0)", "rgb(100% 0% 0%)", "rgba(255, 0, 0, 1)", "rgb(255 0 0 / 100%)"] {
            assert_eq!(colour(text), red, "{text}");
        }
        assert_eq!(colour("none"), Some(Paint::Clear));
        assert_eq!(colour("currentColor"), Some(Paint::Current));
        for text in ["", "#", "#12", "#ééé", "#1234567890", "rgb(", "rgb(1,2", "nothing"] {
            assert_eq!(colour(text), None, "{text}");
        }
    }

    #[test]
    fn a_gradient_is_its_mean_colour_and_an_address_elsewhere_paints_nothing() {
        let stops = r##"<stop stop-color="#ff0000"/><stop offset="1" style="stop-color:#0000ff"/>"##;
        let square = |fill: &str| format!(r#"<rect width="32" height="32" fill="{fill}"/>"#);
        let defs = format!(r##"<defs><linearGradient id="a">{stops}</linearGradient><radialGradient id="b" xlink:href="#a"/></defs>"##);
        for id in ["a", "b"] {
            let rgba = draw(&(square(&format!("url(#{id})")) + &defs)).unwrap();
            assert_eq!(at(&rgba, 9, 9), [128, 0, 128, 255], "{id}");
        }
        assert_eq!(draw(&square("url(https://example.com/x.svg#a)")), None);
        assert_eq!(draw(&square("url(#gone)")), None);
        assert_eq!(at(&draw(&square("url(#gone) red")).unwrap(), 9, 9), RED);
    }

    #[test]
    fn the_picture_keeps_its_proportions() {
        let wide = br#"<svg viewBox="-10 -10 40 20"><rect x="-10" y="-10" width="40" height="20"/></svg>"#;
        let (w, h, rgba) = raster_svg(wide, 32).unwrap();
        assert_eq!((w, h), (32, 16));
        assert!(rgba.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
        let tall = br#"<svg width="10px" height="1000px"><rect width="10" height="1000"/></svg>"#;
        assert_eq!(raster_svg(tall, 32).map(|(w, h, _)| (w, h)), Some((1, 32)));
    }

    #[test]
    fn a_drawing_that_shows_nothing_gives_nothing() {
        let rect = r#"<rect width="32" height="32"/>"#;
        assert!(draw(rect).is_some());
        assert_eq!(draw(""), None);
        assert_eq!(draw(r#"<rect width="32" height="32" fill="none"/>"#), None);
        assert_eq!(draw(r#"<rect x="50" width="32" height="32"/>"#), None);
        assert_eq!(draw(r#"<rect width="NaN" height="inf"/>"#), None);
        for around in ["defs", "clipPath", "mask", "symbol", "script", "style", "foreignObject", "pattern", "text"] {
            assert_eq!(draw(&format!("<{around}>{rect}</{around}>")), None, "{around}");
        }
        assert_eq!(draw(&format!(r#"<g style="display:none">{rect}</g>"#)), None);
        assert_eq!(draw(r#"<image href="file:///C:/secret.png" width="32" height="32"/>"#), None);
        // Icons that depend on `<use>` or a `<style>` sheet fall back to initials rather than drawing black blobs.
        assert_eq!(draw(&format!(r#"<defs><style>.a{{fill:red}}</style></defs>{rect}"#)), None);
        assert_eq!(draw(&format!(r##"<use href="#a"/>{rect}"##)), None);
        assert!(draw(&format!(r#"<defs><style>  </style></defs>{rect}"#)).is_some());
    }

    #[test]
    fn declarations_and_scripts_are_passed_over() {
        let svg = r#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "ha>"><!ENTITY b "&a;&a;"><!ENTITY f SYSTEM "file:///C:/x">]>
            <!-- <rect width="32" height="32" fill="blue"/> -->
            <svg:svg viewBox="0 0 32 32"><script><![CDATA[ if (1 < 2) "</svg>" ]]></script>&b;&f;
            <svg:rect width="32" height="32" fill="red"><title>&b;</title></svg:rect></svg:svg>"#;
        let (_, _, rgba) = raster_svg(svg.as_bytes(), 32).unwrap();
        assert_eq!(at(&rgba, 16, 16), RED);
    }

    #[test]
    fn a_drawing_over_a_limit_is_refused() {
        let rect = r#"<rect width="32" height="32"/>"#;
        let groups = |n: usize| draw(&("<g>".repeat(n) + rect + &"</g>".repeat(n)));
        assert!(groups(MAX_GROUPS).is_some());
        assert!(groups(MAX_GROUPS + 1).is_none() && groups(20_000).is_none());
        assert!(draw(&rect.repeat(MAX_SHAPES)).is_some());
        assert!(draw(&rect.repeat(MAX_SHAPES + 1)).is_none());
        let path = |n: usize| draw(&format!(r#"<path d="M0 0H32V32{}"/>"#, "h0".repeat(n)));
        assert!(path(MAX_COMMANDS - 3).is_some() && path(MAX_COMMANDS - 2).is_none());
        assert!(draw(&format!(r#"<polygon points="{}"/>"#, "1 1 ".repeat(MAX_COMMANDS + 1))).is_none());
        let padded = |n: usize| raster_svg(format!("<svg>{rect}{}</svg>", " ".repeat(n)).as_bytes(), 32);
        assert!(padded(1000).is_some() && padded(SVG_MAX_BYTES).is_none());
        // Few bytes that would keep it busy for long.
        let thick = format!(r#"<path stroke="red" stroke-width="9999" d="M0 0{}"/>"#, "l1 1".repeat(2000));
        assert!(draw(&thick.repeat(10)).is_none());
    }

    #[test]
    fn nothing_that_is_broken_makes_it_panic() {
        assert!(raster_svg(b"", 32).is_none() && raster_svg(b"<svg>\xFF</svg>", 32).is_none());
        assert!(raster_svg(b"<html><svg><rect width='9' height='9'/></svg></html>", 32).is_none());
        assert!(raster_svg(b"<svg><rect width='9' height='9'/></svg>", 0).is_none());
        for area in ["0 0 0 0", "0 0 -5 9", "0 0 1e-300 1", "NaN 0 1 1"] {
            drop(raster_svg(format!(r#"<svg viewBox="{area}"><rect width="9" height="9"/></svg>"#).as_bytes(), 32));
        }
        // Cut anywhere: a drawing that is not whole is not shown.
        let whole = r##"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "é">]><svg viewBox='0 0 9 9'><!-- é --><g transform="rotate(9)">
            <path d="M1 1a5 5 0 1 1 9 9S1 2 3 4t5 5z" fill="url(#é)" stroke="#fff"/></g></svg>"##;
        assert!(raster_svg(whole.as_bytes(), 32).is_some());
        for cut in 0..whole.len() {
            assert!(raster_svg(&whole.as_bytes()[..cut], 32).is_none(), "cut at {cut}");
        }
        let odd = [
            r#"<path stroke="red" d="M1e9 1e9A1e9 1e-9 1e9 1 1 -1e9 -1e9C1e9 1e9 1e9 1e9 0 0z"/>"#,
            r#"<path stroke="red" d="M0 0A0 0 0 0 0 0 0A1 1 0 0 1 0 0A5 5 0 7 7 1 1"/>"#,
            r#"<path d="zzz"/><path d="M"/><path d="MMM1"/><path d="M1 1é"/><path/>"#,
            r#"<path stroke="red" stroke-width="-5" d="M0 0L9 9"/><path stroke="red" stroke-width="1e9" d="M0 0L9 9"/>"#,
            r#"<g transform="scale(1e9)"><g transform="scale(1e9)"><circle r="1e9" stroke="red"/></g></g>"#,
            r#"<g transform="scale(0)"><circle r="9" stroke="red"/></g><g transform="skewX(90)"><circle r="9"/></g>"#,
            r#"<g transform="matrix(1"><circle r="9"/></g><g transform="fly(1)"><circle r="9"/></g>"#,
            r#"<rect width="1e999" height="-1"/><rect width="9" height="9" rx="-3" ry="1e9"/>"#,
            r#"<polygon/><polygon points="1"/><polyline points="1 1" stroke="red"/>"#,
            r#"</g></g></g>"#,
            r##"<linearGradient id="a" href="#a"/><rect width="9" height="9" fill="url(#a)"/>"##,
            r#"<rect style=";;:;fill:;fill" fill="url(" stroke="url(#" width="9" height="9"/>"#,
        ];
        odd.iter().for_each(|inside| drop(draw(inside)));
    }
}
