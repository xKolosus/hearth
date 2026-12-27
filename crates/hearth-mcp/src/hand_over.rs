//! `hearth_hand_over`: this agent gives a task to a new one, of any assistant. It works in the background; the answer comes
//! as a message (`hearth_core::hand_over`).

use crate::anvil_tools::opt_bool;
use crate::identity;
use crate::server::{opt_provider, opt_str, provider_slugs, req_str, tool_result};
use chrono::Utc;
use hearth_core::hand_over::HandOver;
use hearth_core::mailbox::receiver;
use hearth_core::route::{pick_live, Route};
use hearth_core::{load_fast_snapshot, HearthConfig, HearthPaths};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

const NAME: &str = "hearth_hand_over";

pub fn tool_def() -> Value {
    json!({
        "name": NAME,
        "description": "Give a task to a new agent, of another model or provider too: a review, a search, a change. Returns at once; its answer comes to you as a message (hearth_wait). It knows only what `task` says. Not for what a few calls of your own would do.",
        "inputSchema": {
            "type": "object",
            "required": ["task"],
            "properties": {
                "task": { "type": "string", "description": "Goal, where to look, what the answer must hold." },
                "for": { "type": "string", "description": "Kind of work, and the person's settings pick the model: chores, docs, implementer-easy, implementer-hard, deep (a hard review; default)." },
                "provider": { "type": "string", "enum": provider_slugs(), "description": "Instead of `for`." },
                "model": { "type": "string", "description": "With `provider`." },
                "write": { "type": "boolean", "description": "It may change files, in a copy of the last commit; the answer says where. Default: it only reads." },
                "again": { "type": "string", "description": "Name or session of an agent you gave a task before: it goes on with this one. Only with `task`." },
                "folder": { "type": "string", "description": "Default: yours." },
                "session_id": { "type": "string", "description": identity::SESSION_ID }
            }
        }
    })
}

/// Runs the tool; `None` if `name` is not it.
pub fn call(paths: &HearthPaths, name: &str, args: &Map<String, Value>) -> Option<Value> {
    if name != NAME {
        return None;
    }
    let started = plan(paths, args).and_then(|(h, who)| h.start_guarded(paths).map(|()| who));
    Some(match started {
        Ok(who) => tool_result(format!("{who} has it. The answer comes to you as a message; go on with other work, or wait with hearth_wait."), false),
        Err(e) => tool_result(e, true),
    })
}

/// The task as it will start, and who gets it.
pub(crate) fn plan(paths: &HearthPaths, args: &Map<String, Value>) -> Result<(HandOver, String), String> {
    let task = req_str(args, "task")?.to_string();
    let asker = identity::bind(paths, opt_str(args, "session_id")?)?;
    let config = HearthConfig::load(paths);
    let known = load_fast_snapshot(paths).map(|s| s.all_sessions).unwrap_or_default();
    let me = known.iter().find(|s| s.id == asker);
    let unasked = hearth_core::claude::works_unasked(&paths.claude_projects_dir, &asker);
    if let Some(who) = opt_str(args, "again")? {
        if let Some(other) = ["for", "provider", "model", "write", "folder"].into_iter().find(|k| args.get(*k).is_some_and(|v| !v.is_null())) {
            return Err(format!("With `again` leave out `{other}`: the agent keeps its model, its folder and whether it may write."));
        }
        let (session, _) = receiver(&known, who, Utc::now())?;
        let h = HandOver::again(paths, &asker, &session, task, unasked)?;
        h.check(&config.machine.projects)?;
        return Ok((h, format!("{who} goes on and")));
    }
    let own = me.as_ref().and_then(|s| s.cwd.clone());
    let folder = match opt_str(args, "folder")?.map(PathBuf::from).or(own) {
        Some(folder) => folder,
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    // A worktree counts as its project.
    let main = hearth_core::repo::main_folder(&folder).unwrap_or_else(|| folder.clone());
    let (provider, model, effort) = match (opt_provider(args, "provider")?, opt_str(args, "for")?) {
        (Some(_), Some(_)) => return Err("Give `for` or `provider`, not both.".into()),
        (Some(provider), None) => (provider, opt_str(args, "model")?.map(str::to_string), None),
        (None, kind) => {
            // On a project of the list its own choices and its privacy count.
            let project = config.machine.projects.iter().find(|p| main.starts_with(&p.path)).map(|p| p.display_name());
            let found = pick_live(paths, kind.unwrap_or("deep"), project.as_deref())?;
            let Some(pick) = &found.pick else { return Err(found.format_text()) };
            let provider = Route::parse(&pick.route).and_then(Route::provider);
            let provider = provider.ok_or_else(|| format!("Hearth cannot start a model on {} yet.", pick.route))?;
            (provider, Some(pick.model.clone()), pick.effort.clone())
        }
    };
    let repo = me.as_ref().map(|s| s.repo.clone()).or_else(|| Some(main.file_name()?.to_string_lossy().into_owned()));
    let who = format!("{}{}", provider.label(), model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default());
    let write = opt_bool(args, "write")?;
    let h = HandOver { provider, model, effort, task, write, folder, repo: repo.unwrap_or_default(), asker, unasked, earlier: None };
    h.check(&config.machine.projects)?;
    Ok((h, who))
}
