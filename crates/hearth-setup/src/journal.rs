//! What an install did, so that a failure or a cancel undoes it, last thing first.

use crate::registry::{self, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
enum Undo {
    RemoveFile(PathBuf),
    /// Only if it is empty: what someone else put there since stays.
    RemoveFolder(PathBuf),
    RenameBack { from: PathBuf, to: PathBuf },
    WriteFile(PathBuf, Vec<u8>),
    Value { key: String, name: String, old: Option<Value> },
    RemoveKey(String),
}

#[derive(Debug, Default)]
pub struct Journal {
    done: Vec<Undo>,
}

impl Journal {
    /// Makes `dir` and the folders above it that are not there.
    pub fn make_folder(&mut self, dir: &Path) -> Result<(), String> {
        let missing: Vec<&Path> = dir.ancestors().take_while(|d| !d.exists()).collect();
        for d in missing.into_iter().rev() {
            fs::create_dir(d).map_err(|e| format!("Could not make the folder {}: {e}", d.display()))?;
            self.done.push(Undo::RemoveFolder(d.into()));
        }
        Ok(())
    }

    /// Writes a file that is not there yet, down to the disk.
    pub fn write_new(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let failed = |e: std::io::Error| format!("Could not write {}: {e}", path.display());
        let _ = fs::remove_file(path);
        let mut f = fs::File::create_new(path).map_err(failed)?;
        // Only a file this made is taken away again; it is noted before it is filled, as a full disk stops halfway.
        self.done.push(Undo::RemoveFile(path.into()));
        f.write_all(bytes).and_then(|()| f.sync_all()).map_err(failed)
    }

    pub fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        fs::rename(from, to).map_err(|e| format!("Could not replace {}: {e}", to.display()))?;
        self.done.push(Undo::RenameBack { from: from.into(), to: to.into() });
        Ok(())
    }

    /// `path` is about to be written over by someone else's code (a shortcut): keeps what it holds now.
    pub fn keep_file(&mut self, path: &Path) {
        self.done.push(match fs::read(path) {
            Ok(old) => Undo::WriteFile(path.into(), old),
            Err(_) => Undo::RemoveFile(path.into()),
        });
    }

    pub fn set_value(&mut self, key: &str, name: &str, value: &Value) -> Result<(), String> {
        let old = registry::get(key, name)?;
        if !registry::key_exists(key) {
            self.done.push(Undo::RemoveKey(key.into()));
        }
        registry::set(key, name, value)?;
        self.done.push(Undo::Value { key: key.into(), name: name.into(), old });
        Ok(())
    }

    /// Puts everything back. Goes on past what fails, and says what that was.
    pub fn undo(self) -> Result<(), String> {
        let failed: Vec<String> = self.done.into_iter().rev().filter_map(|u| undo_one(u).err()).collect();
        if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
    }
}

fn undo_one(u: Undo) -> Result<(), String> {
    let file = |r: std::io::Result<()>, path: &Path| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    };
    match u {
        Undo::RemoveFile(p) => file(fs::remove_file(&p), &p),
        Undo::RemoveFolder(p) => {
            let _ = fs::remove_dir(&p);
            Ok(())
        }
        Undo::RenameBack { from, to } => file(fs::rename(&to, &from), &to),
        Undo::WriteFile(p, old) => file(fs::write(&p, old), &p),
        Undo::Value { key, name, old: Some(v) } => registry::set(&key, &name, &v),
        Undo::Value { key, name, old: None } => registry::delete_value(&key, &name),
        Undo::RemoveKey(key) => registry::delete_key(&key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_could_not_be_made_leaves_nothing_to_undo() {
        let dir = std::env::temp_dir().join(format!("hearth-setup-journal-{}", std::process::id()));
        let in_the_way = dir.join("app.new");
        fs::create_dir_all(&in_the_way).unwrap();
        let mut j = Journal::default();
        j.write_new(&dir.join("made"), b"x").unwrap();
        assert!(j.write_new(&in_the_way, b"x").is_err());
        assert_eq!(j.undo(), Ok(()), "all of it was put back");
        assert!(in_the_way.is_dir() && !dir.join("made").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
