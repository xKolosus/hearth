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
                        "provider": { "type": "string", "enum": super::provider_slugs() },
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
            }
        ]
    });
    if let Some(tools) = list["tools"].as_array_mut() {
        tools.push(crate::hand_over::tool_def());
        tools.extend(crate::anvil_tools::tool_defs());
        tools.push(crate::wait_tool::tool_def());
        tools.extend(crate::read_tools::tool_defs());
        tools.push(crate::plan_tool::tool_def());
    }
    list
}
