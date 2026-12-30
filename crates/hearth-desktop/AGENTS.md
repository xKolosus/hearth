# hearth-desktop: map

The window. `src/main.rs` (`HearthApp`) gets events and timers, `controller/` acts on them, `ui/` builds and refreshes what
is seen. Hyperpane draws. Look and sizes: `docs/design-system.md`; tokens in `theme.rs`.

| To change | Start at |
|---|---|
| Send, stop, queue, answer a question | `controller/actions.rs` (`handle_send_selected`, `start_background_run`, `on_run_ended`), `runs.rs` |
| A key or a palette command | `hearth-core/src/keymap.rs`, then `controller/mod.rs` (`run_command`); view keys in `ui/build_lightbox.rs` |
| The conversation | `ui/history.rs`, `ui/message_render.rs`, `ui/live_answer.rs`; Markdown in `markdown.rs` and `ui/rich_text.rs` |
| The list of sessions | `ui/sidebar.rs`; its parts `ui/sections.rs`; the mark of a line `ui/row_state.rs`; `ui/filters.rs` |
| A setting | a `Key` in `ui/settings_table.rs` (read, write, `checked`), a line `b.opt(…)` in `ui/build_settings.rs`, a field in `HearthConfig` |
| Who Does What | `ui/roles.rs` |
| Phones, other PCs | `controller/phone.rs`, `controller/other_pcs.rs`; `ui/phone_card.rs`, `ui/other_pc_card.rs`, `ui/other_pcs.rs` |
| The Phone tab | `ui/phone_tab.rs`, `phone_view.rs`, `phone_screen.rs` (shared link/adb in `hearth-core/src/phone_dev/`) |
| Agents' pages, local dev pages and websites | `web_preview.rs` (no network), `dev_pages/` & `ui/dev_pages.rs` (loopback only), `site_view.rs` (internet, human-only) |
| Builds, agent chat, changed files, project files | `ui/builds.rs`, `ui/anvil_page.rs` and `ui/anvil_timeline.rs`; `ui/chat.rs`; `ui/turn_card.rs`, `diff_panel.rs`, `files_tab.rs`, `worktrees_panel.rs` |
| Closing with an answer running | `close_guard.rs` |

## Must never break

- Nothing slow on the window's thread: files, git, the network, keys and programs go to a thread, and a timer takes the answer
  in. `Vault::has` is quick, reading a key is not.
- Update in place. Rebuilding a list loses the scroll position, the focus and the selected text. Each item of the conversation
  is exactly one child of `insp_messages_list`.
- Everything fits at 1020×640 (`theme::LAYOUT_MIN`), at 80 to 150% zoom, with long names.
- Every control works by keyboard and has a name (`ui.set_name`) for a screen reader.
- What "Allow" allows is shown whole before it can be pressed.

## Test

`hearth run -k test --name "…" --max-minutes 25 -- cargo test -p hearth-desktop <module>::`

- A test must not reach `start_background_run`, nor `on_run_ended` with a message waiting: both start a real assistant.
- Ready-made data: `ui/tests_fixtures.rs`. Text sizes in every view: `ui/tests_type_scale.rs`.
- This package has neither `tempfile` nor `serde`: use `std::env::temp_dir()` and `serde_json::Value`.

## Traps

- A Hyperpane label does not wrap: use a paragraph. There is no event for a field that loses the focus, and no hover text.
- Sizes are written for 100%. A measured width is in screen pixels: `theme::unzoom` before it becomes a size.
- Native views have timers of their own (140 pages, 141 websites, 142 phone); a new one takes the next number.
- `cargo test` builds no finished window. After a change behind `cfg`, run `cargo build -p hearth-desktop` too.
