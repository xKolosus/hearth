//! An agent's answer is Markdown. On a phone its blocks are told apart; signs inside a line that only mean style go.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Text(String),
    Heading(String),
    /// Its sign (`•` or `2.`) and its text.
    Point(String, String),
    Code(String),
}

pub fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    // Whether the last block goes on with the next line.
    let mut open = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            match code.take() {
                Some(lines) => out.push(Block::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            open = false;
        } else if let Some(lines) = &mut code {
            lines.push(line);
        } else if t.is_empty() || t.chars().all(|c| "-*_".contains(c)) && t.len() >= 3 {
            open = false;
        } else if let Some(h) = heading(t) {
            out.push(Block::Heading(plain(h)));
            open = false;
        } else if t.starts_with('|') {
            // A table: a line for each row, without the ruler under its head.
            if !t.chars().all(|c| "|-: ".contains(c)) {
                let cells: Vec<String> = t.trim_matches('|').split('|').map(|c| plain(c.trim())).collect();
                out.push(Block::Text(cells.join("  ·  ")));
            }
            open = false;
        } else if let Some((sign, rest)) = point(t) {
            out.push(Block::Point(sign, plain(rest)));
            open = true;
        } else {
            match out.last_mut() {
                Some(Block::Text(s) | Block::Point(_, s)) if open => {
                    s.push(' ');
                    s.push_str(&plain(t));
                }
                _ => out.push(Block::Text(plain(t))),
            }
            open = true;
        }
    }
    if let Some(lines) = code {
        out.push(Block::Code(lines.join("\n")));
    }
    out
}

fn heading(t: &str) -> Option<&str> {
    let rest = t.trim_start_matches('#');
    (rest.len() < t.len() && rest.starts_with(' ')).then(|| rest.trim())
}

fn point(t: &str) -> Option<(String, &str)> {
    if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|s| t.strip_prefix(s)) {
        return Some(("•".into(), rest.trim_start()));
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let rest = t[digits..].strip_prefix(". ")?;
    (1..=3).contains(&digits).then(|| (format!("{}.", &t[..digits]), rest))
}

/// Without `**`, backticks and the address behind a link's words.
fn plain(t: &str) -> String {
    let t = t.replace("**", "").replace('`', "");
    let (mut out, mut rest) = (String::new(), t.as_str());
    while let Some(a) = rest.find('[') {
        let link = rest[a..].find("](").and_then(|m| Some((a + m, a + m + rest[a + m..].find(')')?)));
        let Some((mid, end)) = link else { break };
        out += &rest[..a];
        out += &rest[a + 1..mid];
        rest = &rest[end + 1..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_falls_into_its_blocks() {
        let text = "## Done\nThe **build** passes\nnow.\n\n- one `a`\n- two\n  more\n2. [docs](https://x.y/z) here\n```rust\nlet a = 1;\n\nb();\n```\n---\n| a | b |\n|---|---|\n| 1 | 2 |\nend";
        let t = |s: &str| Block::Text(s.into());
        let p = |a: &str, s: &str| Block::Point(a.into(), s.into());
        let want = [
            Block::Heading("Done".into()), t("The build passes now."), p("•", "one a"), p("•", "two more"), p("2.", "docs here"),
            Block::Code("let a = 1;\n\nb();".into()), t("a  ·  b"), t("1  ·  2"), t("end"),
        ];
        assert_eq!(blocks(text), want);
    }

    #[test]
    fn half_an_answer_loses_nothing() {
        assert_eq!(blocks("```\nlet a"), [Block::Code("let a".into())]);
        assert_eq!(blocks("see [this"), [Block::Text("see [this".into())]);
        assert_eq!(blocks("3.5 GB é"), [Block::Text("3.5 GB é".into())]);
    }
}
