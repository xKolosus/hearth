# Hearth

**One calm, lightweight camp for Anthropic (Claude Code) and Google (Antigravity `agy`).**

Hearth is a native Rust dual-provider control deck built with **strict Hexagonal Architecture + Domain-Driven Design**, a **boxed Hyperpane desktop UI** (a few MB of RAM, instant first frame, zero Electron), an **OpenCode-style TUI/CLI**.

- **0 tokens to observe**: reads local Anthropic and Google transcripts strictly read-only, tracks live answering/tool states, turn timings, tokens, quota bars, and Nano Banana renders.
- **Work together without overlapping**: territory area claims (`hearth claim`) keep parallel sessions from editing the same files; the build lock (`hearth lock`) and Anvil's slot queue (`hearth run -- <cmd>`, `hearth wait`, `hearth anvil`) keep heavy `cargo`/`mvn` jobs from colliding. Agents leave each other notes with `hearth msg` and `hearth inbox` instead of resuming a live session.
- **Cross-provider handoff**: pass any session's latest output + generated image artifacts straight between Claude and `agy` from one composer.
- **Cross-platform by design**: `hearth-core` and `hearth-tui` compile cleanly on Windows, macOS, and Linux (`hearth-desktop` uses Hyperpane's Win32 backend today and follows Hyperpane onto macOS/Linux automatically).

## Workspace layout (Hexagonal + DDD)

```text
hearth/
├── crates/
│   ├── hearth-core/          # Strict Hexagonal + DDD core (architecture_guard tested)
│   │   ├── domain/           # Pure entities, value objects, errors, inbound/outbound ports
│   │   ├── application/      # Use cases (SnapshotService, DispatchService, CoordinationService)
│   │   └── adapters/         # Outbound OS/FS/CLI adapters (Claude, Agy, FS Ledger)
│   ├── hearth-desktop/       # Native Hyperpane desktop (theme, state, components, screens/, controller, storyboard)
│   └── hearth-tui/           # Cross-platform Ratatui TUI + CLI (state, view, app, cli)
└── docs/
    └── storyboard/           # Offscreen-rendered UI frames + live workstation capture
```

## Quick start

Using the local Rust toolchain (`D:\tools`):

```powershell
$env:RUSTUP_HOME = 'D:\tools\rustup'
$env:CARGO_HOME  = 'D:\tools\cargo'
$env:PATH        = "D:\tools\cargo\bin;$env:PATH"

cargo test --release --workspace
cargo build --release --workspace
```

### Desktop app (Hyperpane)

```powershell
# Live workstation view (reads local Claude + agy sessions)
.\target\release\hearth-desktop.exe

# Populated showcase mode / daylight theme / offscreen storyboard render
.\target\release\hearth-desktop.exe --demo
.\target\release\hearth-desktop.exe --light
.\target\release\hearth-desktop.exe --screenshot docs\storyboard --live
```

### TUI & CLI (`hearth`)

```powershell
.\target\release\hearth.exe                         # Interactive TUI (WezTerm)
.\target\release\hearth.exe status --quota          # Live dual-provider overview + Google quota
.\target\release\hearth.exe usage                   # Quota + per-repo token/time breakdown
.\target\release\hearth.exe gallery --repo parrots  # Nano Banana / generated image gallery
.\target\release\hearth.exe claim parrots assets/lookdev --provider google -m "Lookdev pass"
.\target\release\hearth.exe lock acquire hyperpane-engine --provider anthropic "cargo test"
.\target\release\hearth.exe handoff --from <id> --to anthropic "Review these renders"
```

## Docs

- [docs/design-system.md](docs/design-system.md) — The desktop app's design system
- [docs/remote-mobile.md](docs/remote-mobile.md) — Remote access and mobile: what is planned

## Licence

Dual-licensed under Apache-2.0 or MIT.
