//! Fast syntax highlighting for the diff panel (a line at a time) and the conversation's code blocks.
//!
//! Uses C `tree-sitter` parsers (thread-local, reused across lines) for Rust, TypeScript, TSX,
//! JavaScript, and Java, plus a single-pass lexical tokenizer fallback for everything else
//! (TOML, JSON, Markdown, SQL, Python, CSS, HTML, PowerShell, etc.).
//!
//! Invariant: concatenating the returned [`HighlightSpan::text`] values always reproduces the
//! exact input `code` byte-for-byte.

use crate::theme::Palette;
use hyperpane::canvas::Color;
use std::cell::{Cell, RefCell};
use std::path::Path;
use tree_sitter::{Language, Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLang {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Java,
    Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Type,
    Function,
    Number,
    Operator,
    Macro,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub text: String,
    pub kind: TokenKind,
}

/// Detects the syntax grammar from a file path's extension.
pub fn detect_language(path: &Path) -> SyntaxLang {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return SyntaxLang::Fallback;
    };
    if ext.eq_ignore_ascii_case("rs") {
        SyntaxLang::Rust
    } else if ext.eq_ignore_ascii_case("tsx") {
        SyntaxLang::Tsx
    } else if ext.eq_ignore_ascii_case("ts")
        || ext.eq_ignore_ascii_case("mts")
        || ext.eq_ignore_ascii_case("cts")
    {
        SyntaxLang::TypeScript
    } else if ext.eq_ignore_ascii_case("js")
        || ext.eq_ignore_ascii_case("mjs")
        || ext.eq_ignore_ascii_case("cjs")
        || ext.eq_ignore_ascii_case("jsx")
    {
        SyntaxLang::JavaScript
    } else if ext.eq_ignore_ascii_case("java") {
        SyntaxLang::Java
    } else {
        SyntaxLang::Fallback
    }
}

/// Longer code blocks are shown in one colour: a pasted file is not worth the time on every redraw.
const BLOCK_MAX: usize = 24 * 1024;
/// File preview modal reads at most 128 KB and caches the shaped layout, so larger source files stay highlighted.
const PREVIEW_MAX: usize = 128 * 1024;

/// Highlights a whole source/data file for the in-app file preview modal by its path extension.
/// Uses C tree-sitter for Rust/TS/TSX/JS/Java in a single pass and the lexical fallback for other code/data
/// formats (TOML, JSON, Python, SQL, PowerShell, etc.). Returns `None` for prose, logs, CSS/HTML/XML, or >128 KB.
pub fn highlight_preview(path: &Path, code: &str) -> Option<Vec<HighlightSpan>> {
    if code.is_empty() || code.len() > PREVIEW_MAX {
        return None;
    }
    let lang = detect_language(path);
    if lang != SyntaxLang::Fallback {
        return Some(highlight_line(lang, code));
    }
    let ext = path.extension().and_then(|e| e.to_str())?.to_ascii_lowercase();
    match ext.as_str() {
        "" | "text" | "txt" | "plain" | "plaintext" | "console" | "output" | "log" | "diff" | "patch" | "md"
        | "markdown" | "rst" | "css" | "scss" | "html" | "htm" | "xml" | "svg" | "mermaid" => return None,
        _ => {}
    }
    let mut spans = Vec::new();
    for line in code.split_inclusive('\n') {
        for s in highlight_line(SyntaxLang::Fallback, line) {
            push_span(&mut spans, &s.text, s.kind);
        }
    }
    Some(spans)
}

/// Highlights a whole code block by the name after its fence; `None` for what is no code (output, prose, no name) and
/// for what the fallback would colour wrongly (`#` begins a colour in CSS, a title in Markdown).
pub fn highlight_block(name: &str, code: &str) -> Option<Vec<HighlightSpan>> {
    let name = name.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default().to_ascii_lowercase();
    let lang = match name.as_str() {
        _ if code.len() > BLOCK_MAX => return None,
        "" | "text" | "txt" | "plain" | "plaintext" | "console" | "output" | "log" | "diff" | "patch" | "md" | "markdown" | "css" | "scss" | "html"
        | "xml" | "svg" | "mermaid" => return None,
        "rust" | "rs" => SyntaxLang::Rust,
        "typescript" | "ts" | "mts" | "cts" => SyntaxLang::TypeScript,
        "tsx" => SyntaxLang::Tsx,
        "javascript" | "js" | "jsx" | "mjs" | "cjs" => SyntaxLang::JavaScript,
        "java" => SyntaxLang::Java,
        _ => SyntaxLang::Fallback,
    };
    if lang != SyntaxLang::Fallback {
        return Some(highlight_line(lang, code));
    }
    let mut spans = Vec::new();
    for line in code.split_inclusive('\n') {
        for s in highlight_line(lang, line) {
            push_span(&mut spans, &s.text, s.kind);
        }
    }
    Some(spans)
}

/// Highlights a single line of source code into contiguous non-overlapping spans.
pub fn highlight_line(lang: SyntaxLang, code: &str) -> Vec<HighlightSpan> {
    if code.is_empty() {
        return Vec::new();
    }
    match lang {
        SyntaxLang::Fallback => tokenize_fallback(code),
        _ => highlight_with_tree_sitter(lang, code).unwrap_or_else(|| tokenize_fallback(code)),
    }
}

/// Calm Charcoal low-glare syntax colors tuned for `#141518` and translucent diff tints.
pub fn token_color(kind: TokenKind, p: &Palette) -> Color {
    match kind {
        TokenKind::Keyword => Color::hex(0xB99BF8),
        TokenKind::String => Color::hex(0xE5A57E),
        TokenKind::Comment => Color::hex(0x6B7182),
        TokenKind::Type => Color::hex(0x6BC9C0),
        TokenKind::Function => Color::hex(0x7CB7F7),
        TokenKind::Number => Color::hex(0xE5BC74),
        TokenKind::Macro => Color::hex(0xD98262),
        TokenKind::Operator => p.muted,
        TokenKind::Plain => p.ink,
    }
}

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
    static PARSER_LANG: Cell<Option<SyntaxLang>> = const { Cell::new(None) };
}

fn grammar_for(lang: SyntaxLang) -> Option<Language> {
    match lang {
        SyntaxLang::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        SyntaxLang::TypeScript => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        SyntaxLang::Tsx => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        SyntaxLang::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
        SyntaxLang::Java => Some(tree_sitter_java::LANGUAGE.into()),
        SyntaxLang::Fallback => None,
    }
}

fn highlight_with_tree_sitter(lang: SyntaxLang, code: &str) -> Option<Vec<HighlightSpan>> {
    let grammar = grammar_for(lang)?;
    PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        if PARSER_LANG.get() != Some(lang) {
            parser.set_language(&grammar).ok()?;
            PARSER_LANG.set(Some(lang));
        }
        let tree = parser.parse(code.as_bytes(), None)?;
        let mut spans = Vec::new();
        let mut cursor_byte = 0usize;
        let mut cursor = tree.walk();
        // The nodes around this one: asking a node for its parent walks down from the top every time.
        let mut above: Vec<Node<'_>> = Vec::new();
        loop {
            let node = cursor.node();
            let whole = atomic_kind(node.kind());
            if let Some(kind) = whole {
                push_range(&mut spans, code, &mut cursor_byte, node.start_byte(), node.end_byte(), kind);
            } else if cursor.goto_first_child() {
                above.push(node);
                continue;
            } else {
                let kind = classify_leaf(node, &above, code);
                push_range(&mut spans, code, &mut cursor_byte, node.start_byte(), node.end_byte(), kind);
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    if cursor_byte < code.len() {
                        push_span(&mut spans, &code[cursor_byte..], TokenKind::Plain);
                    }
                    return Some(spans);
                }
                above.pop();
            }
        }
    })
}

/// Composite AST node kinds painted as one unit without descending into children.
fn atomic_kind(kind: &str) -> Option<TokenKind> {
    match kind {
        "line_comment" | "block_comment" | "comment" => Some(TokenKind::Comment),
        "string_literal"
        | "raw_string_literal"
        | "char_literal"
        | "byte_string_literal"
        | "string"
        | "template_string" => Some(TokenKind::String),
        "integer_literal"
        | "float_literal"
        | "decimal_integer_literal"
        | "hex_integer_literal"
        | "octal_integer_literal"
        | "binary_integer_literal"
        | "decimal_floating_point_literal"
        | "hex_floating_point_literal"
        | "number"
        | "boolean_literal"
        | "true"
        | "false" => Some(TokenKind::Number),
        "attribute_item" | "inner_attribute_item" => Some(TokenKind::Macro),
        "predefined_type"
        | "integral_type"
        | "floating_point_type"
        | "boolean_type"
        | "void_type"
        | "primitive_type" => Some(TokenKind::Type),
        _ => None,
    }
}

fn classify_leaf(node: Node<'_>, above: &[Node<'_>], code: &str) -> TokenKind {
    let kind = node.kind();
    let (start, end) = (node.start_byte(), node.end_byte());
    let text = if start <= end && end <= code.len() && code.is_char_boundary(start) && code.is_char_boundary(end) {
        &code[start..end]
    } else {
        return TokenKind::Plain;
    };

    if matches!(
        kind,
        "type_identifier"
            | "primitive_type"
            | "predefined_type"
            | "integral_type"
            | "floating_point_type"
            | "boolean_type"
            | "void_type"
            | "self_type"
    ) || text == "Self"
    {
        return TokenKind::Type;
    }

    if matches!(kind, "self" | "super" | "crate" | "this" | "null" | "undefined" | "nullptr") {
        return TokenKind::Keyword;
    }

    if let Some((parent, further)) = above.split_last() {
        let pk = parent.kind();
        if pk == "macro_invocation" {
            if parent.child_by_field_name("macro").is_some_and(|m| m.id() == node.id()) || text == "!" {
                return TokenKind::Macro;
            }
        }
        if matches!(
            pk,
            "function_item" | "function_declaration" | "method_declaration" | "method_definition"
        ) && parent.child_by_field_name("name").is_some_and(|n| n.id() == node.id())
        {
            return TokenKind::Function;
        }
        if pk == "method_invocation"
            && parent.child_by_field_name("name").is_some_and(|n| n.id() == node.id())
        {
            return TokenKind::Function;
        }
        if pk == "call_expression"
            && parent.child_by_field_name("function").is_some_and(|f| f.id() == node.id())
        {
            return TokenKind::Function;
        }
        if pk == "field_expression"
            && parent.child_by_field_name("field").is_some_and(|f| f.id() == node.id())
            && further.last().is_some_and(|gp| {
                gp.kind() == "call_expression"
                    && gp.child_by_field_name("function").is_some_and(|f| f.id() == parent.id())
            })
        {
            return TokenKind::Function;
        }
        if pk == "member_expression"
            && parent.child_by_field_name("property").is_some_and(|f| f.id() == node.id())
            && further.last().is_some_and(|gp| {
                gp.kind() == "call_expression"
                    && gp.child_by_field_name("function").is_some_and(|f| f.id() == parent.id())
            })
        {
            return TokenKind::Function;
        }
    }

    if is_keyword(text) {
        TokenKind::Keyword
    } else if is_operator(kind, text) {
        TokenKind::Operator
    } else {
        TokenKind::Plain
    }
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "pub"
            | "let"
            | "mut"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "match"
            | "if"
            | "else"
            | "return"
            | "async"
            | "await"
            | "use"
            | "mod"
            | "const"
            | "static"
            | "for"
            | "while"
            | "loop"
            | "in"
            | "break"
            | "continue"
            | "where"
            | "as"
            | "ref"
            | "move"
            | "dyn"
            | "unsafe"
            | "extern"
            | "type"
            | "class"
            | "interface"
            | "extends"
            | "implements"
            | "import"
            | "export"
            | "from"
            | "default"
            | "function"
            | "var"
            | "new"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "throws"
            | "def"
            | "void"
            | "public"
            | "private"
            | "protected"
            | "final"
            | "abstract"
            | "package"
            | "instanceof"
            | "typeof"
            | "switch"
            | "case"
    )
}

fn is_operator(kind: &str, text: &str) -> bool {
    kind == text
        && !text.is_empty()
        && text
            .bytes()
            .all(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^' | b'~' | b'?'))
}

fn push_range(
    spans: &mut Vec<HighlightSpan>,
    code: &str,
    cursor_byte: &mut usize,
    start: usize,
    end: usize,
    kind: TokenKind,
) {
    if start < *cursor_byte || start > end || end > code.len() {
        return;
    }
    if !code.is_char_boundary(start) || !code.is_char_boundary(end) {
        return;
    }
    if start > *cursor_byte {
        push_span(spans, &code[*cursor_byte..start], TokenKind::Plain);
    }
    if end > start {
        push_span(spans, &code[start..end], kind);
    }
    *cursor_byte = end;
}

fn push_span(spans: &mut Vec<HighlightSpan>, text: &str, kind: TokenKind) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(HighlightSpan { text: text.to_string(), kind });
}

/// Fast single-pass lexical highlighter for non-tree-sitter file types.
fn tokenize_fallback(code: &str) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let bytes = code.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Line comments: //, #, or -- (SQL/Lua)
        if (b == b'/' && bytes.get(i + 1) == Some(&b'/'))
            || b == b'#'
            || (b == b'-' && bytes.get(i + 1) == Some(&b'-'))
        {
            push_span(&mut spans, &code[i..], TokenKind::Comment);
            break;
        }
        // Quoted strings (only treat single quotes as strings when closed on this line, to spare apostrophes).
        if b == b'"' || b == b'`' || b == b'\'' {
            if let Some(end) = find_string_end(bytes, i, b) {
                push_span(&mut spans, &code[i..end], TokenKind::String);
                i = end;
                continue;
            }
        }
        // Numeric literals
        if b.is_ascii_digit() && !prev_is_ident(bytes, i) {
            let mut j = i + 1;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.' || bytes[j] == b'_')
            {
                j += 1;
            }
            push_span(&mut spans, &code[i..j], TokenKind::Number);
            i = j;
            continue;
        }
        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let word = &code[i..j];
            let kind = if is_fallback_keyword(word) {
                TokenKind::Keyword
            } else if matches!(word, "true" | "false") {
                TokenKind::Number
            } else {
                TokenKind::Plain
            };
            push_span(&mut spans, word, kind);
            i = j;
            continue;
        }
        // Advance one UTF-8 char as Plain
        let ch_len = code[i..].chars().next().map_or(1, char::len_utf8);
        push_span(&mut spans, &code[i..i + ch_len], TokenKind::Plain);
        i += ch_len;
    }

    spans
}

fn find_string_end(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return Some(i + 1);
        }
        i += 1;
    }
    if quote == b'\'' {
        None
    } else {
        Some(bytes.len())
    }
}

fn prev_is_ident(bytes: &[u8], i: usize) -> bool {
    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn is_fallback_keyword(word: &str) -> bool {
    is_keyword(word)
        || matches!(
            word,
            "and"
                | "or"
                | "not"
                | "is"
                | "with"
                | "none"
                | "None"
                | "null"
                | "NULL"
                | "SELECT"
                | "FROM"
                | "WHERE"
                | "INSERT"
                | "UPDATE"
                | "DELETE"
                | "TABLE"
                | "CREATE"
                | "ALTER"
                | "DROP"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_code_is_coloured_at_once() {
        for (lang, code) in [("rust", format!("{}{}", "(".repeat(8_000), ")".repeat(8_000))), ("js", format!("a{}", ".b()".repeat(4_000)))] {
            let begun = std::time::Instant::now();
            let spans = highlight_block(lang, &code).unwrap();
            assert_eq!(spans.iter().map(|s| s.text.len()).sum::<usize>(), code.len());
            assert!(begun.elapsed().as_millis() < 1_500, "{lang} took {:?}", begun.elapsed());
        }
    }

    fn joined(spans: &[HighlightSpan]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn has_kind(spans: &[HighlightSpan], text: &str, kind: TokenKind) -> bool {
        spans.iter().any(|s| s.text == text && s.kind == kind)
    }

    #[test]
    fn detects_supported_languages_case_insensitively() {
        assert_eq!(detect_language(Path::new("src/main.rs")), SyntaxLang::Rust);
        assert_eq!(detect_language(Path::new("web/app.TS")), SyntaxLang::TypeScript);
        assert_eq!(detect_language(Path::new("web/app.tsx")), SyntaxLang::Tsx);
        assert_eq!(detect_language(Path::new("scripts/run.mjs")), SyntaxLang::JavaScript);
        assert_eq!(detect_language(Path::new("src/Main.java")), SyntaxLang::Java);
        assert_eq!(detect_language(Path::new("Cargo.toml")), SyntaxLang::Fallback);
    }

    #[test]
    fn highlights_rust_and_preserves_exact_text() {
        let code = r#"pub fn greet(name: &str) -> String { println!("hi"); } // note"#;
        let spans = highlight_line(SyntaxLang::Rust, code);
        assert_eq!(joined(&spans), code);
        assert!(has_kind(&spans, "pub", TokenKind::Keyword));
        assert!(has_kind(&spans, "fn", TokenKind::Keyword));
        assert!(has_kind(&spans, "greet", TokenKind::Function));
        assert!(has_kind(&spans, "str", TokenKind::Type));
        assert!(has_kind(&spans, "String", TokenKind::Type));
        assert!(has_kind(&spans, "println!", TokenKind::Macro));
        assert!(has_kind(&spans, r#""hi""#, TokenKind::String));
        assert!(has_kind(&spans, "// note", TokenKind::Comment));
    }

    #[test]
    fn highlights_typescript_and_preserves_exact_text() {
        let code = r#"export const count: number = 42; // answer"#;
        let spans = highlight_line(SyntaxLang::TypeScript, code);
        assert_eq!(joined(&spans), code);
        assert!(has_kind(&spans, "export", TokenKind::Keyword));
        assert!(has_kind(&spans, "const", TokenKind::Keyword));
        assert!(has_kind(&spans, "number", TokenKind::Type));
        assert!(has_kind(&spans, "42", TokenKind::Number));
        assert!(has_kind(&spans, "// answer", TokenKind::Comment));
    }

    #[test]
    fn highlights_java_and_preserves_exact_text() {
        let code = r#"public class Demo { private int size = 7; }"#;
        let spans = highlight_line(SyntaxLang::Java, code);
        assert_eq!(joined(&spans), code);
        assert!(has_kind(&spans, "public", TokenKind::Keyword));
        assert!(has_kind(&spans, "class", TokenKind::Keyword));
        assert!(has_kind(&spans, "private", TokenKind::Keyword));
        assert!(has_kind(&spans, "int", TokenKind::Type));
        assert!(has_kind(&spans, "7", TokenKind::Number));
    }

    #[test]
    fn highlights_fallback_and_preserves_exact_text() {
        let code = r#"version = 12 # "quoted" comment"#;
        let spans = highlight_line(SyntaxLang::Fallback, code);
        assert_eq!(joined(&spans), code);
        assert!(has_kind(&spans, "12", TokenKind::Number));
        assert!(has_kind(&spans, r#"# "quoted" comment"#, TokenKind::Comment));

        let prose = "it's a \"test\" value with def x = 3";
        let prose_spans = highlight_line(SyntaxLang::Fallback, prose);
        assert_eq!(joined(&prose_spans), prose);
        assert!(has_kind(&prose_spans, r#""test""#, TokenKind::String));
        assert!(has_kind(&prose_spans, "def", TokenKind::Keyword));
        assert!(has_kind(&prose_spans, "3", TokenKind::Number));
    }

    #[test]
    fn a_code_block_is_coloured_by_the_name_on_its_fence() {
        let code = "// adds\npub fn add(a: u32) -> u32 {\n    a + 1\n}";
        let spans = highlight_block("rust,ignore", code).unwrap();
        assert_eq!(spans.iter().map(|s| s.text.as_str()).collect::<String>(), code);
        let kind = |word: &str| spans.iter().find(|s| s.text.trim() == word).map(|s| s.kind);
        assert_eq!((kind("fn"), kind("add"), kind("// adds")), (Some(TokenKind::Keyword), Some(TokenKind::Function), Some(TokenKind::Comment)));
        // A language with no grammar here gets its words, strings and numbers; a comment ends with its line.
        let spans = highlight_block("newlang", "# note\nlet x = 12").unwrap();
        assert!(spans.iter().any(|s| s.kind == TokenKind::Number && s.text == "12"));
        for plain in ["", "text", "css"] {
            assert_eq!(highlight_block(plain, code), None);
        }
    }
}
