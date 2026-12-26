# hearth-mcp: map

Hearth's tools for agents, over MCP on stdin and stdout. One process per agent session.

| To change | Start at |
|---|---|
| Status and claims | the schema in `src/server/schema.rs`, the work in `src/server/tools.rs` |
| Giving a task to a new agent, or one more to the same (`again`) | `src/hand_over.rs`; the run itself is `hearth-core/src/hand_over.rs` |
| Slots, sending and reading mail | `src/anvil_tools.rs` |
| Read-only views (queue, quota, agents) | `src/read_tools.rs` |
| Waiting | `src/wait_tool.rs`, the same loop as `hearth wait` (`hearth-core/src/serve/wait.rs`) |
| The person's view of the steps | `src/plan_tool.rs` |
| Which session is calling | `src/identity.rs` |
| The protocol, calls side by side, a call called off | `src/server/mod.rs` (`process_stream`) |

## Must never break

- **Every word of a schema is paid for by every session**, used or not. Say when to use the tool and what is not obvious;
  leave out what the arguments say already. A new tool must do what no existing one can, and one that agents
  never call goes: what a person asks for has a `hearth` command.
- A session acts only as itself (`identity::bind`). It reads no other session's mail as its own and sends under no other name.
- An argument that names the session is `session_id` in every tool, with the text `identity::SESSION_ID`.
- A badly typed argument is an error with words, never a silent default.
- Answers are short. Bodies written by agents come framed as information.
- Only protocol messages go to stdout.
- A handed-over task never gets more freedom than the session that gave it, and private code goes to no third provider.

## Test

`hearth run -k test --name "…" --max-minutes 15 -- cargo test -p hearth-mcp`

An open session keeps the `hearth-mcp` it started with. Start a new session to see a change.
