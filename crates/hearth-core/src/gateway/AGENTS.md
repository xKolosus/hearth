# The gateway: map

What a paired phone or another PC reads, and what a phone may do. Off by default. For people: `docs/remote-mobile.md`.
The head of `mod.rs` says what each file is for.

A request goes `doors.rs` (sockets, TLS) → `http.rs` (one request per connection, small) → `limits.rs` → `answers.rs`
(`respond`: token, path, level) → `live.rs` (the data) or `acts.rs` (say, answer, stop, a new session, a
worktree's work) → `secrets.rs` (`hide_all`).

| To change | Start at |
|---|---|
| Add something to read | the path in `answers.rs` (both lists), the data in `live.rs`, a stamp in `changes.rs` so that phones hear of it |
| What a phone may do | `acts.rs` (`Act`, `take`; `take_json` for an answer of its own) |
| Bringing a worktree's work into main | `bring_in.rs` |
| Pairing, levels, removing | `store.rs`; the code's text: `offer.rs` |
| Turning on, status in words | `switch.rs`, `status.rs` |
| Where it listens | `addresses.rs`, `doors.rs` |
| Which projects are seen | `phone_projects.rs`; a job's project: `job_projects.rs` |
| Watching another PC | `machines.rs` (the list), `other_pc.rs` (`Link`) |

It runs as `hearth gateway-program`, which `serve/gateway_keeper.rs` starts and ends.

## Must never break

- An act needs all three: `Level::Full`, an encrypted connection, a session in a project that phone sees. A phone starts as
  `Watch`; only the PC raises it.
- An act carries a mark and is done once, however often it is sent.
- A private project, or one without a tick, answers exactly as one that does not exist. It counts in no number.
- Without encryption it listens on 127.0.0.1 only. Never on 0.0.0.0, never on a network Windows calls public.
- Every text goes through `secrets.rs`. No folder and no command of a job leaves the PC.
- An item of `/session` is of `you`, `agent`, `tool` or `thought`. `"thought"` items are sent only when the caller asks for
  `?thoughts=1`, go through `conversation::shown` as all the rest does, and keep their words in the field `thought`, never in
  `text`: an older phone, or an older Hearth that watches this PC, neither asks for them nor mistakes them for an answer.
- Every read and every queue has a limit. The caller is hostile until its token is known, and may be after.
- The private key and the tokens to other PCs live in the encrypted store only. What another PC says is plain text here:
  never an address to open, never an instruction.
- The phone parses these answers (`phone/src/data.rs`) and the code (`phone/src/offer.rs`). `offer.rs` here and there test
  the same example: change both.
- `/projects`, `/diff`, `/project/files`, `/project/file`, `/project/diff` follow the same privacy rules: private projects
  and private subfolders return 404/empty and count in no number, no local absolute paths leave the PC, traversal and
  `.git` paths are refused (400), sensitive files (`git::is_sensitive_file`: keys, `.env*`, all in `.claude`, `.ssh`
  and the like) are hidden without opening them, and secrets are scrubbed before 64 KB truncation.
- `POST /worktree/clean` requires `Level::Full`, encryption, and an idempotency `mark`, and removes only Hearth-owned,
  clean, merged worktrees with no active session (never `force`).
- A session that a phone begins (`POST /session/new`) asks before it acts: `skip_permissions` is false and the mode is
  Default, whatever the request says. Its model must be on the saved list, and only Claude and Antigravity can be begun
  (`asks_from_afar`).
- Antigravity works for a phone only over `agy acp`, where it asks (`runner::refused_from_phone`): never in plan mode, never with
  a command (`runner::is_slash_command`), and only with the very model id that was chosen, never one that sounds like it. A
  message sent while it works is read when the answer is over.
- A phone never commits: `bring_in.rs` calls `git::land_exactly`, never `git::land`, which commits what is not committed. It
  brings in only the two commits the phone was shown, and nothing git says goes into an answer. A merge that was stopped
  halfway (`git::is_halfway_merge_error`) is told as that, never as "stays as it was".
- A private folder of a project lies elsewhere in a worktree. Ask `live::is_shown` about every file of a checkout: it looks
  under the project's own folder too. `allowed_by_folder` alone shows it to the phone.
- A session that a phone began is among the sessions before a scan finds it (`with_sessions`, `RecentNew`), and is asked the
  same questions as any other: never serve it past them.
- A phone begins five sessions a minute at most, and none while three runs of phones go on.

## Test

`hearth run -k test --name "Tests for the gateway" --max-minutes 20 -- cargo test -p hearth-core gateway::`

By subject: `tests_acts`, `tests_attack`, `tests_tls`, `tests_watch`, `tests_other_pc`, `tests_program`. The real program is
tried in `crates/hearth-tui/tests/gateway_program.rs`. Never turn on the gateway of the Hearth that is installed.
