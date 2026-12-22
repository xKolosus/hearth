use serde_json::{json, Value};

pub(super) fn tool_definitions() -> Value {
    let mut list = json!({
        "tools": [
            {
                "name": "hearth_status",
                "description": "Live summary of Google (agy), Anthropic (claude), OpenCode, and API provider sessions, timings, quota, claims/overlaps, and build lock.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." }
                    }
                }
            },
            {
                "name": "hearth_claim",
                "description": "Claim an area in a repo to coordinate edits across providers; returns overlap warnings.",
                "inputSchema": {
                    "type": "object",
                    "required": ["repo", "area", "provider", "purpose"],
                    "properties": {
                        "repo": { "type": "string" },
                        "area": { "type": "string", "description": "Path prefix or '*'." },
                        "provider": { "type": "string", "enum": ["google", "anthropic", "opencode", "openrouter", "mistral", "groq", "google-api", "vercel"], "description": "Provider slug (also accepts aliases: agy, claude, oc, or, google_api, gemini-api, aistudio)." },
                        "purpose": { "type": "string" },
                        "session_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "hearth_unclaim",
                "description": "Release an active area claim by its exact ID (a prefix matches nothing).",
                "inputSchema": {
                    "type": "object",
                    "required": ["claim_id"],
                    "properties": {
                        "claim_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "hearth_claims",
                "description": "List active area claims and any overlapping claim warnings.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." }
                    }
                }
            },
            {
                "name": "hearth_lock_status",
                "description": "Check if the global build lock is free or currently held.",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            },
            {
                "name": "hearth_lock_acquire",
                "description": "Acquire the global build lock before running heavy builds or tests.",
                "inputSchema": {
                    "type": "object",
                    "required": ["repo", "command"],
                    "properties": {
                        "repo": { "type": "string" },
                        "command": { "type": "string" },
                        "holder": { "type": "string" },
                        "provider": { "type": "string", "enum": ["google", "anthropic", "opencode", "openrouter", "mistral", "groq", "google-api", "vercel"], "description": "Provider slug (also accepts aliases: agy, claude, oc, or, google_api, gemini-api, aistudio)." },
                        "pid": { "type": "integer", "description": "Caller PID, or 0 for advisory lock (default 0)." }
                    }
                }
            },
            {
                "name": "hearth_lock_release",
                "description": "Release the global build lock this session acquired with hearth_lock_acquire. Someone else's lock is left alone.",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            },
            {
                "name": "hearth_handoff_context",
                "description": "Build a structured handoff prompt from a session (any provider) including last output and PNG paths.",
                "inputSchema": {
                    "type": "object",
                    "required": ["session_id", "instruction"],
                    "properties": {
                        "session_id": { "type": "string", "description": "Full ID or prefix." },
                        "instruction": { "type": "string", "description": "Task for the receiving provider." }
                    }
                }
            },
            {
                "name": "hearth_gallery",
                "description": "List recently generated or referenced PNG images across sessions.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "repo": { "type": "string", "description": "Filter by repo name." },
                        "limit": { "type": "integer", "description": "Max images to return (default 20)." }
                    }
                }
            },
            {
                "name": "hearth_artifacts",
                "description": "Read-only list of the local artifacts index: plans, docs, HTML previews, data files, images and diagrams any agent session produced, across providers (files stay local; nothing is uploaded). Returns compact JSON in the shape of `hearth artifacts --json`: {count, last_pass, artifacts: [{path, kind, title, provider, session_id, project, private, size, mtime, first_seen, last_seen, sha256, missing}]}, newest file first. Filters combine. Rows of private projects are never returned here. Never runs an index pass (serve does, every few minutes; or `hearth artifacts reindex`).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "session": { "type": "string", "description": "Only this session's artifacts (full id)." },
                        "project": { "type": "string", "description": "Only this project's (a name from hearth env)." },
                        "search": { "type": "string", "description": "Text searched in titles and paths." },
                        "limit": { "type": "integer", "description": "Max rows (default 100, at most 500)." }
                    }
                }
            },
            {
                "name": "hearth_route_pick",
                "description": "Ask Hearth which model on which route (account) should do a role's work right now, instead of guessing. Returns {role, pick: {model, route, effort, unverified} | null, skipped: [{model, route, reason}], notes, claude_plan_reading: text | null}. Picks the first entry of the role's configured list whose route is installed, logged in, above its quota floor and allowed for the project. A claude-plan entry whose reading is uncertain (older than the configured age, or the 5-hour window used above the configured threshold; defaults 120 min and 80%) gives way to a later entry whose quota was read and is above its floor (agy), and is otherwise picked with a note. Without a project, or on a private one, the third-party routes (openrouter, groq, mistral, opencode, google-api) are refused. pick is null when nothing qualifies: skipped then holds every reason and the result has isError true.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "role": { "type": "string", "description": "A role in Hearth's config: lead, deep, implementer-hard, implementer-easy, docs, chores (or one the user added)." },
                        "project": { "type": "string", "description": "A project on this machine's list (hearth env). Applies its privacy rule and its role overrides." }
                    },
                    "required": ["role"]
                }
            }
        ]
    });
    if let Some(tools) = list["tools"].as_array_mut() {
        tools.extend(crate::anvil_tools::tool_defs());
        tools.extend(crate::read_tools::tool_defs());
        tools.push(crate::quota_report::tool_def());
        tools.push(crate::plan_tool::tool_def());
    }
    list
}
