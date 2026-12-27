# The phone app: map

Android app in Rust, drawn by Hyperpane, with a small Java layer. A workspace of its own: the PC's programs never build it,
so `cargo test --workspace` at the root does not test it. Cargo fetches Hyperpane, at the same commit as for the PC
([how to change it](../AGENTS.md#hyperpane-pinned)). To use your own copy: `.cargo/hyperpane-local.toml.example`.

| To change | Start at |
|---|---|
| A screen | `src/app.rs` (`App`); its building blocks and how they are drawn: `src/parts.rs` |
| What the PC said | `src/data.rs`; the PC's side: `crates/hearth-core/src/gateway/` ([map](../crates/hearth-core/src/gateway/AGENTS.md)) |
| Asking, waiting, reconnecting, finding a PC that moved | `src/link.rs` (threads; `Said` tells the screens) |
| Notifications while the app is off the screen | `src/watch.rs` (what changed, and who is asked); `src/java.rs` and `Watch.java` join it to `WatchService.java` |
| Opening what a notification was tapped for | `App::open`; `open.txt`, written by `MainActivity` and read by `src/window.rs` |
| The code of a PC | `src/offer.rs` |
| Agents' Markdown | `src/prose.rs` |
| Starting the app, a code shared to it | `android/java/dev/hearth/phone/` |

`app.rs` knows nothing of the system: the tests press and draw it as it is.

## Must never break

- It talks to no PC whose certificate is not the one in the code. It looks for a PC that moved only on that PC's home
  network, never on mobile data.
- A request to an agent can be answered only when it is shown whole, has been on the screen for a moment (`UNREAD`), and the
  tap began on that button. Text that hides something is not text the person has read.
- Only what differs is touched when news comes (`Pages::show`): a finger on a row and the scroll position stay.
- Off the screen it draws nothing, and asks a PC only through the watcher: one that is opt-in, for as long as
  notifications are allowed and until the person pauses it. On the screen the watcher asks nothing. It draws only when
  something changed.
- The watcher writes and removes no pairing. A locked screen shows no session's title.
- What is missing or odd in an answer is left out. It never makes the app fail, however large the answer.

## Build and test

From `phone/`:

- `hearth run -k test --name "Tests for the phone app" --max-minutes 20 -- cargo test`. `HEARTH_PHONE_PICTURES=<folder>` also
  draws each screen: look at them after a change to one.
- In a window on the PC: `hearth run -k build -- cargo build --bin phone-window`, then start it from `target/debug`, with `HEARTH_PHONE_DIR` set to a folder of its own.
- For a phone: `android/build.sh aarch64`; for the emulator: `x86_64`. It needs `ANDROID_HOME` and `JAVA_HOME`, no Gradle.
  Never give away a file built with `debug`: a computer on the cable can read the key to the PC in it.
- For people: `android/build.sh aarch64 release`, or `unsigned` and then `android/sign.sh <in.apk> <out.apk>`. `sign.sh` names the
  variables it needs, and refuses a debug key and a debuggable app. Never put a password in an argument or a file here.
- Android puts an update over the app only if the same key signed it. A new version raises `versionCode` and `versionName` in
  `android/AndroidManifest.xml`.
- The two scripts keep LF line endings: Linux and CI run them too.
- By cable or in the emulator, PC and phone meet at `adb reverse tcp:7480 tcp:7480`.
