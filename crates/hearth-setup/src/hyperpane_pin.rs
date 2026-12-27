//! Hyperpane is pinned by its commit in three places. They must name the same one, and nothing may go back to a copy that
//! happens to lie beside this repository: a fresh clone would not build.

use std::path::{Path, PathBuf};

const FROM: &str = "https://github.com/xKolosus/hyperpane.git";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The text of `key = "…"` in one line of a manifest.
fn text_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_once(&format!("{key} = \""))?.1.split('"').next()
}

/// Name, address and commit of each Hyperpane package that a manifest asks for.
fn pins(manifest: &str) -> Vec<(&str, Option<&str>, Option<&str>)> {
    let of = |line: &str| ["hyperpane", "hyperpane-web"].into_iter().find(|name| line.starts_with(&format!("{name} = ")));
    manifest.lines().filter_map(|line| Some((of(line)?, text_of(line, "git"), text_of(line, "rev")))).collect()
}

/// Whether `text` names the folder `hyperpane` beside something, however its path is written.
fn names_a_copy_beside(text: &str) -> bool {
    // In two parts, or this file would name it too.
    let beside = concat!("..", "/hyperpane");
    let text = text.replace("\\\\", "/").replace('\\', "/");
    // Another folder may begin with the same letters.
    let goes_on = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    text.match_indices(beside).any(|(at, _)| !text[at + beside.len()..].starts_with(goes_on))
}

/// The locked `source = "…"` line for package `name` in a Cargo.lock.
fn locked(lock: &str, name: &str) -> Option<String> {
    let block = lock.split("[[package]]").find(|b| b.lines().any(|l| l == format!("name = \"{name}\"")))?;
    block.lines().find_map(|l| text_of(l, "source")).map(str::to_string)
}

#[test]
fn hyperpane_is_the_same_commit_everywhere() {
    let file = read("hyperpane.rev");
    let rev = file.trim();
    assert!(rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()), "hyperpane.rev: {rev:?}");
    let pin = |name| (name, Some(FROM), Some(rev));
    assert_eq!(pins(&read("Cargo.toml")), [pin("hyperpane"), pin("hyperpane-web")], "Cargo.toml");
    assert_eq!(pins(&read("phone/Cargo.toml")), [pin("hyperpane")], "phone/Cargo.toml");
    let own = [".cargo/hyperpane-local.toml", "phone/.cargo/hyperpane-local.toml"].iter().any(|p| root().join(p).exists());
    if !own {
        let want = Some(format!("git+{FROM}?rev={rev}#{rev}"));
        for (file, name) in [("Cargo.lock", "hyperpane"), ("Cargo.lock", "hyperpane-web"), ("phone/Cargo.lock", "hyperpane")] {
            assert_eq!(locked(&read(file), name), want, "{file}: {name}");
        }
    }
}

#[test]
fn nothing_is_built_from_a_copy_of_hyperpane_beside_this_one() {
    let out = std::process::Command::new("git").arg("-C").arg(root()).args(["ls-files", "-z"]).output();
    let Some(out) = out.ok().filter(|o| o.status.success()) else {
        eprintln!("not a git checkout: nothing to look through");
        return;
    };
    let tracked = String::from_utf8(out.stdout).expect("paths in UTF-8");
    // An example ends in `.example`, so it is none of these. Words for people may name any folder.
    let is_built = |path: &&str| {
        let kind = Path::new(path).extension().and_then(|e| e.to_str());
        matches!(kind, Some("rs" | "toml" | "sh" | "yml" | "yaml" | "ps1" | "py" | "java"))
    };
    let looked: Vec<&str> = tracked.split('\0').filter(is_built).collect();
    assert!(looked.contains(&"phone/android/build.sh") && looked.contains(&"Cargo.toml"), "{} files", looked.len());
    // One that was deleted and is not committed yet cannot be read.
    let names_it = |path: &&&str| std::fs::read(root().join(path)).is_ok_and(|b| names_a_copy_beside(&String::from_utf8_lossy(&b)));
    let wrong: Vec<_> = looked.iter().filter(names_it).collect();
    assert!(wrong.is_empty(), "these name a Hyperpane beside this repository: {wrong:?}");
}

#[test]
fn a_copy_beside_is_known_in_every_spelling() {
    let beside = concat!("..", "/hyperpane");
    for text in [format!("path = \"../{beside}\""), format!("x={beside}/android/java"), beside.replace('/', "\\"), beside.replace('/', "\\\\")] {
        assert!(names_a_copy_beside(&text), "{text}");
    }
    for text in [format!("gitdir: {beside}-engine/.git"), format!("{beside}.rev"), "crates/hyperpane/x".into()] {
        assert!(!names_a_copy_beside(&text), "{text}");
    }
}
