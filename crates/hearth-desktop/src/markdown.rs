//! Markdown as agents write it: a message's lines into blocks, and a line's inline marks into styled spans. Pure; the
//! drawing is `ui/rich_text.rs`. A reply is parsed while it is still being written, so anything unfinished (a table with
//! only its header, an unclosed `**`) reads as the text it is so far.

use crate::format::ContentBlock;
use crate::links::{leading_address, opens, web_address, MAX_LEN};

/// A wider table is shown as the text it is, and a longer one goes on as text: each row has a cell for every column, so a
/// short message could ask for millions.
const MOST_COLUMNS: usize = 64;
const MOST_CELLS: usize = 8192;

/// How a run of text is set. `link` is a label whose target is in [`Inline::links`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
    /// What a word of a code block is, for its colour.
    pub token: Option<crate::syntax::TokenKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub marks: Marks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    Bullet,
    /// As written: "3." or "3)".
    Number(String),
    Task(bool),
}

/// One list item; `text` keeps its inline marks, and its own line breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub depth: usize,
    pub marker: Marker,
    pub text: String,
}

/// A message's lines outside code fences as blocks.
pub fn blocks(lines: &[String]) -> Vec<ContentBlock> {
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, out: &mut Vec<ContentBlock>| {
        let text = para.join("\n");
        if !text.trim().is_empty() {
            out.push(ContentBlock::Paragraph(text.trim().to_string()));
        }
        para.clear();
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].as_str();
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut out);
            i += 1;
        } else if let Some((level, text)) = heading(t) {
            flush(&mut para, &mut out);
            if !text.is_empty() {
                out.push(ContentBlock::Heading(level, text.to_string()));
            }
            i += 1;
        } else if is_rule(t) {
            flush(&mut para, &mut out);
            out.push(ContentBlock::Rule);
            i += 1;
        } else if t.starts_with('>') {
            flush(&mut para, &mut out);
            let end = run_of(lines, i, |l| l.trim_start().starts_with('>'));
            let quoted: Vec<&str> = lines[i..end]
                .iter()
                .map(|l| l.trim_start().trim_start_matches('>'))
                .map(|l| l.strip_prefix(' ').unwrap_or(l))
                .collect();
            out.push(ContentBlock::Quote(quoted.join("\n").trim().to_string()));
            i = end;
        } else if let Some((table, end)) = table(lines, i) {
            flush(&mut para, &mut out);
            out.push(table);
            i = end;
        } else if list_item(line).is_some_and(|(_, m, _)| para.is_empty() || may_interrupt(&m)) {
            flush(&mut para, &mut out);
            let (items, end) = list(lines, i);
            out.push(ContentBlock::List(items));
            i = end;
        } else {
            para.push(line.trim_end());
            i += 1;
        }
    }
    flush(&mut para, &mut out);
    out
}

fn run_of(lines: &[String], from: usize, wanted: impl Fn(&str) -> bool) -> usize {
    from + lines[from..].iter().take_while(|l| wanted(l)).count()
}

fn heading(t: &str) -> Option<(u8, &str)> {
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    let rest = t.get(hashes..).filter(|_| (1..=6).contains(&hashes))?;
    rest.strip_prefix(' ').map(|text| (hashes as u8, text.trim().trim_end_matches('#').trim_end()))
}

/// `---`, `***`, `___`, spaces allowed between.
fn is_rule(t: &str) -> bool {
    let mut marks = t.chars().filter(|c| *c != ' ');
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else { return false };
    let more: Vec<char> = marks.collect();
    more.len() >= 2 && more.iter().all(|c| *c == first)
}

/// A line's indent in columns, its marker and its text, when it starts a list item.
fn list_item(line: &str) -> Option<(usize, Marker, &str)> {
    let indent = line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let t = line.trim_start();
    if let Some(rest) = ["- ", "* ", "+ ", "\u{2022} "].iter().find_map(|m| t.strip_prefix(m)) {
        let rest = rest.trim();
        for (mark, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
            if let Some(task) = rest.strip_prefix(mark) {
                return Some((indent, Marker::Task(done), task));
            }
        }
        return Some((indent, Marker::Bullet, rest));
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=4).contains(&digits) || !matches!(t.as_bytes().get(digits), Some(b'.' | b')')) {
        return None;
    }
    let rest = t[digits + 1..].strip_prefix(' ')?;
    Some((indent, Marker::Number(t[..=digits].to_string()), rest.trim()))
}

/// Whether an item may start right under a paragraph. A line that merely begins with a number ("2026. A year") may not.
fn may_interrupt(marker: &Marker) -> bool {
    !matches!(marker, Marker::Number(n) if !n.starts_with('1') || n.len() != 2)
}

fn list(lines: &[String], from: usize) -> (Vec<ListItem>, usize) {
    let mut items: Vec<ListItem> = Vec::new();
    // The indents of the levels open now; an item deeper than the last one opens a level.
    let mut levels: Vec<usize> = Vec::new();
    let mut i = from;
    while i < lines.len() {
        let line = lines[i].as_str();
        if line.trim().is_empty() {
            // A gap between items, or before an item's own indented text, does not end the list.
            let next = i + run_of(&lines[i..], 0, |l| l.trim().is_empty());
            if !lines.get(next).is_some_and(|l| list_item(l).is_some() || l.starts_with("  ")) {
                break;
            }
            i = next;
            continue;
        } else if is_rule(line.trim()) || heading(line.trim()).is_some() || table(lines, i).is_some() {
            break;
        } else if let Some((indent, marker, text)) = list_item(line) {
            while levels.last().is_some_and(|l| indent < *l) {
                levels.pop();
            }
            if levels.last().is_none_or(|l| indent >= l + 2) {
                levels.push(indent);
            }
            items.push(ListItem { depth: levels.len() - 1, marker, text: text.to_string() });
        } else if let Some(item) = items.last_mut() {
            // Its next line: indented under it, or simply run on.
            if !item.text.is_empty() {
                item.text.push('\n');
            }
            item.text.push_str(line.trim());
        }
        i += 1;
    }
    (items, i)
}

/// The table starting at `from`: a row, the `|---|` line under it, and the rows after. Every row gets as many cells
/// as the widest of the first two lines.
fn table(lines: &[String], from: usize) -> Option<(ContentBlock, usize)> {
    let header = lines.get(from).filter(|l| l.contains('|'))?;
    let mut align = delimiter(lines.get(from + 1)?)?;
    let head = cells(header);
    align.resize(align.len().max(head.len()), ColumnAlign::Start);
    if align.len() > MOST_COLUMNS {
        return None;
    }
    let end = run_of(lines, from + 2, |l| l.contains('|') && !l.trim().is_empty()).min(from + 2 + MOST_CELLS / align.len());
    let mut rows = vec![head];
    rows.extend(lines[from + 2..end].iter().map(|l| cells(l)));
    for row in &mut rows {
        row.resize(align.len(), String::new());
    }
    Some((ContentBlock::Table { align, rows }, end))
}

fn delimiter(line: &str) -> Option<Vec<ColumnAlign>> {
    if !line.contains('|') {
        return None;
    }
    cells(line)
        .iter()
        .map(|cell| {
            let dashes = cell.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || dashes.chars().any(|c| c != '-') {
                return None;
            }
            Some(match (cell.starts_with(':'), cell.ends_with(':')) {
                (true, true) => ColumnAlign::Center,
                (false, true) => ColumnAlign::End,
                _ => ColumnAlign::Start,
            })
        })
        .collect()
}

/// A row's cells. A `|` that is escaped or inside `code` belongs to its cell.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut out = vec![String::new()];
    let mut in_code = false;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        let cell = out.last_mut().expect("a row has a cell");
        match c {
            '\\' if chars.peek() == Some(&'|') => cell.push(chars.next().unwrap_or('|')),
            '|' if !in_code => out.push(String::new()),
            _ => {
                in_code ^= c == '`';
                cell.push(c);
            }
        }
    }
    if out.len() > 1 && out.last().is_some_and(|c| c.trim().is_empty()) {
        out.pop();
    }
    out.iter().map(|c| c.trim().to_string()).collect()
}

/// A text's inline marks as spans: `**bold**`, `__bold__`, `*italic*`, `_italic_`, `` `code` `` and `[label](url)`. A mark
/// that never closes, one inside a word (`snake_case`) or beside a space (`2 * 3`) is plain text.
pub fn inline(text: &str) -> Inline {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Inline::default();
    spans_into(&chars, Marks::default(), &mut out);
    out
}

/// A line of text with its marks read.
#[derive(Debug, Clone, Default)]
pub struct Inline {
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
    /// Bytes in `spans`.
    len: usize,
}

/// The bytes `from..to` of [`plain`] text lead to `target`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub target: String,
}

impl Inline {
    fn push(&mut self, marks: Marks, c: char) {
        self.len += c.len_utf8();
        match self.spans.last_mut() {
            Some(last) if last.marks == marks => last.text.push(c),
            _ => self.spans.push(Span { text: c.to_string(), marks }),
        }
    }

    fn link(&mut self, target: String, write: impl FnOnce(&mut Self)) {
        let from = self.len;
        write(self);
        self.links.push(Link { from, to: self.len, target });
    }
}

pub fn is_plain(spans: &[Span]) -> bool {
    spans.iter().all(|s| s.marks == Marks::default())
}

pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// A message as one line of plain words, for a row that has room for no more.
pub fn one_line(text: &str) -> String {
    let words = plain(&inline(text).spans);
    words.split_whitespace().filter(|w| !w.chars().all(|c| c == '#') && !w.starts_with("```")).collect::<Vec<_>>().join(" ")
}

fn run_len(chars: &[char], at: usize) -> usize {
    chars[at..].iter().take_while(|c| **c == chars[at]).count()
}

/// What was already looked for further on in a text. Without it, every mark that never closes is looked for to the end.
struct Ahead {
    /// Each run of backticks: its length, and where it starts.
    ticks: Vec<(usize, usize)>,
    /// The emphasis marks, and how many of them, that nothing closes any more.
    unclosed: Vec<(char, usize)>,
    link: Option<LinkAhead>,
}

/// The next `](` of a text.
struct LinkAhead {
    close: usize,
    /// The last line break before it.
    line_break: Option<usize>,
    /// Where its address ends, if it is one.
    end: Option<usize>,
}

impl Ahead {
    fn new(chars: &[char]) -> Self {
        let mut ticks = Vec::new();
        let mut j = 0;
        while let Some(from) = chars[j..].iter().position(|c| *c == '`') {
            let n = run_len(chars, j + from);
            ticks.push((n, j + from));
            j += from + n;
        }
        ticks.sort_unstable();
        Self { ticks, unclosed: Vec::new(), link: None }
    }

    /// Where the next run of exactly `n` backticks starts, at `from` or after it.
    fn tick(&self, n: usize, from: usize) -> Option<usize> {
        let k = self.ticks.partition_point(|t| *t < (n, from));
        self.ticks.get(k).filter(|t| t.0 == n).map(|t| t.1)
    }

    fn link(&mut self, chars: &[char], at: usize) -> &LinkAhead {
        if self.link.as_ref().is_none_or(|l| l.close <= at) {
            let close = (at + 1..chars.len()).find(|&k| chars[k] == ']' && chars.get(k + 1) == Some(&'(')).unwrap_or(chars.len());
            let line_break = (at + 1..close).rev().find(|&k| chars[k] == '\n');
            // An address may hold brackets of its own.
            let mut depth = 0;
            let end = (close + 2..chars.len()).take(MAX_LEN).find(|&k| {
                depth += match chars[k] {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth < 0
            });
            let end = end.filter(|&end| end > close + 2 && !chars[close + 2..end].iter().any(|c| c.is_whitespace()));
            self.link = Some(LinkAhead { close, line_break, end });
        }
        self.link.as_ref().expect("it was just looked for")
    }
}

fn spans_into(chars: &[char], marks: Marks, out: &mut Inline) {
    let mut ahead = Ahead::new(chars);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Only the marks themselves are escaped, so a Windows path keeps its backslashes.
        if c == '\\' && chars.get(i + 1).is_some_and(|n| matches!(n, '*' | '_' | '`' | '[' | ']' | '|')) {
            out.push(marks, chars[i + 1]);
            i += 2;
            continue;
        }
        let taken = match c {
            '`' => code_at(chars, i, &ahead, marks, out),
            '*' | '_' => emphasis_at(chars, i, &mut ahead, marks, out),
            '[' if !marks.link => link_at(chars, i, &mut ahead, marks, out),
            'h' | 'H' | '<' if !marks.link => address_at(chars, i, marks, out),
            _ => None,
        };
        match taken {
            Some(next) => i = next,
            None if matches!(c, '`' | '*' | '_') => {
                let n = run_len(chars, i);
                (0..n).for_each(|_| out.push(marks, c));
                i += n;
            }
            None => {
                out.push(marks, c);
                i += 1;
            }
        }
    }
}

fn code_at(chars: &[char], at: usize, ahead: &Ahead, marks: Marks, out: &mut Inline) -> Option<usize> {
    let n = run_len(chars, at);
    let end = ahead.tick(n, at + n)?;
    let code: String = chars[at + n..end].iter().collect();
    let code = if code.trim().is_empty() { code } else { code.trim().to_string() };
    let address = web_address(&code).filter(|_| !marks.link).map(str::to_string);
    let marks = Marks { code: true, link: marks.link || address.is_some(), ..marks };
    let write = |out: &mut Inline| {
        out.len += code.len();
        out.spans.push(Span { text: code, marks });
    };
    match address {
        Some(target) => out.link(target, write),
        None => write(out),
    }
    Some(end + n)
}

fn emphasis_at(chars: &[char], at: usize, ahead: &mut Ahead, marks: Marks, out: &mut Inline) -> Option<usize> {
    let mark = chars[at];
    let n = run_len(chars, at);
    let word = |k: Option<&char>| k.is_some_and(|c| c.is_alphanumeric());
    // `**` may sit inside a word; `_`, `__` and a single `*` may not, nor run into one past a dot (`__init__.py`).
    let strict = mark == '_' || n == 1;
    let before = at.checked_sub(1).and_then(|k| chars.get(k));
    if n > 3 || chars.get(at + n).is_none_or(|c| c.is_whitespace()) || (strict && word(before)) || ahead.unclosed.contains(&(mark, n)) {
        return None;
    }
    let mut j = at + n;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            '`' => {
                // Marks inside code are not marks.
                let m = run_len(chars, j);
                j = ahead.tick(m, j + m).unwrap_or(j) + m;
            }
            c if c == mark => {
                let m = run_len(chars, j);
                let closes = m >= n && !chars[j - 1].is_whitespace() && !(strict && (word(chars.get(j + n)) || (chars.get(j + n) == Some(&'.') && word(chars.get(j + n + 1)))));
                if closes && (m == n || m == 3 || n == 3) {
                    let inner = Marks { bold: marks.bold || n >= 2, italic: marks.italic || n != 2, ..marks };
                    // "**a *b***": the inner mark closes first, so the outer one takes the run's last marks.
                    let end = j + m - n;
                    spans_into(&chars[at + n..end], inner, out);
                    return Some(end + n);
                }
                j += m;
            }
            _ => j += 1,
        }
    }
    ahead.unclosed.push((mark, n));
    None
}

fn link_at(chars: &[char], at: usize, ahead: &mut Ahead, marks: Marks, out: &mut Inline) -> Option<usize> {
    let &LinkAhead { close, line_break, end } = ahead.link(chars, at);
    let end = end?;
    let label = &chars[at + 1..close];
    if label.is_empty() || line_break.is_some_and(|k| k > at) {
        return None;
    }
    let target: String = chars[close + 2..end].iter().collect();
    if opens(&target) {
        out.link(target, |out| spans_into(label, Marks { link: true, ..marks }, out));
    } else {
        // What cannot be opened does not look as if it could.
        spans_into(label, marks, out);
    }
    Some(end + 1)
}

/// A web address as it stands in the text, or in angle brackets, which are left out.
fn address_at(chars: &[char], at: usize, marks: Marks, out: &mut Inline) -> Option<usize> {
    let angled = chars[at] == '<';
    if !angled && at > 0 && chars[at - 1].is_alphanumeric() {
        return None;
    }
    let from = at + usize::from(angled);
    if !matches!(chars.get(from..from + 4), Some(['h' | 'H', 't' | 'T', 't' | 'T', 'p' | 'P'])) {
        return None;
    }
    let rest: String = chars[from..].iter().take(MAX_LEN + 1).take_while(|c| !c.is_whitespace()).collect();
    if rest.len() > MAX_LEN {
        return None;
    }
    let url = leading_address(&rest)?;
    let end = from + url.chars().count();
    if angled && chars.get(end) != Some(&'>') {
        return None;
    }
    out.link(url.to_string(), |out| url.chars().for_each(|c| out.push(Marks { link: true, ..marks }, c)));
    Some(end + usize::from(angled))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row has a cell for every column, so the cells grew as the square of the letters.
    #[test]
    fn a_short_table_asks_for_no_more_memory_than_a_table_needs() {
        let lines = |columns: usize, rows: usize| {
            let mut all = vec!["a|b".to_string(), "|-".repeat(columns)];
            all.extend(std::iter::repeat_n("|x".to_string(), rows));
            all
        };
        let cells = |b: &[ContentBlock]| b.iter().map(|b| if let ContentBlock::Table { rows, .. } = b { rows.iter().map(Vec::len).sum() } else { 0 }).sum::<usize>();
        assert_eq!(cells(&blocks(&lines(10, 100))), 1010, "a real one is whole");
        assert_eq!(cells(&blocks(&lines(5_000, 5_000))), 0, "one that wide is text");
        let long = blocks(&lines(60, 5_000));
        assert!(cells(&long) <= MOST_CELLS + 60 && matches!(long.last(), Some(ContentBlock::Paragraph(_))), "its other rows are text");
    }

    /// Marks that never close were each looked for to the end of the text. In numbers of letters looked at this was
    /// billions; the limit leaves room for a busy PC.
    #[test]
    fn a_whole_message_of_open_marks_is_read_at_once() {
        let mut ticks = "*a ".repeat(6_600);
        for n in 1.. {
            if ticks.len() >= 40_000 {
                break;
            }
            ticks.push_str(&"`".repeat(n));
            ticks.push('x');
        }
        let of = |unit: &str| unit.repeat(40_000 / unit.len());
        let texts = [ticks, of("["), of("[["), format!("{}\n](a)", of("[")), of("[a](b"), of(" http"), of("(http://a"), format!("http://a{}", of(")")), format!("- a\n{}  b", of("\n"))];
        for text in texts {
            let begun = std::time::Instant::now();
            let lines: Vec<String> = text.lines().map(str::to_string).collect();
            blocks(&lines);
            let read = plain(&inline(&text).spans);
            let limit = if std::env::var_os("CI").is_some() { 5_000 } else { 1_500 };
            assert!(!read.is_empty() && begun.elapsed().as_millis() < limit, "{:?} took {:?}", &text[..12], begun.elapsed());
        }
    }

    #[test]
    fn a_row_shows_a_message_without_its_marks() {
        let said = "## Rust Install it from [rustup.rs](https://rustup.rs). **Then** run `cargo new`: issue #4 is fixed";
        assert_eq!(one_line(said), "Rust Install it from rustup.rs. Then run cargo new: issue #4 is fixed");
    }

    /// Spans as `text` with a prefix per mark: b, i, c, l.
    fn shown(text: &str) -> Vec<String> {
        inline(text)
            .spans
            .into_iter()
            .map(|s| {
                let m = s.marks;
                let tags: String =
                    [(m.bold, 'b'), (m.italic, 'i'), (m.code, 'c'), (m.link, 'l')].iter().filter(|t| t.0).map(|t| t.1).collect();
                if tags.is_empty() { s.text } else { format!("{tags}:{}", s.text) }
            })
            .collect()
    }

    fn of(text: &str) -> Vec<ContentBlock> {
        blocks(&text.lines().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn inline_marks_become_styles() {
        assert_eq!(shown("a **bold** and *it* or __b__ _i_"), ["a ", "b:bold", " and ", "i:it", " or ", "b:b", " ", "i:i"]);
        assert_eq!(shown("run `cargo **x**` now"), ["run ", "c:cargo **x**", " now"]);
        assert_eq!(shown("**see [the *doc*](https://x.y/z)**!"), ["b:see ", "bl:the ", "bil:doc", "!"]);
        assert_eq!(shown("***both*** and **a *b***"), ["bi:both", " and ", "b:a ", "bi:b"]);
        assert_eq!(shown("**Order:** then"), ["b:Order:", " then"]);
        assert_eq!(shown("``a ` b``"), ["c:a ` b"]);
    }

    #[test]
    fn links_know_their_words_and_where_they_lead() {
        let links = |text: &str| {
            let read = inline(text);
            let said = plain(&read.spans);
            read.links.iter().map(|l| format!("{} -> {}", &said[l.from..l.to], l.target)).collect::<Vec<_>>()
        };
        assert_eq!(
            links("ñ **see [the *doc*](https://x.y/z_(a))**, https://a.b/c_d_e. Or `http://localhost:3000` and <https://e.f>!"),
            ["the doc -> https://x.y/z_(a)", "https://a.b/c_d_e -> https://a.b/c_d_e", "http://localhost:3000 -> http://localhost:3000", "https://e.f -> https://e.f"]
        );
        assert_eq!(links("[main.rs](src/main.rs:42)"), ["main.rs -> src/main.rs:42"]);
        assert_eq!(links("[https://good.com](https://bad.com)"), ["https://good.com -> https://bad.com"], "one link, and its real target");
        assert_eq!(shown("(https://a.b/x), xhttps://no"), ["(", "l:https://a.b/x", "), xhttps://no"]);
        assert_eq!(shown("[run](javascript:x) and `curl https://a.b`"), ["run and ", "c:curl https://a.b"]);
        assert!(links("[mail](mailto:a@b.c) https:// http <b>").is_empty());
    }

    #[test]
    fn what_is_not_a_mark_stays_as_typed() {
        for same in [
            "snake_case_name and __init__.py",
            "2 * 3 * 4",
            "**never closed",
            "a ` tick",
            r"D:\code\hearth\.claude",
            "src/*.rs and *.toml",
            "[not a link] (x)",
            "[x] done",
            "****",
        ] {
            assert_eq!(shown(same), [same], "{same}");
        }
        assert_eq!(shown(r"\*not\* \`so\`"), ["*not* `so`"]);
    }

    #[test]
    fn a_table_keeps_its_alignment_and_every_row_its_width() {
        let got = of("Before\n| Own tests | Plain | Lead |\n|:---|:--:|--:|\n| T5, role | 1/2 |\n| a \\| b | `x|y` | 2 | extra |\nAfter");
        let ContentBlock::Table { align, rows } = &got[1] else { panic!("{got:?}") };
        assert_eq!(align, &[ColumnAlign::Start, ColumnAlign::Center, ColumnAlign::End]);
        assert_eq!(rows[0], ["Own tests", "Plain", "Lead"]);
        assert_eq!(rows[1], ["T5, role", "1/2", ""], "a short row is filled");
        assert_eq!(rows[2], ["a | b", "`x|y`", "2"], "a long one is cut");
        assert_eq!(got[0], ContentBlock::Paragraph("Before".into()));
        assert_eq!(got[2], ContentBlock::Paragraph("After".into()));
        let bare = of("a | b\n--|--\n1 | 2");
        assert!(matches!(&bare[0], ContentBlock::Table { rows, .. } if rows.len() == 2), "no outer pipes: {bare:?}");
    }

    #[test]
    fn a_table_still_being_written_is_text_until_its_second_line() {
        assert_eq!(of("| a | b |"), [ContentBlock::Paragraph("| a | b |".into())]);
        assert_eq!(of("| a | b |\n|--"), [ContentBlock::Table { align: vec![ColumnAlign::Start; 2], rows: vec![vec!["a".into(), "b".into()]] }]);
        assert!(matches!(&of("| a | b |\n|---|---|")[0], ContentBlock::Table { rows, .. } if rows.len() == 1));
        assert_eq!(of("yes | no"), [ContentBlock::Paragraph("yes | no".into())], "a pipe is no table");
    }

    #[test]
    fn lists_nest_continue_and_follow_a_paragraph() {
        let got = of("Three:\n- one\n  more\n    - deep\n- [x] two\n\n- [ ] three\n\nEnd");
        assert_eq!(got[0], ContentBlock::Paragraph("Three:".into()));
        let ContentBlock::List(items) = &got[1] else { panic!("{got:?}") };
        let flat: Vec<(usize, &Marker, &str)> = items.iter().map(|i| (i.depth, &i.marker, i.text.as_str())).collect();
        assert_eq!(
            flat,
            [
                (0, &Marker::Bullet, "one\nmore"),
                (1, &Marker::Bullet, "deep"),
                (0, &Marker::Task(true), "two"),
                (0, &Marker::Task(false), "three"),
            ]
        );
        assert_eq!(got[2], ContentBlock::Paragraph("End".into()));
        let ContentBlock::List(steps) = &of("1. a\n   - b\n2. c")[0] else { panic!() };
        assert_eq!(steps.iter().map(|i| i.depth).collect::<Vec<_>>(), [0, 1, 0]);
        assert_eq!(steps[2].marker, Marker::Number("2.".into()));
        assert_eq!(of("In\n2026. A year"), [ContentBlock::Paragraph("In\n2026. A year".into())]);
    }

    #[test]
    fn headings_quotes_and_rules() {
        assert_eq!(
            of("# Top\n> a\n> b\n---\n#### Low ##\n#hashtag"),
            [
                ContentBlock::Heading(1, "Top".into()),
                ContentBlock::Quote("a\nb".into()),
                ContentBlock::Rule,
                ContentBlock::Heading(4, "Low".into()),
                ContentBlock::Paragraph("#hashtag".into()),
            ]
        );
    }
}
