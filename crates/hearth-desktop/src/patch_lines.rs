//! A unified patch as the diff panel draws it: every line classified (added, removed, context, hunk header, file
//! header), and a long patch cut at [`SHOWN_LINES`] until the user asks for all of it, so a huge diff never builds a
//! huge view by surprise.
//!
//! Also how a long line is wrapped to the width of its list, for patches and for files: a line becomes one or more rows
//! ([`WrappedCodeLine`]), and [`fit_list`] keeps a virtual list's rows, place and selection right when that width, the
//! zoom or the lines change.

use crate::syntax::{highlight_line, HighlightSpan, SyntaxLang, TokenKind};
use crate::theme::{fonts, ghost_btn, Palette, SCROLL_CLEARANCE};
use hyperpane::canvas::Color;
use hyperpane::text::{shape, text_scale, Font};
use hyperpane::widgets::{Id, Kind, Style, Ui};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// How many lines a patch shows before "Show all".
pub const SHOWN_LINES: usize = 2_000;

/// Spaces a tab is drawn as (the fonts draw no tab).
const TAB: &str = "    ";

/// One line takes at most so many rows: a file written on a single line stays a short stretch of the list.
pub const MAX_WRAP_ROWS: usize = 24;

/// At most so many characters of a line are drawn and coloured, wrapped or not: more than any window shows of it.
const MAX_LINE_CHARS: usize = 4_000;

/// What stands where the rest of a line is left out.
const CUT: char = '\u{2026}';

/// However narrow its list, a row holds about so many characters.
const MIN_ROW_CHARS: f32 = 8.0;

/// Colours are kept for so many lines, a few screens of them.
const KEPT_COLOURS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// `diff --git`, `index`, `---`/`+++`, mode and rename lines: which file, not what changed.
    FileHeader,
    /// `@@ -1,3 +1,4 @@`: where the lines below sit.
    Hunk,
    Added,
    Removed,
    Context,
    /// `\ No newline at end of file`.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchLine {
    pub kind: LineKind,
    pub text: String,
}

impl PatchLine {
    /// The text as drawn: tabs as spaces, and never empty, so the row keeps its height.
    pub fn display(&self) -> String {
        let text = self.text.replace('\t', TAB);
        if text.is_empty() {
            " ".to_string()
        } else {
            text
        }
    }

    /// The sign that stands before the code ("+", "-" or a space); `None` for the lines that hold no code.
    pub fn prefix(&self) -> Option<&'static str> {
        match self.kind {
            LineKind::Added if self.text.starts_with('+') => Some("+"),
            LineKind::Removed if self.text.starts_with('-') => Some("-"),
            LineKind::Context if self.text.is_empty() || self.text.starts_with(' ') => Some(" "),
            _ => None,
        }
    }

    /// Whether it is a line of the file, to be highlighted, and not something git says about it.
    pub fn is_code(&self) -> bool {
        matches!(self.kind, LineKind::Added | LineKind::Removed | LineKind::Context)
    }

    /// The text as drawn, without its sign.
    pub fn code(&self) -> String {
        let mut text = self.display();
        if self.prefix().is_some() {
            text.remove(0);
        }
        text
    }
}

/// Classifies a `git diff` patch line by line. The header lines of a file are only read as headers before its first
/// hunk, since inside a hunk a removed line may itself start with `--- `.
pub fn classify(patch: &str) -> Vec<PatchLine> {
    let mut in_header = false;
    patch
        .lines()
        .map(|text| {
            let kind = if text.starts_with("diff ") {
                in_header = true;
                LineKind::FileHeader
            } else if text.starts_with("@@") {
                in_header = false;
                LineKind::Hunk
            } else if in_header {
                LineKind::FileHeader
            } else if text.starts_with('+') {
                LineKind::Added
            } else if text.starts_with('-') {
                LineKind::Removed
            } else if text.starts_with('\\') {
                LineKind::Note
            } else {
                LineKind::Context
            };
            PatchLine { kind, text: text.to_string() }
        })
        .collect()
}

/// One file's patch, classified, and whether it is still cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchView {
    lines: Vec<PatchLine>,
    cut: bool,
}

impl PatchView {
    pub fn new(patch: &str) -> PatchView {
        let lines = classify(patch);
        let cut = lines.len() > SHOWN_LINES;
        PatchView { lines, cut }
    }

    /// The lines to draw: the first [`SHOWN_LINES`] while cut, else all.
    pub fn shown(&self) -> &[PatchLine] {
        if self.cut {
            &self.lines[..SHOWN_LINES]
        } else {
            &self.lines
        }
    }

    pub fn is_cut(&self) -> bool {
        self.cut
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The patch of one file that git compares as a whole (a picture, a font): it only says that the two differ.
    pub fn is_binary(&self) -> bool {
        let headers = self.lines.iter().all(|l| l.kind == LineKind::FileHeader);
        let files = self.lines.iter().filter(|l| l.text.starts_with("diff ")).count();
        headers && files == 1 && self.lines.iter().any(|l| l.text.starts_with("Binary files "))
    }

    /// Shows every line. True when that changed what is shown.
    pub fn show_all(&mut self) -> bool {
        std::mem::replace(&mut self.cut, false)
    }

    /// What the bar under a cut patch says ("Showing the first 2,000 of 12,345 lines."); `None` when not cut.
    pub fn cut_note(&self) -> Option<String> {
        self.is_cut().then(|| format!("Showing the first {} of {} lines.", grouped(SHOWN_LINES), grouped(self.total())))
    }
}

/// The width a list has for its lines, and how wide each character is, in the same unit.
#[derive(Clone, Copy)]
pub struct Fit<'a> {
    pub width: f32,
    pub char_w: &'a dyn Fn(char) -> f32,
}

/// One row on screen: a whole line, or one piece of a line that was too long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedCodeLine {
    /// The number beside the row; `None` when it goes on with the line above.
    pub line_no: Option<usize>,
    /// The line it belongs to, counted from 0.
    pub source_index: usize,
    /// Which bytes of that line it shows (of a patch: after its sign, tabs as spaces).
    pub bytes: Range<usize>,
    /// What is drawn: those bytes, and "\u{2026}" where the rest of the line is left out.
    pub text: String,
    pub continuation: bool,
}

impl WrappedCodeLine {
    /// The row's text cut where its colour changes. `tokens` are of its whole line, so a string or a comment keeps its
    /// colour on every row. `None` is text without a token: the "\u{2026}", or all of it when nothing was highlighted.
    pub fn pieces(&self, tokens: &[(Range<usize>, TokenKind)]) -> Vec<(&str, Option<TokenKind>)> {
        let mut out = Vec::new();
        let mut done = 0;
        for (span, kind) in tokens {
            let from = span.start.max(self.bytes.start);
            let to = span.end.min(self.bytes.end);
            if from >= to {
                continue;
            }
            let (from, to) = (from - self.bytes.start, to - self.bytes.start);
            if let Some(text) = self.text.get(from..to) {
                out.push((text, Some(*kind)));
                done = to;
            }
        }
        if let Some(rest) = self.text.get(done..).filter(|t| !t.is_empty()) {
            out.push((rest, None));
        }
        out
    }
}

/// Where each token of a highlighted line stands in it.
pub fn token_ranges(spans: &[HighlightSpan]) -> Vec<(Range<usize>, TokenKind)> {
    let mut at = 0;
    spans
        .iter()
        .map(|s| {
            let from = at;
            at += s.text.len();
            (from..at, s.kind)
        })
        .collect()
}

/// The rows of a file's lines. Without a width each line is one row, as it is when wrapping is off.
pub fn wrap_code_lines(lines: &[String], fit: Option<Fit>) -> Vec<WrappedCodeLine> {
    let mut rows = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        push_rows(&mut rows, i, line, fit);
    }
    rows
}

/// The rows of a patch's lines, which leave room for the sign on every row.
pub fn wrap_patch_lines(lines: &[PatchLine], fit: Option<Fit>) -> Vec<WrappedCodeLine> {
    let mut rows = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let sign = line.prefix().and_then(|s| s.chars().next());
        let fit = fit.map(|f| Fit { width: f.width - sign.map_or(0.0, f.char_w), ..f });
        push_rows(&mut rows, i, &line.code(), fit);
    }
    rows
}

fn push_rows(rows: &mut Vec<WrappedCodeLine>, source_index: usize, line: &str, fit: Option<Fit>) {
    let drawn = drawn_part(line);
    let (pieces, left_out) = match fit {
        Some(fit) => wrap_text(drawn, fit),
        None => (std::iter::once(0..drawn.len()).collect(), false),
    };
    let last = pieces.len() - 1;
    let cut = left_out || drawn.len() < line.len();
    for (n, bytes) in pieces.into_iter().enumerate() {
        let mut text = drawn[bytes.clone()].to_string();
        if n == last && cut {
            text.push(CUT);
        }
        let line_no = (n == 0).then_some(source_index + 1);
        rows.push(WrappedCodeLine { line_no, source_index, bytes, text, continuation: n > 0 });
    }
}

/// A line up to [`MAX_LINE_CHARS`].
fn drawn_part(line: &str) -> &str {
    match line.char_indices().nth(MAX_LINE_CHARS) {
        Some((at, _)) => &line[..at],
        None => line,
    }
}

/// Cuts `text` into pieces as wide as `fit`, at least one: after a space or a sign when there is one in the second half
/// of the row, else between two characters. Spaces that do not fit stay at the end of their row. True when it takes more
/// than [`MAX_WRAP_ROWS`] and the rest was left out.
fn wrap_text(text: &str, fit: Fit) -> (Vec<Range<usize>>, bool) {
    // Sums of widths are off by a hair.
    let width = fit.width + 0.01;
    let mut pieces = Vec::new();
    let (mut start, mut x) = (0usize, 0.0f32);
    let mut good: Option<(usize, f32)> = None;
    let mut before: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let w = (fit.char_w)(c);
        // A mark without a width stays with the letter it stands on.
        if at > start && w > 0.0 && !c.is_whitespace() && x + w > width {
            if pieces.len() + 1 == MAX_WRAP_ROWS {
                let room = width - (fit.char_w)(CUT);
                pieces.push(start..start + fitting(&text[start..at], room, fit.char_w));
                return (pieces, true);
            }
            let (cut, cut_x) = good.filter(|g| g.1 >= width / 2.0).unwrap_or((at, x));
            pieces.push(start..cut);
            (start, x, good) = (cut, x - cut_x, None);
        }
        x += w;
        if may_break(before, c, chars.peek().map(|n| n.1)) {
            good = Some((at + c.len_utf8(), x));
        }
        before = Some(c);
    }
    pieces.push(start..text.len());
    (pieces, false)
}

/// How many bytes of `text` are at most `room` wide.
fn fitting(text: &str, room: f32, char_w: &dyn Fn(char) -> f32) -> usize {
    let mut x = 0.0f32;
    for (at, c) in text.char_indices() {
        x += char_w(c);
        if x > room {
            return at;
        }
    }
    text.len()
}

/// Whether a row may end after `c`: after spaces, and after a sign that does not go on (`::`, `=>`, `//`, `();`).
fn may_break(before: Option<char>, c: char, next: Option<char>) -> bool {
    let sign = |c: char| matches!(c, ',' | ';' | '(' | ')' | '.' | '/' | '=');
    let Some(next) = next else { return false };
    if next.is_whitespace() {
        return false;
    }
    c.is_whitespace() || ((sign(c) || (c == ':' && before == Some(':'))) && !sign(next) && !matches!(next, ':' | '>'))
}

/// How a list draws its lines.
#[derive(Clone, Copy)]
pub struct CodeFace {
    pub font: Font,
    pub size: f32,
    /// What stands left of the text, at 100%: the margin, and the line numbers.
    pub left: f32,
}

/// How wide a font draws each character, measured once.
struct CharWidths {
    face: CodeFace,
    ascii: [Cell<Option<f32>>; 128],
    others: RefCell<HashMap<char, f32>>,
}

impl CharWidths {
    fn new(face: CodeFace) -> CharWidths {
        CharWidths { face, ascii: std::array::from_fn(|_| Cell::new(None)), others: RefCell::default() }
    }

    fn of(&self, c: char) -> f32 {
        // Alone, such a mark may be drawn with a width; after its letter it has none.
        if matches!(c, '\u{300}'..='\u{36F}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}') {
            return 0.0;
        }
        let measure = || shape(self.face.font, self.face.size, c.encode_utf8(&mut [0; 4])).width;
        match self.ascii.get(c as usize) {
            Some(known) => {
                let w = known.get().unwrap_or_else(measure);
                known.set(Some(w));
                w
            }
            None => *self.others.borrow_mut().entry(c).or_insert_with(measure),
        }
    }
}

/// What the rows of a list were made for.
#[derive(Clone, Copy, PartialEq)]
struct FittedTo {
    /// The width for the text in screen pixels; `None` while lines are not wrapped.
    width: Option<f32>,
    zoom: f32,
    text_scale: f32,
    row_h: f32,
}

type Tokens = Rc<Vec<(Range<usize>, TokenKind)>>;

/// The rows a list draws, shared with its row binder.
#[derive(Default)]
pub struct WrappedRows {
    rows: Vec<WrappedCodeLine>,
    fitted: Option<FittedTo>,
    /// Lines are highlighted whole, once, and not again for each of their rows.
    colours: HashMap<usize, (SyntaxLang, Tokens)>,
}

impl WrappedRows {
    pub fn get(&self, row: usize) -> Option<&WrappedCodeLine> {
        self.rows.get(row)
    }

    /// The line that `row` shows a part of.
    pub fn source_of(&self, row: usize) -> Option<usize> {
        self.get(row).map(|r| r.source_index)
    }

    pub fn clear(&mut self) {
        *self = WrappedRows::default();
    }

    /// The colours of line `source`, whose text is `code`; none without a language.
    pub fn tokens(&mut self, source: usize, lang: Option<SyntaxLang>, code: impl FnOnce() -> String) -> Tokens {
        let Some(lang) = lang else { return Tokens::default() };
        if let Some((_, known)) = self.colours.get(&source).filter(|(of, _)| *of == lang) {
            return known.clone();
        }
        if self.colours.len() >= KEPT_COLOURS {
            self.colours.clear();
        }
        let tokens = Rc::new(token_ranges(&highlight_line(lang, drawn_part(&code()))));
        self.colours.insert(source, (lang, tokens.clone()));
        tokens
    }

    /// Which row shows byte `byte` of line `source`.
    pub fn row_at(&self, (source, byte): (usize, usize)) -> usize {
        self.rows.partition_point(|r| (r.source_index, r.bytes.start) <= (source, byte)).saturating_sub(1)
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[WrappedCodeLine] {
        &self.rows
    }

    /// How far to the right the longest row reaches in its list. The spaces a row ends with may go further.
    #[cfg(test)]
    pub fn reach(&self, face: CodeFace, signs: bool) -> f32 {
        let of = |text: &str| shape(face.font, face.size, text).width;
        let sign = if signs { of("+") } else { 0.0 };
        self.rows.iter().map(|r| face.left * crate::theme::zoom() + sign + of(r.text.trim_end())).fold(0.0, f32::max)
    }
}

/// Makes the rows of `list` again when its lines changed (`changed`), or the width of its pane, the zoom or `wrap` since
/// the last time; else it does nothing, so it may run after every frame. The line at the top stays there and the selected
/// one stays selected. True when the rows were made again.
pub fn fit_list(
    ui: &mut Ui,
    list: Id,
    shared: &RefCell<WrappedRows>,
    wrap: bool,
    face: CodeFace,
    changed: bool,
    make: impl FnOnce(Option<Fit>) -> Vec<WrappedCodeLine>,
) -> bool {
    let Kind::List { scroll, virt: Some(v), .. } = &ui.nodes[list].kind else { return false };
    let (scroll, row_h, selected) = (*scroll, v.row_h, v.selected);
    let zoom = crate::theme::zoom();
    // The list fills its pane, which has its width also while the list is hidden. Before the first layout it has none.
    let pane = ui.nodes[list].parent.map_or(0.0, |p| ui.nodes[p].rect.w);
    let width = (wrap && pane > 0.0).then(|| pane - (face.left + SCROLL_CLEARANCE) * zoom);
    let now = FittedTo { width, zoom, text_scale: text_scale(), row_h };
    let mut state = shared.borrow_mut();
    if !changed && (state.fitted == Some(now) || (ui.dragging().is_some() && state.rows.len() > 5_000)) {
        return false;
    }

    let place = |row: usize| state.get(row).map(|r| (r.source_index, r.bytes.start));
    // The place was counted in the rows of then, which another zoom drew at another height.
    let rows_down = scroll / state.fitted.map_or(row_h, |f| f.row_h);
    let (top, selected) = (place(rows_down as usize), selected.and_then(place));

    let widths = CharWidths::new(face);
    let char_w = |c: char| widths.of(c);
    let fit = width.map(|w| Fit { width: w.max(MIN_ROW_CHARS * char_w('0')), char_w: &char_w });
    state.rows = make(fit);
    state.fitted = Some(now);
    state.colours.clear();
    let count = state.rows.len();
    let (top, selected) = (top.map(|at| state.row_at(at)), selected.map(|at| state.row_at(at)));
    drop(state);

    ui.set_virtual_count(list, count);
    if selected.is_some() {
        ui.select_row(list, selected);
    }
    if let Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
        // Selecting scrolls to the row; the person did not ask for that.
        *scroll = top.map_or(*scroll, |row| (row as f32 + rows_down.fract()) * row_h);
    }
    ui.mark_dirty(list);
    true
}

/// The button that turns wrapping on and off.
pub fn wrap_button(ui: &mut Ui, parent: Id, size: f32, style: Style, on: bool, p: &Palette) -> Id {
    let id = ui.button(parent, ghost_btn("Wrap", fonts().sans_med, size, p.muted, p), style.border(1.0, Color::TRANSPARENT));
    show_wrap(ui, id, on, p);
    id
}

/// Shows on the button whether long lines are wrapped, and says it to a screen reader.
pub fn show_wrap(ui: &mut Ui, button: Id, on: bool, p: &Palette) {
    ui.set_fill(button, on.then_some(p.surface_alt));
    ui.set_border(button, Some((1.0, if on { p.line } else { Color::TRANSPARENT })));
    ui.set_color(button, if on { p.ink } else { p.muted });
    ui.set_name(button, if on { "Wrap long lines, on" } else { "Wrap long lines, off" });
}

/// A count with thousands separated by commas, as people read it.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{theme_for, DARK};
    use hyperpane::widgets::{Len, RowBind, RowMake};

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n\
                         index 1111111..2222222 100644\n\
                         --- a/src/a.rs\n\
                         +++ b/src/a.rs\n\
                         @@ -1,3 +1,3 @@ fn main() {\n\
                         \x20keep\n\
                         -old\n\
                         --- a removed line that looks like a header\n\
                         +new\n\
                         +++ an added line that looks like a header\n\
                         \\ No newline at end of file\n\
                         diff --git a/logo.png b/logo.png\n\
                         Binary files a/logo.png and b/logo.png differ";

    #[test]
    fn patch_lines_are_classified() {
        let kinds: Vec<LineKind> = classify(PATCH).iter().map(|l| l.kind).collect();
        use LineKind::*;
        assert_eq!(
            kinds,
            [
                FileHeader, FileHeader, FileHeader, FileHeader, Hunk, Context, Removed, Removed, Added, Added, Note,
                FileHeader, FileHeader
            ]
        );
    }

    #[test]
    fn an_empty_line_inside_a_hunk_is_context() {
        let lines = classify("@@ -1,2 +1,2 @@\n\n+x");
        assert_eq!(lines[1].kind, LineKind::Context);
        assert_eq!(lines[1].display(), " ", "drawn with its height");
    }

    #[test]
    fn tabs_are_drawn_as_spaces() {
        let line = PatchLine { kind: LineKind::Added, text: "+\tlet x = 1;".into() };
        assert_eq!(line.display(), "+    let x = 1;");
    }

    #[test]
    fn a_long_patch_is_cut_until_shown_all() {
        let patch: String = (0..SHOWN_LINES + 345).map(|i| format!("+line {i}\n")).collect();
        let mut view = PatchView::new(&patch);
        assert!(view.is_cut());
        assert_eq!(view.shown().len(), SHOWN_LINES);
        assert_eq!(view.total(), 2_345);
        assert_eq!(view.cut_note().as_deref(), Some("Showing the first 2,000 of 2,345 lines."));
        assert!(view.show_all());
        assert!(!view.show_all(), "already showing all");
        assert_eq!(view.shown().len(), 2_345);
        assert_eq!(view.cut_note(), None);
    }

    #[test]
    fn a_patch_at_the_limit_is_not_cut() {
        let patch: String = (0..SHOWN_LINES).map(|_| " same\n").collect();
        let view = PatchView::new(&patch);
        assert!(!view.is_cut());
        assert_eq!(view.shown().len(), SHOWN_LINES);
        assert!(PatchView::new("").is_empty());
    }

    #[test]
    fn a_picture_is_told_from_a_text_file() {
        let picture = "diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ";
        assert!(PatchView::new(picture).is_binary());
        assert!(!PatchView::new(PATCH).is_binary(), "a patch with lines shows them");
        assert!(!PatchView::new("").is_binary());
    }

    /// Every character one wide.
    fn even(width: f32) -> Option<Fit<'static>> {
        Some(Fit { width, char_w: &|_| 1.0 })
    }

    fn texts(rows: &[WrappedCodeLine]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    fn code(line: &str, width: f32) -> Vec<WrappedCodeLine> {
        wrap_code_lines(&[line.to_string()], even(width))
    }

    #[test]
    fn a_line_breaks_after_words_and_signs() {
        assert_eq!(texts(&code("let total = first + second;", 14.0)), ["let total = ", "first + ", "second;"]);
        assert_eq!(texts(&code("crate::theme::zoom", 14.0)), ["crate::theme::", "zoom"]);
        assert_eq!(texts(&code("call(alpha, beta)", 12.0)), ["call(alpha, ", "beta)"], "the space stays above");
        assert_eq!(texts(&code("aaaaaaaa => bbbb", 11.0)), ["aaaaaaaa => ", "bbbb"], "an arrow is not taken apart");
        assert_eq!(texts(&code("src/ui/build_aux.rs", 10.0)), ["src/ui/", "build_aux.", "rs"]);
        assert_eq!(texts(&code("fits exactly", 12.0)), ["fits exactly"]);
    }

    #[test]
    fn a_break_in_the_first_half_of_the_row_is_not_taken() {
        assert_eq!(texts(&code("a bcdefghijklmnop", 10.0)), ["a bcdefghi", "jklmnop"]);
    }

    #[test]
    fn spaces_never_begin_a_row_and_an_empty_line_keeps_its_row() {
        assert_eq!(texts(&code("abcdef      ghi", 6.0)), ["abcdef      ", "ghi"]);
        assert_eq!(texts(&code("", 6.0)), [""]);
        assert_eq!(texts(&code("            ", 6.0)), ["            "]);
    }

    /// Cutting inside a character panics, and the window with it.
    #[test]
    fn letters_of_any_length_are_never_cut() {
        for line in ["\u{e1}\u{e9}\u{ed}\u{f3}\u{fa}\u{f1}\u{e7}\u{fc}\u{e8}", "\u{65e5}\u{672c}\u{8a9e}\u{306e}\u{6587}\u{7ae0}", "a\u{1f600}b\u{1f680}c\u{1f389}d", "e\u{301}e\u{301}e\u{301}e\u{301}"] {
            for width in 1..12 {
                let rows = code(line, width as f32);
                assert_eq!(texts(&rows).concat(), line, "at {width}");
                assert!(rows.iter().all(|r| line.get(r.bytes.clone()) == Some(r.text.as_str())));
            }
        }
        // A mark without a width stays with its letter.
        let narrow = |c: char| if c == '\u{301}' { 0.0 } else { 1.0 };
        let rows = wrap_code_lines(&["e\u{301}e\u{301}e\u{301}".to_string()], Some(Fit { width: 1.0, char_w: &narrow }));
        assert_eq!(texts(&rows), ["e\u{301}"; 3]);
        // Wide letters take the room they are drawn with.
        let wide = |c: char| if c.is_ascii() { 1.0 } else { 2.0 };
        let rows = wrap_code_lines(&["\u{65e5}\u{672c}\u{8a9e}ab".to_string()], Some(Fit { width: 4.0, char_w: &wide }));
        assert_eq!(texts(&rows), ["\u{65e5}\u{672c}", "\u{8a9e}ab"]);
    }

    #[test]
    fn only_the_first_row_of_a_line_has_its_number() {
        let lines = ["short".to_string(), "one two three four".to_string(), "end".to_string()];
        let rows = wrap_code_lines(&lines, even(10.0));
        let seen: Vec<_> = rows.iter().map(|r| (r.line_no, r.source_index, r.continuation, r.text.as_str())).collect();
        assert_eq!(
            seen,
            [
                (Some(1), 0, false, "short"),
                (Some(2), 1, false, "one two "),
                (None, 1, true, "three four"),
                (Some(3), 2, false, "end"),
            ]
        );
        let whole = wrap_code_lines(&lines, None);
        assert_eq!(texts(&whole), lines, "one row a line when it is off");
        assert!(whole.iter().all(|r| !r.continuation));
    }

    #[test]
    fn a_patch_leaves_room_for_its_sign_and_wraps_every_kind() {
        let lines = classify("@@ -1 +1 @@ fn main\n+abcdefgh\n-abcdefghij\n\tx");
        let rows = wrap_patch_lines(&lines, even(9.0));
        let seen: Vec<_> = rows.iter().map(|r| (r.source_index, r.text.as_str())).collect();
        assert_eq!(seen, [(0, "@@ -1 +1 "), (0, "@@ fn "), (0, "main"), (1, "abcdefgh"), (2, "abcdefgh"), (2, "ij"), (3, "    x")]);
        assert_eq!((lines[1].prefix(), lines[0].prefix()), (Some("+"), None));
        let empty = PatchLine { kind: LineKind::Context, text: String::new() };
        assert_eq!((empty.prefix(), empty.code().as_str()), (Some(" "), ""));
    }

    /// Highlighted a row at a time, the second row of a string or a comment would be read as code.
    #[test]
    fn strings_and_comments_keep_their_colour_on_every_row() {
        let line = "let s = \"one two three four five\"; // and a remark that goes on";
        let tokens = token_ranges(&highlight_line(SyntaxLang::Rust, line));
        assert_eq!(tokens.last().unwrap().0.end, line.len());
        let rows = code(line, 16.0);
        assert!(rows.len() > 3);
        let mut of_kind: HashMap<TokenKind, String> = HashMap::new();
        for row in &rows {
            let pieces = row.pieces(&tokens);
            assert_eq!(pieces.iter().map(|p| p.0).collect::<String>(), row.text);
            for (text, kind) in pieces {
                of_kind.entry(kind.expect("all of it was highlighted")).or_default().push_str(text);
            }
        }
        assert_eq!(of_kind[&TokenKind::String], "\"one two three four five\"");
        assert_eq!(of_kind[&TokenKind::Comment], "// and a remark that goes on");
        assert_eq!(rows[0].pieces(&[]), [(rows[0].text.as_str(), None)], "prose is one piece");
    }

    #[test]
    fn a_file_on_one_line_takes_few_rows() {
        let line = "a".repeat(20_000);
        let rows = code(&line, 50.0);
        assert_eq!(rows.len(), MAX_WRAP_ROWS);
        let last = rows.last().unwrap();
        assert_eq!(last.text, format!("{}\u{2026}", "a".repeat(49)), "it says that there is more, and fits");
        assert_eq!(last.pieces(&[(0..20_000, TokenKind::String)]), [(&line[..49], Some(TokenKind::String)), ("\u{2026}", None)]);
        assert!(rows[..MAX_WRAP_ROWS - 1].iter().all(|r| r.text.len() == 50));
        // As many rows as there may be, and nothing left out.
        assert!(!code(&"a".repeat(50 * MAX_WRAP_ROWS), 50.0).last().unwrap().text.ends_with(CUT));
        // Not wrapped, no more is drawn than a window can show.
        let whole = wrap_code_lines(&[line], None);
        assert_eq!((whole.len(), whole[0].text.chars().count()), (1, MAX_LINE_CHARS + 1));
    }

    #[test]
    fn colours_are_read_once_for_a_line_and_again_for_another_language() {
        let mut rows = WrappedRows::default();
        let first = rows.tokens(3, Some(SyntaxLang::Rust), || "let x = 1;".into());
        let again = rows.tokens(3, Some(SyntaxLang::Rust), || panic!("it is known"));
        assert!(Rc::ptr_eq(&first, &again));
        assert!(!Rc::ptr_eq(&first, &rows.tokens(3, Some(SyntaxLang::Java), || "let x = 1;".into())));
        assert!(rows.tokens(3, None, || panic!("prose has no colours")).is_empty());
    }

    #[test]
    fn a_list_keeps_its_place_and_its_selection_when_its_rows_change() {
        let mut ui = Ui::new(theme_for(&DARK));
        ui.size = (800.0, 400.0);
        let root = ui.root;
        let pane = ui.column(root, Style::new().size(300.0, 180.0));
        let make: RowMake = Rc::new(|_: &mut Ui, _: Id| {});
        let bind: RowBind = Rc::new(|_: &mut Ui, _: Id, _: usize| {});
        let list = ui.virtual_list(pane, 0, 18.0, make, bind, Style::new().w(Len::Fill(1.0)).h(Len::Fill(1.0)));
        let lines: Vec<String> = (0..100).map(|i| format!("line {i} {}", "word ".repeat(30))).collect();
        let rows = RefCell::new(WrappedRows::default());
        let face = CodeFace { font: fonts().tab, size: 12.0, left: 12.0 };
        let fit = |ui: &mut Ui, wrap: bool, changed: bool| {
            let made = fit_list(ui, list, &rows, wrap, face, changed, |fit| wrap_code_lines(&lines, fit));
            ui.layout();
            made
        };
        assert!(fit(&mut ui, true, true));
        assert_eq!(rows.borrow().rows().len(), 100, "there is no width yet to wrap to");
        assert!(fit(&mut ui, true, false), "now there is");
        assert!(rows.borrow().rows().len() > 200 && rows.borrow().reach(face, false) <= 300.0);
        assert!(!fit(&mut ui, true, false), "nothing changed, so nothing is done");

        let at = rows.borrow().row_at((50, 0));
        if let Kind::List { scroll, .. } = &mut ui.nodes[list].kind {
            *scroll = at as f32 * 18.0;
        }
        ui.select_row(list, Some(at + 1));
        for (width, wrap) in [(500.0, true), (500.0, false), (500.0, true), (200.0, true)] {
            ui.nodes[pane].style.w = Len::Px(width);
            ui.mark_dirty(pane);
            ui.layout();
            assert!(fit(&mut ui, wrap, false), "{width} {wrap}");
            let Kind::List { scroll, .. } = &ui.nodes[list].kind else { panic!("a list") };
            let top = (*scroll / 18.0) as usize;
            let line = |row: usize| rows.borrow().source_of(row);
            assert_eq!((line(top), ui.virtual_selected(list).and_then(line)), (Some(50), Some(50)), "{width} {wrap}");
        }
        // Not wrapped, the width changes nothing.
        fit(&mut ui, false, false);
        ui.nodes[pane].style.w = Len::Px(320.0);
        ui.mark_dirty(pane);
        ui.layout();
        assert!(!fit(&mut ui, false, false));
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(2_000), "2,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
