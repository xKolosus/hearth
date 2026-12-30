# hearth-core: map

All logic. The programs are thin: when two of them need a thing, it goes here. `src/lib.rs` lists the modules.

| To change | Start at |
|---|---|
| How a provider's sessions are found and read | `providers/mod.rs` (`ProviderAdapter`), then `claude/parser.rs`, `agy/parser.rs`, `opencode_store.rs`, `openai_compat.rs` |
| What the lists show | `snapshot.rs` (`build_snapshot`: everything), `refresh.rs` (only the files that changed), `serve/scan/` (one scan for all) |
| How a turn starts, asks and streams | `runner/mod.rs` (`execute_run_with_control`), `runner/ask.rs`, `runner/stream.rs`, `run_control.rs` |
| A turn that outlives the window | `holder/mod.rs` (`hold`), `launch.rs` (`start_held`), `follow.rs` (`HeldRun::take_up`) |
| A program (Claude Code or Antigravity) that stays for the next message | `holder/warm.rs` (`hold`, `hand_to`; the PC's side), `runner/live_cli.rs` (`suits`, `Watch`, `LiveProcess`; which turn, which program), `acp/live.rs` (Antigravity's) |
| Antigravity at work over `agy acp`: an ordinary turn that somebody can answer, or a task handed over | `runner/mod.rs` (`speaks_acp`: which turns), `acp/mod.rs` (`turn`), `acp/ask_first.rs` (`AskFirst`: what makes it ask; `reads_inside`: what it reads unasked), `hand_over.rs` |
| Boxed Antigravity runs | `agy_box/mod.rs`, `runner/boxed.rs`, and `docs/agy-boxed-runs.md` |
| Which model for which work | `route/mod.rs` (`pick`), `route/config.rs` |
| The queue's rules | `anvil/scheduler.rs` (`tick`); one file each for `backfill`, `focus_turns`, `night`, `learned`, `forecast` |
| What serve answers | `serve/protocol.rs` (`Request`), `serve/service.rs` (`handle`, `tick`), `serve/mail_desk.rs` |
| Mail and agent chat | `mailbox/mod.rs` lists its files; `delivery_policy.rs` decides when mail may wake a session |
| Settings | `config.rs` (`HearthConfig`); Anvil's own: `serve/settings.rs`, read again by `serve/rules.rs` |
| Phones and other PCs | `gateway/`: [its own map](src/gateway/AGENTS.md) |
| Local dev-server browser for agents (`hearth page`) | `dev_pages/`: `address.rs`, `registry.rs`, `drive.rs`, `snap.rs`, `door.rs`, `client.rs` |
| Shared Android emulator & USB phone control (`hearth phone`) | `phone_dev/` (`link.rs`, `running.rs`, `adb.rs`, `tree.rs`, `refs.rs`), leases in `serve/phone_lease.rs` |

## Must never break

- `anvil/` is pure: no clock, no system calls. The time comes in as an argument; `serve` brings the rest.
- `serve/service.rs` has no sockets and no clock either, and ends no process under its lock: `tree_ender.rs` does.
- A held run's orders (stop, answer, message) go over its door with a secret, never through a file. An agent that can write
  files must not be able to allow itself something.
- A program that waits (`~/.hearth/warm`) keeps the conversation's lock and gives it up to whoever claims it:
  `session_guard::claim` calls `holder::leave_session`. A mere look (`open_state`) sends nobody away. Before you
  remove a folder, call `holder::leave_under`. What it runs next comes with the order over its door, never from `task.json`;
  `seat.json` is a hint and proves nothing.
- A program may wait only when nothing of its turn goes on into the next (leave given for one turn, plan mode, timers, work in
  the background). A new tool of Claude's that lasts longer than a turn goes into `LASTING_TOOLS`. Antigravity's list is the
  other way round: only after the tools in `PASSING_TOOLS` may it stay.
- Claude Code and Antigravity share the places to wait in (`warm_sessions`). An Antigravity waits only when no other process
  holds its conversation's presence lock, and its `seat.json` names its own process only. The mail check passes over a process
  that a seat names only when its command line says `agy acp`.
- agy lets a call through when its hook fails: `acp` puts the hook back before each turn, and a call that never asked ends
  the run. The hook stays in Hearth's own folder, never in the project.
- In an ordinary turn Antigravity reads a file of the project without asking. Not one that may hold a secret
  (`git::is_sensitive_file`), nor anything in `.git`, in Hearth's own folder or in `.claude`, `.gemini` and `.t3`. A worktree kept
  in one of those is a project like any other. A task handed over asks before each read.
- Whether a message is a command is asked of `runner::is_slash_command` and nothing else: it also sees a `/` behind characters
  that nobody can see. From a phone Antigravity gets no command, and none waits for the end of its answer.
- `offered.json` becomes `task.json` by a rename: that decides who runs the turn, so it runs once.
- What cannot be checked in `session_guard.rs` counts as open. Never turn an unknown into "free".
- A new setting has a default (`#[serde(default)]`), and an older config must still load. Read it
  with `load_strict` before you save: a broken file is never written over.
- Text from an agent is data: `mailbox/frame.rs` marks it as information, not instruction.

## Test

`hearth run -k test --name "…" --max-minutes 20 -- cargo test -p hearth-core <module>::`

- `config::assistant_binary` reads the **real** settings. A test that starts a run must name a stand-in program.
- In the scheduler's and serve's tests time moves only when you say so (`at(secs)`, `t(secs)`). Step it in seconds: one big
  jump passes the lease, and the slot is reaped.
- The vault is off until a program calls `key_vault::open` in its `main`. Tests never do.
- Repository root: `git::top_of`. Do not compare folder names by hand; use `path_key.rs`.
