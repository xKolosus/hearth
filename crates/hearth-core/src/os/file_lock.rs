//! An exclusive lock on a small sidecar file, held for one read-modify-write of a shared JSON file: without it two
//! writers at once each read the old list, and one's change is lost. The data file itself is never locked, so
//! readers (other tools, Parrots) and its atomic replace are untouched.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

/// Held until dropped.
pub struct FileLock {
    file: File,
}

impl FileLock {
    /// Blocks until this handle holds `path` exclusively; the file is created if absent and never written.
    pub fn exclusive(path: &Path) -> Result<FileLock, String> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        file.lock().map_err(|e| format!("lock {}: {e}", path.display()))?;
        Ok(FileLock { file })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Closing the handle releases it too; unlocking first frees waiters without waiting for the close.
        let _ = self.file.unlock();
    }
}

/// The lock file beside `data`: `claims.json` → `claims.json.lock`.
pub fn lock_path_for(data: &Path) -> PathBuf {
    let mut s = data.as_os_str().to_owned();
    s.push(".lock");
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn the_lock_file_sits_beside_its_data() {
        assert_eq!(lock_path_for(Path::new("a/claims.json")), PathBuf::from("a/claims.json.lock"));
    }

    #[test]
    fn a_second_holder_waits_until_the_first_lets_go() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("x.lock");
        let inside = Arc::new(AtomicU32::new(0));
        let most = Arc::new(AtomicU32::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (path, inside, most) = (path.clone(), Arc::clone(&inside), Arc::clone(&most));
                std::thread::spawn(move || {
                    let _held = FileLock::exclusive(&path).unwrap();
                    let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    inside.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1, "never two holders at once");
    }
}
