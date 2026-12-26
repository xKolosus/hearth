//! What was written and not sent, kept on disk: a close, an update or a power cut loses none of it. The files attached to it
//! are kept by their path.

use crate::controller::HearthApp;
use crate::ui::Draft;
use hyperpane::widgets::Ui;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const FILE: &str = "unsent.json";

/// Every draft by its session (`None`: a new one), the open one among them, and the message of a session that never began.
pub type Unsent = (HashMap<Option<String>, Draft>, Option<String>);

pub struct DraftFile {
    path: PathBuf,
    /// What the file must say and does not yet; empty when it must go.
    due: Mutex<Option<String>>,
    /// Held while the file is written, so that an older text never lands after a newer one.
    writing: Mutex<()>,
}

/// The file of this program's window, for its last moment.
static AT_CLOSE: OnceLock<Arc<DraftFile>> = OnceLock::new();

/// Writes what is not written yet, before the window is gone.
pub fn save_last() {
    if let Some(file) = AT_CLOSE.get() {
        file.save();
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl DraftFile {
    pub fn new(state_dir: &Path) -> Self {
        DraftFile { path: state_dir.join(FILE), due: Mutex::new(None), writing: Mutex::new(()) }
    }

    pub fn load(&self) -> Unsent {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let all: Value = serde_json::from_str(&text).unwrap_or_default();
        let sessions = all["sessions"].as_object().into_iter().flatten().map(|(id, v)| (Some(id.clone()), draft(v)));
        let drafts = sessions.chain([(None, draft(&all["new"]))]).filter(|(_, d)| !d.is_empty()).collect();
        (drafts, all["not_begun"].as_str().map(str::to_string))
    }

    /// The file is to say this. It does so with the next [`DraftFile::save_soon`] or [`DraftFile::save`].
    fn note(&self, (drafts, not_begun): &Unsent) {
        let mut all = Map::new();
        let mut sessions = Map::new();
        for (id, d) in drafts {
            let said = json!({ "text": d.text, "files": d.files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>() });
            match id {
                Some(id) => drop(sessions.insert(id.clone(), said)),
                None => drop(all.insert("new".into(), said)),
            }
        }
        if !sessions.is_empty() {
            all.insert("sessions".into(), sessions.into());
        }
        if let Some(text) = not_begun {
            all.insert("not_begun".into(), json!(text));
        }
        *locked(&self.due) = Some(if all.is_empty() { String::new() } else { Value::from(all).to_string() });
    }

    /// Once a second: writes on a thread of its own, as a disk can be slow.
    pub fn save_soon(self: &Arc<Self>) {
        if locked(&self.due).is_some() {
            let file = Arc::clone(self);
            std::thread::spawn(move || file.save());
        }
    }

    pub fn save_at_close(self: &Arc<Self>) {
        let _ = AT_CLOSE.set(Arc::clone(self));
    }

    fn save(&self) {
        let _one = locked(&self.writing);
        let Some(text) = locked(&self.due).take() else { return };
        if self.write(&text).is_err() {
            // Tried again in a second, unless something newer is due by then.
            locked(&self.due).get_or_insert(text);
        }
    }

    fn write(&self, text: &str) -> std::io::Result<()> {
        if text.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let new = self.path.with_extension("json.new");
        let mut file = std::fs::File::create(&new)?;
        file.write_all(text.as_bytes())?;
        // On the disk before it takes the old one's place, or a power cut leaves an empty file.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&new, &self.path)
    }
}

fn draft(v: &Value) -> Draft {
    Draft {
        text: v["text"].as_str().unwrap_or_default().to_string(),
        files: v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(PathBuf::from)).collect(),
    }
}

impl HearthApp {
    /// Hands what is written to its file when it changed. Runs after every event, so it copies nothing while all is the same.
    pub(crate) fn note_drafts(&mut self, ui: &Ui) {
        let Some(open) = &self.state.box_of else { return };
        let (text, files) = (ui.field_text(self.ids.composer), &self.state.pending_attachments);
        let written = !text.trim().is_empty() || !files.is_empty();
        let (noted, not_begun) = &self.drafts_noted;
        let same_box = match noted.get(open) {
            Some(d) => written && d.text == text && d.files == *files,
            None => !written,
        };
        let others = self.state.drafts.iter().filter(|(id, d)| *id != open && !d.is_empty());
        let same = same_box
            && *not_begun == self.state.unsent
            && noted.len() == others.clone().count() + usize::from(written)
            && others.clone().all(|(id, d)| noted.get(id) == Some(d));
        if same {
            return;
        }
        let mut now: HashMap<_, _> = others.map(|(id, d)| (id.clone(), d.clone())).collect();
        if written {
            now.insert(open.clone(), Draft { text: text.to_string(), files: files.clone() });
        }
        self.drafts_noted = (now, self.state.unsent.clone());
        self.draft_file.note(&self.drafts_noted);
    }

    #[cfg(test)]
    pub(crate) fn save_drafts_now(&mut self, ui: &Ui) {
        self.note_drafts(ui);
        self.draft_file.save();
    }
}
