//! Mid-conversation provider switching for Hearth Desktop.
//!
//! Works in all four directions without ever writing to external agents' own stores:
//! - **API → API** (`OpenRouter` ↔ `Groq` ↔ `Mistral` ↔ `Google AI Studio` ↔ `Vercel` ↔ custom APIs):
//!   stays in the exact same Hearth-native JSONL file (`session_id: Some(sel.id)`) and replays the full
//!   verbatim message history to the newly chosen API provider.
//! - **CLI ↔ CLI, CLI → API, API → CLI**:
//!   runs a silent continuation hand-off under the hood (prompting for a folder first if switching from a
//!   folderless `General chat` API session to a local CLI coding agent), links `child_id -> parent_id` in
//!   `~/.hearth/thread-links.json` (no DB schema migration needed), focuses the continuing segment, and
//!   stitches the prior turns above a quiet `"Switched to …"` divider in the feed.

use super::HearthApp;
use crate::runs::RunKey;
use crate::ui::{format_prompt_with_attachments, provider_display_short};
use hearth_core::{build_handoff_prompt, Provider, RunChoice, RunRequest, SessionRecord};
use hyperpane::widgets::Ui;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const LINKS_FILE: &str = "thread-links.json";
const MAX_ANCESTORS: usize = 16;

/// Loads persisted `child_session_id -> parent_session_id` thread continuation links.
pub(crate) fn load_thread_links(state_dir: &Path) -> HashMap<String, String> {
    let path = state_dir.join(LINKS_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Atomically persists `child_session_id -> parent_session_id` thread continuation links.
pub(crate) fn save_thread_links(state_dir: &Path, links: &HashMap<String, String>) -> Result<(), String> {
    std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
    let path = state_dir.join(LINKS_FILE);
    let tmp = state_dir.join(format!("{LINKS_FILE}.{}.tmp", std::process::id()));
    let data = serde_json::to_vec_pretty(links).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Returns the chain of ancestor session IDs for `session_id`, oldest first (cycle-safe).
pub(crate) fn ancestors_of(links: &HashMap<String, String>, session_id: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(session_id);
    let mut cur = session_id;
    while chain.len() < MAX_ANCESTORS {
        let Some(parent) = links.get(cur) else {
            break;
        };
        if !seen.insert(parent.as_str()) {
            break;
        }
        chain.push(parent.clone());
        cur = parent.as_str();
    }
    chain.reverse();
    chain
}

fn main_folder_or_self(dir: &Path) -> PathBuf {
    hearth_core::repo::main_folder(dir).unwrap_or_else(|| dir.to_path_buf())
}

impl HearthApp {
    /// Handles picking another provider (and model) from the composer dropdown while viewing an existing session.
    pub(crate) fn pick_provider_for_session(&mut self, ui: &mut Ui, provider: Provider, choice: RunChoice) {
        let Some(sel) = self.state.selected_session().cloned() else {
            return;
        };
        if provider == sel.provider {
            self.state.pending_switch = None;
            let target = crate::run_choices::PickerTarget::Session {
                provider: sel.provider,
                session_id: sel.id.clone(),
            };
            let _ = self.run_choices.edited(self.db.as_ref(), &target, choice, None);
        } else {
            let _ = self.run_choices.edited(
                None,
                &crate::run_choices::PickerTarget::NewSession(provider),
                choice.clone(),
                None,
            );
            self.state.pending_switch = Some((sel.id, provider, choice));
        }
        self.state.sync_draft_provider_ui(ui, &self.ids);
        self.state.refresh_inspector(ui, &mut self.ids);
        self.run_picker.forget();
        self.sync_run_picker(ui);
        ui.focus(Some(self.ids.composer), false);
        ui.damage_all();
    }

    /// If the user chose a folder while switching a folderless API session to a CLI agent, keep the selected
    /// session intact and continue sending instead of opening a blank draft page.
    pub(crate) fn continue_switch_with_folder(&mut self, ui: &mut Ui, folder: PathBuf, then_send: bool) -> bool {
        let Some((sid, target, _)) = self.state.pending_switch.as_ref() else {
            return false;
        };
        let Some(sel) = self.state.selected_session() else {
            return false;
        };
        if sel.id != *sid || !target.uses_folder() {
            return false;
        }
        let main = main_folder_or_self(&folder);
        if let Some(name) = main.file_name() {
            self.keep_project(ui, &name.to_string_lossy());
        }
        self.state.draft_folder = Some(main);
        self.state.sync_draft_provider_ui(ui, &self.ids);
        self.state.refresh_inspector(ui, &mut self.ids);
        if then_send {
            self.handle_send_selected(ui);
        } else {
            ui.focus(Some(self.ids.composer), false);
        }
        true
    }

    /// Dispatches a send when the user selected a different provider in the composer for `sel`.
    /// Returns `true` when handled (either dispatched or paused waiting for a folder); `false` when no switch
    /// is pending and normal same-provider reply should proceed.
    pub(crate) fn try_send_switched(
        &mut self,
        ui: &mut Ui,
        sel: &SessionRecord,
        raw_prompt: &str,
        attachments: &[PathBuf],
    ) -> bool {
        let Some((sid, target, mut choice)) = self.state.pending_switch.clone() else {
            return false;
        };
        if sid != sel.id || target == sel.provider {
            self.state.pending_switch = None;
            return false;
        }
        // Pick up any effort/mode/model edits made in the composer after picking the target provider.
        if let Some((pt, current)) = self.run_picker.current() {
            if pt.provider() == target {
                choice = current.clone();
            }
        }
        let skip_permissions = self.config.provider(target).skip_permissions_headless;
        let full_prompt = format_prompt_with_attachments(raw_prompt, attachments);

        // 1. API -> API: continue directly in the exact same Hearth-native JSONL file!
        if !sel.provider.uses_folder() && !target.uses_folder() {
            self.state.pending_switch = None;
            ui.set_field_text(self.ids.composer, "");
            self.state.clear_attachments(ui, &mut self.ids);
            self.start_background_run(
                ui,
                RunRequest {
                    provider: target,
                    session_id: Some(sel.id.clone()),
                    repo: sel.repo.clone(),
                    cwd: sel.cwd.clone(),
                    model: choice.model,
                    effort: choice.effort,
                    mode: choice.mode,
                    tag: Some("switch".into()),
                    prompt: full_prompt,
                    skip_permissions,
                    handoff_from: None,
                },
            );
            self.state.show_newest(ui, &mut self.ids);
            return true;
        }

        // 2. API (General chat, no folder) -> CLI: ask for a workspace folder before spawning the CLI agent.
        let (repo, cwd) = if target.uses_folder() {
            let folder = sel
                .cwd
                .as_deref()
                .or(self.state.draft_folder.as_deref())
                .map(main_folder_or_self);
            let Some(dir) = folder else {
                self.choose_folder(ui, true);
                return true;
            };
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| sel.repo.clone());
            (name, Some(dir))
        } else {
            (sel.repo.clone(), sel.cwd.clone())
        };

        // 3. CLI <-> CLI, CLI -> API, or API (with folder) -> CLI: seamless in-thread continuation.
        self.state.pending_switch = None;
        self.state.draft_folder = None;
        ui.set_field_text(self.ids.composer, "");
        self.state.clear_attachments(ui, &mut self.ids);

        let mut prompt = build_handoff_prompt(sel, &full_prompt);
        if target.uses_folder() {
            if let Some(hint) = hearth_core::lore_handoff_hint(&repo, &self.state.diagnostics.lore_status) {
                prompt.push_str("\n\n");
                prompt.push_str(&hint);
            }
        }
        let handoff_from = format!("{}:{}", sel.provider.cli_name(), sel.short_id());
        self.start_background_run(
            ui,
            RunRequest {
                provider: target,
                session_id: None,
                repo,
                cwd,
                model: choice.model,
                effort: choice.effort,
                mode: choice.mode,
                tag: Some("switch".into()),
                prompt,
                skip_permissions,
                handoff_from: Some(handoff_from),
            },
        );
        if let Some(key) = self.state.runs.page.clone() {
            self.pending_continuation = Some((key, sel.id.clone()));
        }
        self.state.toast = Some(format!(
            "Continuing this chat with {}\u{2026}",
            provider_display_short(target)
        ));
        self.state.refresh_banner(ui, &self.ids);
        self.state.show_newest(ui, &mut self.ids);
        true
    }

    /// Links a newly learned continuation session back to its parent segment and focuses it seamlessly.
    pub(crate) fn on_continuation_learned(&mut self, ui: &mut Ui, key: &RunKey, child_id: &str) {
        let Some((pending_key, parent_id)) = self.pending_continuation.as_ref() else {
            return;
        };
        if pending_key != key || parent_id == child_id {
            return;
        }
        let parent_id = self.pending_continuation.take().unwrap().1;
        self.state.thread_links.insert(child_id.to_string(), parent_id);
        let _ = save_thread_links(&self.base_paths.hearth_state_dir, &self.state.thread_links);
        // Move focus smoothly onto the continuing segment if the user is still watching the parent.
        self.state.selected_session_id = Some(child_id.to_string());
        self.state.composing_new_session = false;
        self.state.runs.page = None;
        if self.state.view == crate::ui::ViewMode::Focus {
            self.state.refresh_inspector(ui, &mut self.ids);
            self.state.refresh_aux_pane(ui, &mut self.ids);
            self.state.refresh_topbar_breadcrumb(ui, &self.ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::tests::{test_app, TempStateDir};
    use crate::ui::tests_fixtures::{make_session, multi_repo_snapshot};
    use hearth_core::SessionStatus;
    use hyperpane::widgets::Ui;

    #[test]
    fn thread_links_round_trip_and_ancestors_resist_cycles() {
        let tmp = TempStateDir::new("thread-links");
        let mut links = HashMap::new();
        links.insert("s2".into(), "s1".into());
        links.insert("s3".into(), "s2".into());
        save_thread_links(&tmp.paths.hearth_state_dir, &links).unwrap();
        let loaded = load_thread_links(&tmp.paths.hearth_state_dir);
        assert_eq!(ancestors_of(&loaded, "s3"), vec!["s1", "s2"]);

        let mut cyc = HashMap::new();
        cyc.insert("a".into(), "b".into());
        cyc.insert("b".into(), "a".into());
        assert_eq!(ancestors_of(&cyc, "a"), vec!["b"]);
    }

    #[test]
    fn picking_another_provider_on_an_existing_session_sets_pending_switch_and_prompts_folder_for_api_to_cli() {
        let tmp = TempStateDir::new("api-to-cli-switch");
        let mut snap = multi_repo_snapshot();
        let mut api = make_session(
            "or-1",
            Provider::OpenRouter,
            "general",
            "deepseek/deepseek-v4.1-flash",
            "hola",
            "Hola!",
            SessionStatus::Idle,
            1,
        );
        api.cwd = None;
        snap.all_sessions.push(api);
        let (mut ui, mut app) = test_app(&tmp, snap, 1280.0, 800.0);
        app.state.select_session(&mut ui, &mut app.ids, "or-1".into());
        app.sync_run_picker(&mut ui);

        // Switch from folderless OpenRouter chat to Claude: composer reflects Claude & exposes Folder button.
        let choice = RunChoice { model: Some("sonnet".into()), effort: None, mode: hearth_core::RunMode::Default };
        app.pick_provider_for_session(&mut ui, Provider::Anthropic, choice);
        assert_eq!(app.state.active_composer_provider(), Provider::Anthropic);
        assert!(ui.nodes[app.ids.btn_folder].visible, "API -> CLI without a folder offers Folder button");

        // Pressing Send opens FolderBox instead of spawning Claude with no folder.
        ui.set_field_text(app.ids.composer, "now edit main.rs");
        app.handle_send_selected(&mut ui);
        assert!(app.folder_box.said(&ui).is_some(), "should ask for folder first");
        assert_eq!(ui.field_text(app.ids.composer), "now edit main.rs");
        assert!(app.state.pending_switch.is_some());
    }

    #[test]
    fn stitched_feed_shows_ancestor_messages_above_switch_divider() {
        let tmp = TempStateDir::new("stitched-feed");
        let mut snap = multi_repo_snapshot();
        let parent = make_session(
            "or-parent",
            Provider::OpenRouter,
            "parrots",
            "deepseek/deepseek-v4.1-flash",
            "Brainstorm the bug",
            "Looks like a race in focus.",
            SessionStatus::Idle,
            5,
        );
        let child = make_session(
            "claude-child",
            Provider::Anthropic,
            "parrots",
            "claude-sonnet-4-6",
            "Fix the race now",
            "Fixed in focus.rs.",
            SessionStatus::Idle,
            1,
        );
        snap.all_sessions.push(parent);
        snap.all_sessions.push(child);
        let (mut ui, mut app) = test_app(&tmp, snap, 1280.0, 800.0);
        app.state.thread_links.insert("claude-child".into(), "or-parent".into());
        app.state.select_session(&mut ui, &mut app.ids, "claude-child".into());

        fn collect(ui: &Ui, id: hyperpane::widgets::Id, out: &mut Vec<String>) {
            let t = ui.nodes[id].text();
            if !t.is_empty() {
                out.push(t.to_string());
            }
            for &c in &ui.nodes[id].children {
                collect(ui, c, out);
            }
        }
        let mut texts = Vec::new();
        collect(&ui, app.ids.insp_messages_list, &mut texts);
        assert!(texts.iter().any(|t| t.contains("Looks like a race in focus.")), "missing ancestor reply: {texts:?}");
        assert!(texts.iter().any(|t| t.contains("Switched to Claude")), "missing switch divider: {texts:?}");
        assert!(texts.iter().any(|t| t.contains("Fixed in focus.rs.")), "missing current reply: {texts:?}");
    }
}
