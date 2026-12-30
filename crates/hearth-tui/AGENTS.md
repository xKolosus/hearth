# hearth-tui: map

The program `hearth`: every command, the terminal UI, the hooks that hand agents their mail, and the hidden programs
(`serve`, `hold`, `gateway-program`). It holds words and arguments; the logic is in `hearth-core`.

| To change | Start at |
|---|---|
| A command, its options, its help | `src/cli/mod.rs` (`Cmd`), then the file of its name in `src/cli/` |
| `run`, `wait`, `anvil`, `msg`, `inbox` | `src/anvil_cmd/mod.rs` (`cmd_run`), `wait.rs`, `focus.rs`, `mailbox.rs` |
| Mail inside a turn | `src/inbox_hook.rs` (`cmd_inbox_hook`); OpenCode: `integrations/opencode/hearth-inbox.js` |
| `gateway`, `pair`, `machines` | `src/cli/gateway.rs` |
| `mail`, `agents` | `src/mail_cmd.rs` |
| `page`, `phone` | `src/cli/page.rs`, `src/cli/phone.rs` |
| The terminal UI | `src/app/` (`run_tui`, `keys.rs`), `src/view/` (`draw`), `src/state.rs`; keys from core's `keymap.rs` |

## Must never break

- `hearth run` exits with the command's own code; 124 is its time limit, 75 is "no turn" (`--no-wait`, `--wait-minutes`).
  `hearth wait <slot>` exits 75 when a message came first. Scripts depend on these.
- A hook prints nothing when there is no mail, and is quick: it runs at every tool call of every session. It never fails the turn.
- Results go to stdout. An agent pays for each line: short, without decoration, and `--json` where a program reads it.
- The help text is what agents learn a command from. Change it together with the command, and the skills in `skills/` too.
- No command turns on the gateway or automatic mail as a side effect.

## Test

`hearth run -k test --name "…" --max-minutes 20 -- cargo test -p hearth-tui <module>::`

`tests/gateway_program.rs` starts the real program with folders of its own (`HEARTH_STATE_DIR`, `HEARTH_AGY_BRAIN`,
`HEARTH_CLAUDE_PROJECTS`). Do the same to try a command by hand: without them it works on the person's own Hearth.
