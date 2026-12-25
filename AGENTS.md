# Hearth: map for agents

Hearth shows and drives coding-agent sessions (Claude Code, Antigravity, OpenCode, API providers) on one PC, runs a
machine-wide build queue (Anvil) and carries mail between agents. Rust, Windows first.

**Before you work in a part, read its map.** Some assistants do not load the maps of subfolders by themselves.

| Part | What it is | Map |
|---|---|---|
| `crates/hearth-core` | All logic: sessions, runs, queue, mail, database, routes | [map](crates/hearth-core/AGENTS.md) |
| `crates/hearth-core/src/gateway` | What phones and other PCs may read and do | [map](crates/hearth-core/src/gateway/AGENTS.md) |
| `crates/hearth-desktop` | The window | [map](crates/hearth-desktop/AGENTS.md) |
| `crates/hearth-tui` | The `hearth` program: commands, terminal UI, `serve`, hooks | [map](crates/hearth-tui/AGENTS.md) |
| `crates/hearth-mcp` | The tools agents call | [map](crates/hearth-mcp/AGENTS.md) |
| `crates/hearth-setup`, `hearth-tray`, `hearth-icon` | Installer, tray icon, artwork | [map](crates/hearth-setup/AGENTS.md) |
| `phone` | The Android app, a workspace of its own | [map](phone/AGENTS.md) |
| `skills` | Skills for agents that use Hearth | [list](skills/README.md) |
| `docs` | For people. Pictures: `docs/images/make` | |

## Hyperpane beside it

The desktop app, the installer and the phone app draw with Hyperpane, by path: `../hyperpane` next to this checkout. A
worktree must sit where that path still resolves, or cargo stops before it compiles anything.
`hyperpane.rev` holds the commit Hearth was tested with. Need a newer one? Change that line in the same commit as the code
that needs it. The phone app still needs Hyperpane's branch `claude/phone`.

## Build and test

Never run `cargo` by itself: other agents build on this PC too. Put it in the queue, in the background when it is long:

```
hearth run -k test --name "Tests for the gateway" --max-minutes 20 -- cargo test -p hearth-core gateway::
```

- While you work, test only what you changed: a package and a module path. The whole set once, before it is merged.
- The package of the `hearth` program is `hearth-tui`; there is no package `hearth`.
- A job that passes `--max-minutes` is ended with everything it started, exits 124 and prints no result of its own.
- `hearth run` sets `CARGO_BUILD_JOBS` to the cores of its slot, unless it is set already.
- `#[ignore]` tests start real assistants, need an emulator or measure this PC. Run one only when that is the task.

## What must never break

- **Agents' own files are read, never written:** `~/.claude`, `~/.gemini`, OpenCode's store. Their sign-in tokens are not
  even read.
- **One process per session.** Every resume goes through `session_guard`. A second copy writes over the first.
- **One writer.** Slots and mail change only through `hearth serve`.
- **No secret in a file, a log, an error or a test.** Keys go through `key_store` and `key_vault`. `~/.hearth/serve.json`
  holds a token: do not print it.
- **No model version typed in code.** Lists come from the providers (`model_lists.rs`), choices from the settings. Only the
  first lists of `route/config.rs` name families.
- **No console window.** Children start hidden (`hide_console_window`), and progress shows in Hearth.
- **The database only grows** (`db/mod.rs`, `SCHEMA_VERSION`): an older Hearth may still have the file open.
- **Tests never touch the real Hearth.** Build a `HearthPaths` in a temp folder; never `HearthPaths::discover()`.

## Traps

- Files are CRLF on disk and LF in git. A script that looks for `\n` finds nothing: open in text mode, keep the ending.
- Release builds have `panic = "abort"`: `catch_unwind` protects nothing there, though the tests pass.
- Windows refuses a line break in an argument to a `.cmd` file. Send long or multi-line text through stdin.
- Installed programs can be older than the branch. `hearth <command> --help` describes the installed one.

Words for people are plain and short: say what happens, not how. A bug fix comes with a test that failed before it.
