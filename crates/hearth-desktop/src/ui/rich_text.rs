//! Draws markdown blocks (`crate::markdown`): text with bold, `code` and links in one paragraph, lists, tables, quotes.
//! Hyperpane's `Paragraph` has one style, so a styled one is wrapped here: words are shaped once when the block is
//! built, and the painter only draws the stored runs. Every block is one node with an exact height, as the feed's
//! virtual scrolling needs.
//!
//! Units: text is measured in screen px (its shaping includes the zoom), node sizes are in 100% units (the zoom pass
//! scales them), so a width goes in times the zoom and a height comes out divided by it.

use super::*;
use crate::markdown::{inline, is_plain, plain, ColumnAlign, Inline, Link, ListItem, Marker, Marks, Span};
use crate::theme::{code_font, prose, zoom, Fonts, TEXT_DISPLAY};
use hyperpane::select::SelectText;
use hyperpane::text::{shape, Font, TextRun};

const INDENT: f32 = 18.0;
const ITEM_GAP: f32 = 4.0;
const CELL_PAD: (f32, f32) = (10.0, 6.0);
const MIN_COL: f32 = 64.0;
const CODE_PAD: f32 = 3.0;

/// How one paragraph of rich text is set.
#[derive(Clone, Copy)]
struct Look {
    font: Font,
    bold: Font,
    code: Font,
    size: f32,
    code_size: f32,
    line: f32,
    ink: Color,
    strong: Color,
    code_fill: Color,
    underline: Color,
    palette: Palette,
}

impl Look {
    fn new(f: &Fonts, p: &Palette, size: f32, ink: Color) -> Self {
        let code_size = if size > TEXT_UI { prose() - 2.0 } else { TEXT_SECONDARY };
        Look {
            font: f.sans,
            bold: f.sans_semi,
            code: code_font(),
            size,
            code_size,
            line: if size > TEXT_UI { LINE_PROSE } else { LINE_UI },
            ink,
            strong: p.ink,
            code_fill: p.surface_alt,
            underline: p.muted,
            palette: *p,
        }
    }

    fn set_in(&self, marks: Marks) -> (Font, f32) {
        match marks {
            Marks { code: true, .. } => (self.code, self.code_size),
            Marks { bold: true, .. } => (self.bold, self.size),
            _ => (self.font, self.size),
        }
    }

    fn shape(&self, marks: Marks, text: &str) -> TextRun {
        let (font, size) = self.set_in(marks);
        shape(font, size, text)
    }

    fn color(&self, marks: Marks) -> Color {
        if let Some(token) = marks.token {
            crate::syntax::token_color(token, &self.palette)
        } else if marks == Marks::default() {
            self.ink
        } else {
            self.strong
        }
    }

    /// The same line height a plain `Paragraph` of this size gets.
    fn line_px(&self) -> f32 {
        (self.font.line_height(self.size) * leading(self.font, self.line)).round()
    }
}

struct Piece {
    x: f32,
    run: TextRun,
    marks: Marks,
}

struct RichLine {
    pieces: Vec<Piece>,
    width: f32,
}

/// Wrapped rich text, in screen px.
struct RichText {
    lines: Vec<RichLine>,
    line_px: f32,
    ascent: f32,
    pad: f32,
    look: Look,
}

/// Text that stays together when lines break: a word, a run of spaces, or a short piece of `code`.
struct Atom {
    text: String,
    marks: Marks,
    space: bool,
}

fn atoms(text: &str, marks: Marks) -> Vec<Atom> {
    let mut out: Vec<Atom> = Vec::new();
    for c in text.chars() {
        match out.last_mut() {
            Some(a) if a.space == (c == ' ') => a.text.push(c),
            _ => out.push(Atom { text: c.to_string(), marks, space: c == ' ' }),
        }
    }
    out
}

/// Wrapped text that is on screen or was a moment ago. A conversation is built anew whenever something in it changes, and
/// nearly all its text is what it was: shaping that again would take most of the time.
#[derive(Default)]
struct Kept {
    now: HashMap<u64, Rc<RichText>>,
    before: HashMap<u64, Rc<RichText>>,
    chars: usize,
    /// How wide words are, and how tall plain paragraphs: a language uses the same words again and again.
    sizes: HashMap<u64, f32>,
}

const KEPT_SIZES: usize = 60_000;

/// `measure`'s answer for `what`, asked once.
fn kept_size(what: impl std::hash::Hash, measure: impl FnOnce() -> f32) -> f32 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let scale = (zoom().to_bits(), hyperpane::text::text_scale().to_bits());
    let key = BuildHasherDefault::<DefaultHasher>::default().hash_one((what, scale));
    if let Some(size) = KEPT.with_borrow(|k| k.sizes.get(&key).copied()) {
        return size;
    }
    let size = measure();
    KEPT.with_borrow_mut(|k| {
        if k.sizes.len() >= KEPT_SIZES {
            k.sizes.clear();
        }
        k.sizes.insert(key, size);
    });
    size
}

/// How much text `now` takes before it becomes `before`, and what was in `before` goes.
const KEPT_CHARS: usize = 400_000;

thread_local! {
    static KEPT: std::cell::RefCell<Kept> = Default::default();
}

/// Everything the wrapped text depends on.
fn key_of(spans: &[Span], look: &Look, width: f32) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let h = &mut DefaultHasher::new();
    for s in spans {
        (&s.text, s.marks).hash(h);
    }
    (look.font, look.bold, look.code).hash(h);
    for n in [look.size, look.code_size, look.line, width, zoom(), hyperpane::text::text_scale()] {
        n.to_bits().hash(h);
    }
    for c in [look.ink, look.strong, look.code_fill, look.underline, look.palette.bg] {
        [c.r, c.g, c.b, c.a].hash(h);
    }
    h.finish()
}

impl RichText {
    /// The text wrapped at `width`: as it was kept, or wrapped now.
    fn kept(spans: &[Span], look: Look, width: f32) -> Rc<Self> {
        let key = key_of(spans, &look, width);
        let found = KEPT.with_borrow(|k| k.now.get(&key).or_else(|| k.before.get(&key)).cloned());
        let rich = found.unwrap_or_else(|| Rc::new(Self::new(spans, look, width)));
        KEPT.with_borrow_mut(|k| {
            if k.now.insert(key, Rc::clone(&rich)).is_none() {
                k.chars += spans.iter().map(|s| s.text.len()).sum::<usize>();
            }
            if k.chars > KEPT_CHARS {
                (k.before, k.chars) = (std::mem::take(&mut k.now), 0);
            }
        });
        rich
    }

    fn new(spans: &[Span], look: Look, width: f32) -> Self {
        let mut t = RichText {
            lines: Vec::new(),
            line_px: look.line_px(),
            ascent: look.font.ascent(look.size),
            pad: ((look.line_px() - look.font.line_height(look.size)) / 2.0).max(0.0),
            look,
        };
        // A text line at a time: "\n" is kept, as in a plain paragraph.
        let mut line: Vec<Span> = Vec::new();
        for s in spans {
            for (k, part) in s.text.split('\n').enumerate() {
                if k > 0 {
                    t.wrap(&line, width);
                    line.clear();
                }
                if !part.is_empty() {
                    line.push(Span { text: part.to_string(), marks: s.marks });
                }
            }
        }
        t.wrap(&line, width);
        t
    }

    fn code_pad(&self, marks: Marks) -> f32 {
        if marks.code {
            2.0 * CODE_PAD * zoom()
        } else {
            0.0
        }
    }

    fn width_of(&self, marks: Marks, text: &str) -> f32 {
        let (font, size) = self.look.set_in(marks);
        kept_size((font, size.to_bits(), text), || shape(font, size, text).width) + self.code_pad(marks)
    }

    fn wrap(&mut self, spans: &[Span], width: f32) {
        let mut all: Vec<Atom> = Vec::new();
        for s in spans {
            if s.marks.code && self.width_of(s.marks, &s.text) <= width {
                all.push(Atom { text: s.text.clone(), marks: s.marks, space: false });
            } else {
                all.extend(atoms(&s.text, s.marks));
            }
        }
        let mut line: Vec<(Marks, String)> = Vec::new();
        let (mut x, mut i) = (0.0f32, 0);
        while i < all.len() {
            if all[i].space {
                x += self.width_of(all[i].marks, &all[i].text);
                line.push((all[i].marks, all[i].text.clone()));
                i += 1;
                continue;
            }
            // Pieces with no space between them ("**bold**,") move to the next line together.
            let end = i + all[i..].iter().take_while(|a| !a.space).count();
            let word: Vec<(Marks, &str)> = all[i..end].iter().map(|a| (a.marks, a.text.as_str())).collect();
            let w: f32 = word.iter().map(|(m, t)| self.width_of(*m, t)).sum();
            if x + w > width + 0.01 && line.iter().any(|(_, t)| !t.trim().is_empty()) {
                self.end_line(&mut line, width);
                x = 0.0;
            }
            if x + w <= width + 0.01 {
                x += w;
                line.extend(word.into_iter().map(|(m, t)| (m, t.to_string())));
            } else {
                x = self.break_word(&word, &mut line, x, width);
            }
            i = end;
        }
        self.end_line(&mut line, width);
    }

    /// A word longer than a line, broken where it no longer fits (a path, a hash).
    fn break_word(&mut self, word: &[(Marks, &str)], line: &mut Vec<(Marks, String)>, mut x: f32, width: f32) -> f32 {
        for (marks, text) in word {
            let chars: Vec<char> = text.chars().collect();
            let mut from = 0;
            while from < chars.len() {
                let fits = |n: usize| self.width_of(*marks, &chars[from..from + n].iter().collect::<String>()) <= width - x;
                let (mut lo, mut hi) = (0, chars.len() - from);
                while lo < hi {
                    let mid = (lo + hi).div_ceil(2);
                    if fits(mid) {
                        lo = mid;
                    } else {
                        hi = mid - 1;
                    }
                }
                // At least one character on an empty line, however narrow it is.
                let n = if lo == 0 && line.is_empty() { 1 } else { lo };
                if n > 0 {
                    let part: String = chars[from..from + n].iter().collect();
                    x += self.width_of(*marks, &part);
                    line.push((*marks, part));
                    from += n;
                }
                if from < chars.len() {
                    self.end_line(line, width);
                    x = 0.0;
                }
            }
        }
        x
    }

    fn end_line(&mut self, line: &mut Vec<(Marks, String)>, width: f32) {
        while line.last().is_some_and(|(_, t)| t.trim().is_empty()) {
            line.pop();
        }
        let parts = std::mem::take(line);
        // Neighbours in one style are shaped again as one run: fewer things to draw, and even spacing. Shaped together
        // they can come out a little wider than their words did, so a line that was just full keeps its words apart.
        let mut merged: Vec<(Marks, String)> = Vec::new();
        for (marks, text) in &parts {
            match merged.last_mut() {
                Some((m, t)) if m == marks => t.push_str(text),
                _ => merged.push((*marks, text.clone())),
            }
        }
        let whole = self.placed(merged);
        self.lines.push(if whole.width > width { self.placed(parts) } else { whole });
    }

    fn placed(&self, parts: Vec<(Marks, String)>) -> RichLine {
        let mut x = 0.0;
        let pieces = parts
            .into_iter()
            .map(|(marks, text)| {
                let run = self.look.shape(marks, &text);
                let pad = self.code_pad(marks);
                let piece = Piece { x: x + pad / 2.0, marks, run };
                x += piece.run.width + pad;
                piece
            })
            .collect();
        RichLine { pieces, width: x }
    }

    /// Where a line begins in a column `w` wide.
    fn left(&self, line: &RichLine, w: f32, align: ColumnAlign) -> f32 {
        match align {
            ColumnAlign::Start => 0.0,
            ColumnAlign::Center => (w - line.width) / 2.0,
            ColumnAlign::End => w - line.width,
        }
    }

    /// Where each line and each of its pieces begins in `text`, which these lines were wrapped from: wrapping only
    /// leaves out the spaces and newlines where a line ends.
    fn offsets(&self, text: &str) -> Vec<(usize, Vec<usize>)> {
        let mut at = 0;
        let mut out = Vec::with_capacity(self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            if line.pieces.is_empty() && i > 0 {
                // A line of which only a tab was left has no newline of its own: words may come before the next one.
                at += text[at..].find('\n').filter(|n| text[at..at + n].trim().is_empty()).map_or(0, |n| n + 1);
            }
            let mut starts = Vec::with_capacity(line.pieces.len());
            for p in &line.pieces {
                let found = text[at..].find(p.run.text.as_str());
                at += found.unwrap_or(0);
                starts.push(at);
                // Never past what matched: that could be the middle of a character.
                at += found.map_or(0, |_| p.run.text.len());
            }
            out.push((starts.first().copied().unwrap_or(at), starts));
        }
        out
    }

    fn width(&self) -> f32 {
        self.lines.iter().map(|l| l.width).fold(0.0, f32::max)
    }

    fn height(&self) -> f32 {
        self.lines.len() as f32 * self.line_px
    }

    /// Draws at (`x`, `y`) in a column `w` wide, leaving out lines outside what is being painted.
    fn paint(&self, c: &mut dyn Canvas, x: f32, y: f32, w: f32, align: ColumnAlign) {
        let z = zoom();
        let seen = c.visible();
        for (i, line) in self.lines.iter().enumerate() {
            let top = y + i as f32 * self.line_px;
            if seen.is_some_and(|v| top > v.bottom() || top + self.line_px < v.y) {
                continue;
            }
            let left = x + self.left(line, w, align);
            let baseline = top + self.pad + self.ascent;
            for p in &line.pieces {
                let at = left + p.x;
                if p.marks.code {
                    let h = p.run.font.line_height(p.run.size / hyperpane::text::text_scale()) + 2.0 * z;
                    let r = Rect::new(at - CODE_PAD * z, top + (self.line_px - h) / 2.0, p.run.width + 2.0 * CODE_PAD * z, h);
                    c.fill_round_rect(r, 4.0 * z, self.look.code_fill);
                }
                c.draw_text(&p.run, at, baseline, self.look.color(p.marks));
                if p.marks.link {
                    c.fill_rect(Rect::new(at, baseline + 2.0 * z, p.run.width, 1.0), self.look.underline);
                }
            }
        }
    }
}

/// One wrapped text of a node: where it is drawn from the node's corner, in screen px, and where its text begins in the
/// node's.
struct Part {
    rich: Rc<RichText>,
    at: Rect,
    align: ColumnAlign,
    from: usize,
    len: usize,
    /// Worked out when text is first selected.
    offsets: std::cell::OnceCell<Vec<(usize, Vec<usize>)>>,
}

/// What a node of rich text tells Hyperpane so its text can be selected: one part, or one for each cell of a table.
struct Selectable {
    text: String,
    parts: Vec<Part>,
    links: Vec<Link>,
}

impl Selectable {
    fn offsets<'a>(&self, p: &'a Part) -> &'a [(usize, Vec<usize>)] {
        p.offsets.get_or_init(|| p.rich.offsets(&self.text[p.from..p.from + p.len]))
    }
}

impl SelectText for Selectable {
    fn text(&self) -> &str {
        &self.text
    }

    fn byte_at(&self, r: Rect, x: f32, y: f32) -> usize {
        let away = |lo: f32, hi: f32, v: f32| (lo - v).max(v - hi).max(0.0);
        let (x, y) = (x - r.x, y - r.y);
        let far = |p: &Part| (away(p.at.y, p.at.bottom(), y), away(p.at.x, p.at.right(), x));
        let near = self.parts.iter().min_by(|a, b| {
            let (a, b) = (far(a), far(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        let Some(p) = near else { return 0 };
        let i = (((y - p.at.y) / p.rich.line_px).floor().max(0.0) as usize).min(p.rich.lines.len().saturating_sub(1));
        let Some(line) = p.rich.lines.get(i) else { return p.from };
        let (start, starts) = &self.offsets(p)[i];
        let x = x - p.at.x - p.rich.left(line, p.at.w, p.align);
        let piece = line.pieces.iter().zip(starts).min_by(|(a, _), (b, _)| {
            away(a.x, a.x + a.run.width, x).total_cmp(&away(b.x, b.x + b.run.width, x))
        });
        let mut at = (p.from + piece.map_or(*start, |(piece, at)| at + piece.run.byte_at(x - piece.x))).min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        at
    }

    fn rects(&self, r: Rect, from: usize, to: usize) -> Vec<Rect> {
        let mut out = Vec::new();
        for p in &self.parts {
            if from >= p.from + p.len || to <= p.from {
                continue;
            }
            let (from, to) = (from.saturating_sub(p.from), to - p.from);
            for (i, (line, (_, starts))) in p.rich.lines.iter().zip(self.offsets(p)).enumerate() {
                let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                for (piece, &at) in line.pieces.iter().zip(starts) {
                    let (a, b) = (from.max(at), to.min(at + piece.run.text.len()));
                    if a < b {
                        lo = lo.min(piece.x + piece.run.x_of(a - at));
                        hi = hi.max(piece.x + piece.run.x_of(b - at));
                    }
                }
                if lo < hi {
                    let x = r.x + p.at.x + p.rich.left(line, p.at.w, p.align) + lo;
                    out.push(Rect::new(x, r.y + p.at.y + i as f32 * p.rich.line_px, hi - lo, p.rich.line_px));
                }
            }
        }
        out
    }

    fn link_at(&self, r: Rect, x: f32, y: f32) -> Option<String> {
        let on = |l: &&Link| self.rects(r, l.from, l.to).iter().any(|b| b.contains(x, y));
        self.links.iter().find(on).map(|l| l.target.clone())
    }
}

thread_local! {
    static TEXT_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What `draw` adds has no link, whatever its text says: for what another PC sent.
pub(super) fn without_links<R>(draw: impl FnOnce() -> R) -> R {
    TEXT_ONLY.set(true);
    let done = draw();
    TEXT_ONLY.set(false);
    done
}

fn read(text: &str) -> Inline {
    let mut read = inline(text);
    if TEXT_ONLY.get() {
        read.links.clear();
        read.spans.iter_mut().for_each(|s| s.marks.link = false);
    }
    read
}

/// Adds `text` as a paragraph filling its parent, wrapped at `width`, and returns its height, both in 100% units: the
/// text's own and `below` it, `at_least` in all. `lead` goes before it when it is copied as an item of a list. Text with no marks is a plain Hyperpane paragraph.
#[allow(clippy::too_many_arguments)]
fn text_node(ui: &mut Ui, parent: Id, text: &str, look: Look, width: f32, below: f32, at_least: f32, lead: &str) -> f32 {
    let Inline { spans, links, .. } = read(text);
    if is_plain(&spans) {
        let said = plain(&spans);
        let para = Paragraph::new(&said, look.font, look.size, look.ink).leading(leading(look.font, look.line));
        let set = (look.font, look.size.to_bits(), look.line.to_bits(), width.to_bits(), &said, "paragraph");
        let h = (kept_size(set, || para_height(&para, width)).ceil() + below).max(at_least);
        // As wide as it was measured: any other width would wrap, and shape, all of it a second time.
        let id = ui.paragraph(parent, para, Style::new().w(Len::Px(width)).h(Len::Px(h)));
        ui.set_selectable(id);
        if !lead.is_empty() {
            ui.set_copied_as(id, lead, "\n");
        }
        return h;
    }
    let (id, h) = rich_node(ui, parent, &spans, links, look, width, below, at_least);
    if !lead.is_empty() {
        ui.set_copied_as(id, lead, "\n");
    }
    h
}

/// Styled spans as one node, and its height.
#[allow(clippy::too_many_arguments)]
fn rich_node(ui: &mut Ui, parent: Id, spans: &[Span], links: Vec<Link>, look: Look, width: f32, below: f32, at_least: f32) -> (Id, f32) {
    let rich = RichText::kept(spans, look, width * zoom());
    let h = ((rich.height() / zoom()).ceil() + below).max(at_least);
    let shown = Rc::clone(&rich);
    let id = ui.custom(
        parent,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| shown.paint(c, r.x, r.y, r.w, ColumnAlign::Start)),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(h)),
    );
    let said = plain(spans);
    ui.set_name(id, &said);
    let at = Rect::new(0.0, 0.0, width * zoom(), rich.height());
    let part = Part { rich, at, align: ColumnAlign::Start, from: 0, len: said.len(), offsets: Default::default() };
    ui.set_selectable_text(id, Rc::new(Selectable { text: said, parts: vec![part], links }));
    (id, h)
}

/// Pre-measured syntax-highlighted code block ready to mount with selectable text (used by the file preview modal).
pub(super) struct HighlightedCode {
    rich: Rc<RichText>,
    text: String,
    width: f32,
    height: f32,
}

impl HighlightedCode {
    pub(super) fn prepare(
        spans: &[crate::syntax::HighlightSpan],
        size: f32,
        p: &Palette,
        f: &Fonts,
        width: f32,
        below: f32,
        at_least: f32,
    ) -> Self {
        let spans: Vec<Span> = spans
            .iter()
            .map(|s| Span { text: s.text.clone(), marks: Marks { token: Some(s.kind), ..Marks::default() } })
            .collect();
        let look = Look { font: code_font(), bold: code_font(), line: LINE_PROSE, ..Look::new(f, p, size, p.ink) };
        let rich = RichText::kept(&spans, look, width * zoom());
        let height = ((rich.height() / zoom()).ceil() + below).max(at_least);
        let text = plain(&spans);
        HighlightedCode { rich, text, width, height }
    }

    pub(super) fn height(&self) -> f32 {
        self.height
    }

    pub(super) fn mount(self, ui: &mut Ui, parent: Id) -> Id {
        let shown = Rc::clone(&self.rich);
        let id = ui.custom(
            parent,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| shown.paint(c, r.x, r.y, r.w, ColumnAlign::Start)),
            Style::new().w(Len::Fill(1.0)).h(Len::Px(self.height)),
        );
        ui.set_name(id, &self.text);
        let at = Rect::new(0.0, 0.0, self.width * zoom(), self.rich.height());
        let part = Part { rich: self.rich, at, align: ColumnAlign::Start, from: 0, len: self.text.len(), offsets: Default::default() };
        ui.set_selectable_text(id, Rc::new(Selectable { text: self.text, parts: vec![part], links: Vec::new() }));
        id
    }
}

/// The text of a code block in its language's colours; returns its height, or `None` when `lang` has none.
pub(super) fn code(ui: &mut Ui, parent: Id, lang: &str, code: &str, p: &Palette, f: &Fonts, width: f32) -> Option<f32> {
    let spans = crate::syntax::highlight_block(lang, code)?;
    let spans: Vec<Span> = spans.into_iter().map(|s| Span { text: s.text, marks: Marks { token: Some(s.kind), ..Marks::default() } }).collect();
    let look = Look { font: code_font(), bold: code_font(), line: LINE_PROSE, ..Look::new(f, p, code_block_size(), p.ink) };
    Some(rich_node(ui, parent, &spans, Vec::new(), look, width, 4.0, 18.0).1)
}

/// Blocks of code are three steps smaller than the text around them.
pub(super) fn code_block_size() -> f32 {
    prose() - 3.0
}

/// A prose paragraph; returns its height.
pub(super) fn paragraph(ui: &mut Ui, parent: Id, text: &str, p: &Palette, f: &Fonts, ink: Color, width: f32) -> f32 {
    text_node(ui, parent, text, Look::new(f, p, prose(), ink), width, 4.0, 20.0, "")
}

pub(super) fn heading(ui: &mut Ui, parent: Id, level: u8, text: &str, p: &Palette, f: &Fonts, width: f32) -> f32 {
    let size = if level == 1 { prose() + (TEXT_DISPLAY - TEXT_PROSE) } else { prose() };
    let look = Look { font: f.sans_semi, ..Look::new(f, p, size, p.ink) };
    let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).pad(0.0, 4.0, 0.0, 0.0));
    let h = text_node(ui, col, text, look, width, 0.0, 0.0, "") + 4.0;
    ui.nodes[col].style.h = Len::Px(h);
    h
}

pub(super) fn quote(ui: &mut Ui, parent: Id, text: &str, p: &Palette, f: &Fonts, width: f32) -> f32 {
    let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).gap(10.0));
    ui.column(row, Style::new().w(Len::Px(2.0)).h(Len::Fill(1.0)).radius(1.0).fill(p.line));
    let h = text_node(ui, row, text, Look::new(f, p, prose(), p.muted), width - 12.0, 0.0, 0.0, "");
    ui.nodes[row].style.h = Len::Px(h);
    h
}

pub(super) fn rule(ui: &mut Ui, parent: Id, p: &Palette) -> f32 {
    let box_ = ui.column(parent, Style::new().w(Len::Fill(1.0)).h(Len::Px(17.0)).pad(0.0, 8.0, 0.0, 8.0));
    ui.column(box_, Style::new().w(Len::Fill(1.0)).h(Len::Px(1.0)).fill(p.line));
    17.0
}

/// A list as one column; returns its height. Wrapped lines line up with their item's text.
pub(super) fn list(ui: &mut Ui, parent: Id, items: &[ListItem], p: &Palette, f: &Fonts, ink: Color, width: f32) -> f32 {
    let look = Look::new(f, p, prose(), ink);
    let line_h = look.line_px() / zoom();
    // Numbers share a column as wide as the widest, so "9." and "10." have their text on one line.
    let widest = items
        .iter()
        .filter_map(|i| if let Marker::Number(n) = &i.marker { Some(unzoom(shape(f.tab, prose(), n).width)) } else { None })
        .fold(0.0, f32::max);
    let marker_w = |m: &Marker| if matches!(m, Marker::Number(_)) { widest.max(10.0) + 8.0 } else { INDENT };
    let col = ui.column(parent, Style::new().w(Len::Fill(1.0)).gap(ITEM_GAP));
    let mut total = ITEM_GAP * items.len().saturating_sub(1) as f32;
    for item in items {
        let depth = item.depth.min(6);
        let (indent, mark_w) = (depth as f32 * INDENT, marker_w(&item.marker));
        let row = ui.row(col, Style::new().w(Len::Fill(1.0)).pad(indent, 0.0, 0.0, 0.0));
        let marker = item.marker.clone();
        let (muted, on, tab) = (p.muted, p.ink, f.tab);
        let number = if let Marker::Number(n) = &marker { Some(shape(tab, prose(), n)) } else { None };
        let (pad, ascent) = (((look.line_px() - look.font.line_height(prose())) / 2.0).max(0.0), look.font.ascent(prose()));
        let name = match &marker {
            Marker::Number(n) => n.clone(),
            Marker::Task(true) => "done".into(),
            Marker::Task(false) => "to do".into(),
            Marker::Bullet => "bullet".into(),
        };
        let id = ui.custom(
            row,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| {
                let (z, mid) = (zoom(), r.y + r.h / 2.0);
                match &marker {
                    Marker::Number(_) => {
                        if let Some(run) = &number {
                            c.draw_text(run, r.right() - 8.0 * z - run.width, r.y + pad + ascent, muted);
                        }
                    }
                    Marker::Bullet if depth % 2 == 0 => {
                        c.fill_round_rect(Rect::new(r.x + 4.0 * z, mid - 2.0 * z, 4.0 * z, 4.0 * z), 2.0 * z, muted)
                    }
                    Marker::Bullet => {
                        c.stroke_round_rect(Rect::new(r.x + 3.5 * z, mid - 2.5 * z, 5.0 * z, 5.0 * z), 2.5 * z, muted, z)
                    }
                    Marker::Task(done) => {
                        let b = Rect::new(r.x, mid - 6.0 * z, 12.0 * z, 12.0 * z);
                        c.stroke_round_rect(b, 3.0 * z, muted, z);
                        if *done {
                            c.line(b.x + 3.0 * z, mid, b.x + 5.2 * z, mid + 2.4 * z, on, 1.5 * z);
                            c.line(b.x + 5.2 * z, mid + 2.4 * z, b.x + 9.0 * z, mid - 2.6 * z, on, 1.5 * z);
                        }
                    }
                }
            }),
            Style::new().w(Len::Px(mark_w)).h(Len::Px(line_h)),
        );
        ui.set_name(id, &name);
        let mark = match &item.marker {
            Marker::Number(n) => format!("{n} "),
            Marker::Task(true) => "- [x] ".into(),
            Marker::Task(false) => "- [ ] ".into(),
            Marker::Bullet => "- ".into(),
        };
        let lead = format!("{}{mark}", "  ".repeat(depth));
        let h = text_node(ui, row, &item.text, look, (width - indent - mark_w).max(40.0), 0.0, line_h, &lead);
        ui.nodes[row].style.h = Len::Px(h);
        total += h;
    }
    ui.nodes[col].style.h = Len::Px(total);
    total
}

/// Column widths that fit `room`: the natural ones when they do, else the widest give way first, down to `floor`.
fn fit_columns(natural: &[f32], room: f32, floor: f32) -> Vec<f32> {
    let total: f32 = natural.iter().sum();
    if total <= room {
        return natural.to_vec();
    }
    let floor = floor.min(room / natural.len().max(1) as f32);
    // The cap every wider column is cut to: raised column by column from the narrowest.
    let mut sorted = natural.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut left = room;
    let mut cap = floor;
    for (i, w) in sorted.iter().enumerate() {
        cap = left / (sorted.len() - i) as f32;
        if *w > cap {
            break;
        }
        left -= w;
    }
    natural.iter().map(|w| w.min(cap.max(floor))).collect()
}

/// Under this a column of words breaks inside them, so the table is written another way.
const READABLE_COL: f32 = 76.0;

/// A table with no room for its columns, as one record for each of its rows: the row's first cell on a line of its
/// own, then each other cell beside its column's name.
fn stacked(rows: &[Vec<String>]) -> Vec<Vec<String>> {
    let Some((head, body)) = rows.split_first() else { return Vec::new() };
    let mut out = Vec::new();
    for row in body {
        out.push(row.first().cloned().into_iter().collect());
        let rest = head.iter().zip(row).skip(1).filter(|(_, cell)| !cell.trim().is_empty());
        out.extend(rest.map(|(name, cell)| vec![name.clone(), cell.clone()]));
    }
    out
}

/// A table as one node, only as wide as it needs; returns its height. `rows[0]` is the header. A row of one cell in
/// a table of more takes the whole width and reads as a header.
pub(super) fn table(ui: &mut Ui, parent: Id, align: &[ColumnAlign], rows: &[Vec<String>], p: &Palette, f: &Fonts, width: f32) -> f32 {
    let z = zoom();
    let (px, py) = (CELL_PAD.0 * z, CELL_PAD.1 * z);
    let body = Look::new(f, p, prose() - 2.0, p.body);
    let head = Look { font: f.sans_semi, ink: p.ink, ..body };
    let records = rows.iter().any(|r| r.len() == 1 && align.len() > 1);
    let whole = |row: usize| align.len() > 1 && rows[row].len() == 1;
    let look = |row: usize| if whole(row) || row == 0 && !records { head } else { body };
    let read: Vec<Vec<Inline>> = rows.iter().map(|r| r.iter().map(|c| read(c)).collect()).collect();
    let mut natural = vec![0.0f32; align.len()];
    for (r, row) in read.iter().enumerate().filter(|(r, _)| !whole(*r)) {
        for (w, cell) in natural.iter_mut().zip(row) {
            *w = w.max(RichText::kept(&cell.spans, look(r), f32::MAX).width().ceil() + 2.0 * px);
        }
    }
    let widths = fit_columns(&natural, width * z, MIN_COL * z);
    let squeezed = widths.iter().zip(&natural).any(|(w, n)| w + 0.5 < *n && *w < READABLE_COL * z);
    if squeezed && align.len() > 2 && rows.len() > 1 {
        return table(ui, parent, &[ColumnAlign::Start; 2], &stacked(rows), p, f, width);
    }
    let all_w: f32 = if records { width * z } else { widths.iter().sum() };
    let of_row = |r: usize| if whole(r) { vec![all_w] } else { widths.clone() };
    let mut placed: Vec<(f32, Vec<f32>, Vec<Rc<RichText>>)> = Vec::new();
    // Copied with a tab between cells and a line for each row, as a spreadsheet takes it.
    let mut text = String::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    let mut y = 0.0;
    for (r, row) in read.iter().enumerate() {
        let widths = of_row(r);
        let cells: Vec<Rc<RichText>> =
            row.iter().zip(&widths).map(|(cell, w)| RichText::kept(&cell.spans, look(r), (w - 2.0 * px).max(1.0))).collect();
        let h = cells.iter().map(|c| c.height()).fold(0.0, f32::max) + 2.0 * py;
        let mut x = 0.0;
        if r > 0 {
            text.push('\n');
        }
        for (i, (((rich, w), a), cell)) in cells.iter().zip(&widths).zip(align).zip(row).enumerate() {
            if i > 0 {
                text.push('\t');
            }
            let said = plain(&cell.spans);
            links.extend(cell.links.iter().map(|l| Link { from: l.from + text.len(), to: l.to + text.len(), target: l.target.clone() }));
            let at = Rect::new(x + px, y + py, w - 2.0 * px, rich.height());
            parts.push(Part { rich: Rc::clone(rich), at, align: *a, from: text.len(), len: said.len(), offsets: Default::default() });
            text.push_str(&said);
            x += w;
        }
        placed.push((y, widths, cells));
        y += h;
    }
    let (total_w, total_h) = (all_w, y);
    let (align, line) = (align.to_vec(), p.line);
    let id = ui.custom(
        parent,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            for (top, widths, cells) in &placed {
                if *top > 0.0 {
                    c.fill_rect(Rect::new(r.x, (r.y + top).round(), r.w, 1.0), line);
                }
                let mut x = r.x;
                for ((cell, w), a) in cells.iter().zip(widths).zip(&align) {
                    cell.paint(c, x + px, r.y + top + py, w - 2.0 * px, *a);
                    x += w;
                }
            }
        }),
        Style::new().w(Len::Px(total_w / z)).h(Len::Px(total_h / z)),
    );
    let said: Vec<String> = read.iter().map(|r| r.iter().map(|c| plain(&c.spans)).collect::<Vec<_>>().join(", ")).collect();
    ui.set_name(id, &format!("Table: {}", said.join("; ")));
    ui.set_selectable_text(id, Rc::new(Selectable { text, parts, links }));
    total_h / z
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{fonts, set_zoom};

    fn look() -> Look {
        Look::new(&fonts(), &DARK, TEXT_PROSE, DARK.body)
    }

    fn at_zoom(z: f32, check: impl Fn()) {
        set_zoom(z);
        hyperpane::text::set_text_scale(z);
        check();
        set_zoom(1.0);
        hyperpane::text::set_text_scale(1.0);
    }

    const LONG: &str = "The **install did finish**, at `02:18`, but my *script* hung afterwards and never relaunched `hearth-desktop.exe --screenshot out`, so [the desktop](https://x.y) was down.";

    #[test]
    fn rich_text_wraps_inside_its_width_at_every_zoom_and_loses_nothing() {
        for z in [0.8, 1.0, 1.5] {
            at_zoom(z, || {
                for w in [120.0, 300.0, 640.0] {
                    let t = RichText::new(&inline(LONG).spans, look(), w * z);
                    assert!(t.width() <= w * z + 1.0, "{} > {} at {z}", t.width(), w * z);
                    assert_eq!(t.height(), t.lines.len() as f32 * t.line_px);
                    let got: String = t.lines.iter().flat_map(|l| l.pieces.iter().map(|p| p.run.text.clone())).collect();
                    let bare = |s: &str| s.replace(' ', "");
                    assert_eq!(bare(&got), bare(&plain(&inline(LONG).spans)));
                }
            });
        }
    }

    fn selectable(rich: RichText, text: String, w: f32) -> Selectable {
        let at = Rect::new(0.0, 0.0, w, rich.height());
        let part = Part { rich: Rc::new(rich), at, align: ColumnAlign::Start, from: 0, len: text.len(), offsets: Default::default() };
        Selectable { text, parts: vec![part], links: Vec::new() }
    }

    #[test]
    fn every_place_in_wrapped_rich_text_is_found_again_from_where_it_is_drawn() {
        let texts = [LONG.to_string(), "first **bold**\n\n  indented `code`  \nlast ñandú".into(), format!("a {} b", "x".repeat(90))];
        for z in [0.8, 1.0, 1.5] {
            at_zoom(z, || {
                for text in &texts {
                    let said = plain(&inline(text).spans);
                    let s = selectable(RichText::new(&inline(text).spans, look(), 260.0 * z), said.clone(), 260.0 * z);
                    let r = Rect::new(40.0, 700.0, 260.0 * z, s.parts[0].rich.height());
                    for (i, c) in said.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                        let boxes = s.rects(r, i, i + c.len_utf8());
                        assert_eq!(boxes.len(), 1, "{c} at {i} of {said:?}");
                        let b = boxes[0];
                        assert_eq!(s.byte_at(r, b.x + 0.1 * b.w, b.y + b.h / 2.0), i, "{c} at {i} of {said:?}, zoom {z}");
                    }
                    assert_eq!(s.rects(r, 0, said.len()).len(), s.parts[0].rich.lines.iter().filter(|l| !l.pieces.is_empty()).count());
                    assert!(s.rects(r, 3, 3).is_empty());
                }
            });
        }
    }

    /// A tab that is all that is left of a line made the places after it wrong, up to the middle of a letter.
    #[test]
    fn a_place_in_wrapped_text_is_never_inside_a_letter() {
        let texts = ["x **a\n\t\u{a0}b**\néé", "**\t\t\u{a0}\u{a0}b c**\nñandú é", "a\t\tb\n\n\té\n\u{a0}\u{3000}日本 **é\t**é"];
        for text in texts {
            let said = plain(&inline(text).spans);
            for w in 4..90 {
                let s = selectable(RichText::new(&inline(text).spans, look(), w as f32), said.clone(), w as f32);
                for (line, (_, starts)) in s.parts[0].rich.lines.iter().zip(s.offsets(&s.parts[0])) {
                    for (piece, &at) in line.pieces.iter().zip(starts) {
                        assert!(said[at..].starts_with(piece.run.text.as_str()), "{:?} at {at} of {said:?}, {w} wide", piece.run.text);
                    }
                }
                let r = Rect::new(0.0, 0.0, w as f32, s.parts[0].rich.height());
                for y in 0..r.h as usize / 8 {
                    assert!(said.is_char_boundary(s.byte_at(r, w as f32 * 0.6, y as f32 * 8.0)));
                }
            }
        }
    }

    #[test]
    fn code_lines_up_in_columns() {
        let look = Look::new(&fonts(), &crate::theme::DARK, 13.0, crate::theme::DARK.ink);
        let code = Marks { code: true, ..Marks::default() };
        let wide = look.shape(code, "mmmm").width;
        for text in ["iiii", "    ", "0.0,", "\u{2502}\u{2500}\u{2514}\u{2518}"] {
            assert!((look.shape(code, text).width - wide).abs() < 0.01, "{text}");
        }
    }

    #[test]
    fn lists_tables_and_code_are_copied_as_they_read() {
        let md = "Some *intro* here.\n\n- one **bold**\n  - inner\n- two\n\n1. first\n2. second\n\n| Name | Size |\n|---|--:|\n| `a.rs` | 12 |\n| b | 7 |\n\n```rust\nlet a = 1;\n\nlet b = 2;\n```\n\nEnd.";
        let mut ui = Ui::new(crate::theme::theme_for(&DARK));
        let list = ui.list(ui.root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
        ui.select_area(list);
        let blocks = crate::format::parse_rich_message(md).blocks;
        super::super::message_render::render_rich_blocks(&mut ui, list, &DARK, &fonts(), &blocks, DARK.body, 600.0);
        ui.size = (640.0, 900.0);
        ui.layout();
        ui.mouse_down(0.5, 1.0, false, false);
        ui.mouse_move(630.0, 890.0);
        ui.mouse_up(630.0, 890.0);
        assert_eq!(
            ui.selected_text().unwrap(),
            "Some intro here.\n\n- one bold\n  - inner\n- two\n1. first\n2. second\n\nName\tSize\na.rs\t12\nb\t7\n\nlet a = 1;\n\nlet b = 2;\n\nEnd."
        );
        // One cell alone, by a double click on it.
        let table = ui.selectable_in(list).into_iter().find(|&n| ui.selectable_text(n).starts_with("Name")).unwrap();
        let r = ui.nodes[table].rect;
        ui.mouse_down(r.x + 14.0, r.bottom() - 10.0, false, true);
        ui.mouse_up(r.x + 14.0, r.bottom() - 10.0);
        assert_eq!(ui.selected_text().as_deref(), Some("b"));
    }

    #[test]
    fn a_link_is_found_where_it_is_drawn_in_text_and_in_a_table() {
        let md = "Read [the docs](https://a.b/docs) first.\n\n| Name | Where |\n|---|--:|\n| x | https://c.d |";
        let mut ui = Ui::new(crate::theme::theme_for(&DARK));
        let list = ui.list(ui.root, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
        ui.select_area(list);
        let blocks = crate::format::parse_rich_message(md).blocks;
        super::super::message_render::render_rich_blocks(&mut ui, list, &DARK, &fonts(), &blocks, DARK.body, 600.0);
        ui.size = (640.0, 400.0);
        ui.layout();
        let mut seen = Vec::new();
        for y in 0..200 {
            for x in 0..160 {
                ui.mouse_move(x as f32 * 4.0, y as f32 * 2.0);
                let link = ui.hovered_link().map(str::to_string);
                if seen.last() != Some(&link) && !seen.contains(&link) {
                    seen.push(link);
                }
            }
        }
        assert_eq!(seen, [None, Some("https://a.b/docs".to_string()), Some("https://c.d".to_string())]);
    }

    #[test]
    fn what_another_pc_sent_has_no_link() {
        let text = "[report](file:///c:/x.md) and https://example.com and `src/main.rs:3`";
        let bare = without_links(|| read(text));
        assert!(bare.links.is_empty() && bare.spans.iter().all(|s| !s.marks.link));
        assert_eq!(plain(&bare.spans), plain(&inline(text).spans));
        assert!(!read(text).links.is_empty(), "only there");
    }

    #[test]
    fn a_word_longer_than_the_line_is_broken_and_a_mark_keeps_its_comma() {
        let t = RichText::new(&inline(&format!("**{}** end", "x".repeat(60))).spans, look(), 100.0);
        assert!(t.lines.len() > 3 && t.width() <= 101.0, "{} lines, {}", t.lines.len(), t.width());
        let narrow = RichText::new(&inline("aaaa bbbb **cccc**, dddd").spans, look(), 90.0);
        for l in &narrow.lines {
            assert_ne!(l.pieces.first().map(|p| p.run.text.trim()), Some(","), "a comma never starts a line");
        }
    }

    #[test]
    fn a_styled_line_is_as_tall_as_a_plain_one() {
        for z in [0.8, 1.0, 1.5] {
            at_zoom(z, || {
                let para = Paragraph::new("one line", fonts().sans, TEXT_PROSE, DARK.body).leading(leading(fonts().sans, LINE_PROSE));
                let rich = RichText::new(&inline("one **line**").spans, look(), 1000.0);
                assert_eq!(rich.height(), para.height_at(1000.0), "at {z}");
            });
        }
    }

    #[test]
    fn columns_keep_their_width_or_the_widest_give_way_first() {
        assert_eq!(fit_columns(&[50.0, 80.0], 200.0, 64.0), [50.0, 80.0]);
        assert_eq!(fit_columns(&[50.0, 400.0, 90.0], 300.0, 64.0), [50.0, 160.0, 90.0]);
        assert_eq!(fit_columns(&[300.0, 300.0], 200.0, 64.0), [100.0, 100.0]);
        let many = fit_columns(&[200.0; 8], 300.0, 64.0);
        assert!(many.iter().sum::<f32>() <= 300.5, "eight columns still fit: {many:?}");
    }

    #[test]
    fn a_table_with_no_room_for_its_columns_is_read_row_by_row() {
        let rows: Vec<Vec<String>> = ["Case|Before|400|1000|2000|After|Note", "Every fact in the answer|22|41|44|46|21|", "Right page|1|2|3|4|5|better now"]
            .iter()
            .map(|r| r.split('|').map(str::to_string).collect())
            .collect();
        let shown = |w: f32| {
            let mut ui = Ui::new(theme_for(&DARK));
            let root = ui.root;
            table(&mut ui, root, &[ColumnAlign::End; 7], &rows, &DARK, &fonts(), w);
            let id = ui.nodes[root].children[0];
            let Len::Px(wide) = ui.nodes[id].style.w else { panic!("fixed width") };
            assert!(wide <= w + 0.5, "{wide} in {w}");
            ui.selectable_text(id).to_string()
        };
        assert!(shown(1200.0).starts_with("Case\tBefore"), "room enough: as written");
        let narrow = shown(260.0);
        assert!(narrow.starts_with("Every fact in the answer\nBefore\t22\n400\t41"), "{narrow}");
        assert!(narrow.contains("After\t21\nRight page\nBefore\t1") && narrow.ends_with("Note\tbetter now"), "no line for an empty cell: {narrow}");
    }

    #[test]
    fn a_wide_table_stays_inside_its_room_at_every_zoom() {
        let row = |s: &str| (0..5).map(|k| format!("{s} **{k}** and some more words")).collect::<Vec<_>>();
        for z in [0.8, 1.0, 1.5] {
            at_zoom(z, || {
                let mut ui = Ui::new(theme_for(&DARK));
                let root = ui.root;
                let h = table(&mut ui, root, &[ColumnAlign::Start; 5], &[row("Head"), row("cell")], &DARK, &fonts(), 300.0);
                let id = ui.nodes[root].children[0];
                let Len::Px(w) = ui.nodes[id].style.w else { panic!("fixed width") };
                assert!(w <= 300.5 && h > 60.0, "{w} x {h} at {z}");
            });
        }
    }
}
