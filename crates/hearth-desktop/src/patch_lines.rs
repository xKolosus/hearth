//! A unified patch as the diff panel draws it: every line classified (added, removed, context, hunk header, file
//! header), and a long patch cut at [`SHOWN_LINES`] until the user asks for all of it, so a huge diff never builds a
//! huge view by surprise.

/// How many lines a patch shows before "Show all".
pub const SHOWN_LINES: usize = 2_000;

/// Spaces a tab is drawn as (the fonts draw no tab).
const TAB: &str = "    ";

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

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(2_000), "2,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
