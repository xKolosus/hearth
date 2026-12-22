//! Edits of the user's PATH as text: one folder added or taken out, everything else kept byte for byte.

use std::path::Path;

/// PATH with `folder` at its end; `None` when it is there already. `expand` gives an entry with its `%NAMES%` filled in.
pub fn add(path: &str, folder: &Path, expand: impl Fn(&str) -> String) -> Option<String> {
    if path.split(';').any(|e| is(e, folder, &expand)) {
        return None;
    }
    let folder = folder.display();
    Some(match path {
        "" => folder.to_string(),
        p if p.ends_with(';') => format!("{p}{folder}"),
        p => format!("{p};{folder}"),
    })
}

/// PATH without `folder`; `None` when it is not there.
pub fn remove(path: &str, folder: &Path, expand: impl Fn(&str) -> String) -> Option<String> {
    let kept: Vec<&str> = path.split(';').filter(|e| !is(e, folder, &expand)).collect();
    (kept.len() < path.split(';').count()).then(|| kept.join(";"))
}

/// Whether PATH entry `entry` names `folder`, however it is written.
fn is(entry: &str, folder: &Path, expand: &impl Fn(&str) -> String) -> bool {
    let plain = |s: &str| s.trim().trim_matches('"').replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let entry = plain(&expand(entry));
    !entry.is_empty() && entry == plain(&folder.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\ana\AppData\Local\Programs\Hearth";

    fn expand(s: &str) -> String {
        s.replace("%LOCALAPPDATA%", r"C:\Users\ana\AppData\Local")
    }

    #[test]
    fn a_folder_is_added_once_at_the_end() {
        let add = |p: &str| add(p, Path::new(DIR), expand);
        assert_eq!(add("").unwrap(), DIR);
        assert_eq!(add(r"C:\a;%B%\c").unwrap(), format!(r"C:\a;%B%\c;{DIR}"));
        assert_eq!(add(r"C:\a;").unwrap(), format!(r"C:\a;{DIR}"), "no empty entry after a trailing semicolon");
        for there in [
            DIR.to_string(),
            format!(r"C:\a;{}\;C:\b", DIR.to_uppercase()),
            format!("\"{DIR}\""),
            r"C:\a;%LOCALAPPDATA%\Programs\Hearth".to_string(),
        ] {
            assert_eq!(add(&there), None, "{there}");
        }
        assert!(add(&format!(r"{DIR}\old")).is_some(), "a folder inside it is another folder");
    }

    #[test]
    fn removing_it_keeps_the_rest_as_it_was() {
        let remove = |p: &str| remove(p, Path::new(DIR), expand);
        assert_eq!(remove(&format!(r"C:\a;{DIR};%B%\c;")).unwrap(), r"C:\a;%B%\c;");
        assert_eq!(remove(DIR).unwrap(), "");
        assert_eq!(remove(r"C:\a;;C:\b"), None);
        for before in [r"C:\a", r"C:\a;%B%\c"] {
            let with = add(before, Path::new(DIR), expand).unwrap();
            assert_eq!(remove(&with).unwrap(), before, "add, then remove");
        }
    }
}
