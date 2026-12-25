# Installer, tray and icon: map

## hearth-setup, the installer

One program that installs, updates and removes Hearth for one person, without an administrator. It carries the four programs
behind its own bytes (`payload.rs`).

| To change | Start at |
|---|---|
| Words and controls of a screen | `src/page.rs` (data); `src/draw.rs` and `src/look.rs` only draw it |
| What a control does | `src/flow.rs` (`Flow`) |
| What is installed | `src/install.rs`, `src/uninstall.rs`; without a window: `src/silent.rs` |
| Anything it touches on the PC | `src/place.rs` (`Place`), `src/registry.rs`, `src/win.rs` |

- Every change goes through a `Place` and into the journal (`journal.rs`), so a failure or a cancel undoes it. Never write
  around them.
- `~/.claude` and `~/.gemini` are never edited here: Hearth's tools go in and out through the assistants' own commands.
- PATH is changed as text, one folder, everything else byte for byte (`path_list.rs`).
- Colours and sizes are copied from the desktop's `theme.rs`: change both.
- Tests install into a temp folder with a registry key of their own. Never run the built installer to test it on a PC in use.

## hearth-tray, the icon by the clock (`crates/hearth-tray`)

`follow.rs` listens to serve with one long request, and looks again every 30 s only while serve is down; `view.rs` decides everything that is shown; `win/`
only applies it. What deserves a notice: `notices.rs`. Starting serve when none answers: `supervise.rs`. The popup:
`popup_layout.rs`, then `win/hearth_popup.rs`.

- Decisions stay in the pure modules, where they are tested. `win/` has none.
- It must cost nothing while nothing happens.
- `HEARTH_TRAY_TRACE=1` writes what it does to `~/.hearth/tray.log`.

## hearth-icon, the artwork (`crates/hearth-icon`)

`src/marks.rs` is written by `docs/brand/make.py`; `assets/` by `cargo run -p hearth-icon --example assets`. Edit neither
result by hand.

## Test

`hearth run -k test --name "…" --max-minutes 20 -- cargo test -p hearth-setup` (or `-p hearth-tray`, `-p hearth-icon`)
