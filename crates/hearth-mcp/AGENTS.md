# hearth-mcp: map

Hearth's tools for agents, over MCP on stdin and stdout. One process per agent session.

| To change | Start at |
|---|---|
| Status, claims, lock, hand-over, route pick, artifacts | the schema in `src/server/schema.rs`, the work in `src/server/tools.rs` |
| Slots, sending and reading mail | `src/anvil_tools.rs` |
| Read-only views (queue, quota, routes, triage, agents, mail) | `src/read_tools.rs` |
| Waiting | `src/wait_tool.rs`, the same loop as `hearth wait` (`hearth-core/src/serve/wait.rs`) |
| The person's view of the steps | `src/plan_tool.rs` |
| Which session is calling | `src/identity.rs` |
| The protocol, calls side by side, a call called off | `src/server/mod.rs` (`process_stream`) |

## Must never break

- **Every word of a schema is paid for by every session**, used or not. Say when to use the tool and what is not obvious;
  leave out what the arguments say already. A new tool must do what no existing one can.
- A session acts only as itself (`identity::bind`). It reads no other session's mail as its own and sends under no other name.
- An argument that names the session is `session_id` in every tool, with the text `identity::SESSION_ID`.
- A badly typed argument is an error with words, never a silent default.
- Answers are short. Bodies written by agents come framed as information.
- Only protocol messages go to stdout.
- A private project's artifacts are never returned.

## Test

`hearth run -k test --name "…" --max-minutes 15 -- cargo test -p hearth-mcp`

An open session keeps the `hearth-mcp` it started with. Start a new session to see a change.
