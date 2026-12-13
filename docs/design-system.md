# Hearth Design System v1

Shared visual language, tokens, layout grammar, and public-readiness rules across **Hearth Desktop** (native Hyperpane) and **Hearth TUI** (cross-platform Ratatui).

---

## 1. Brand Mark & Philosophy — Forged `H`-Gate & Calm Obsidian Monochrome

Hearth is a dual-provider command deck for **Google Antigravity** and **Anthropic Claude**. Its locked visual identity pairs one unmistakable forged mark with calm, distraction-free monochrome chrome:

- **Locked Brand Mark (Concept A — Forged `H`-Gate)**: a heavy beveled dark-titanium architectural `H` with flared forged serifs, bridged by a glowing molten ember crossbar slit (`#FF7A2F → #FFD08A` with a `#FFE7B8` hot core and `#FF8630` bounce on the inner pillar edges), framed inside a crisp chamfered dark obsidian tile (`#14171E → #0A0C10`) with a brushed titanium-steel bevel rim (`#5B6474 → #262B35`).
- **Locked Chrome (Calm Obsidian Monochrome)**: `#0B0C0F` primary canvas, `#0E1015` rails and merged header bar, `#1F2532` `1px` structural hairlines, and **zero nested boxes**. Warm ember `#E87A30` is reserved strictly for active focus cues and Hearth's `H`-Gate crossbar; providers are always signaled by their official **Google Antigravity ascending arch** and **Anthropic Claude starburst**.

Never dilute clarity with nested card-in-card boxes, soft glassmorphism, heavy drop shadows, bubbly pill shapes, or decorative gradients inside dense workspace views.

### Iconography & Brand Assets

The canonical Forged `H`-Gate geometry lives in `crates/hearth-icon/src/lib.rs` (4×4 supersampled rasterizer) and is mirrored across all vector and bitmap assets:

| Mark | Source / Asset | Specification |
|---|---|---|
| **Hearth Forged `H`-Gate** | `crates/hearth-icon/src/lib.rs`<br>`docs/brand/hearth-icon.svg` (`512×512`)<br>`assets/hearth-icon.png` (`512×512`)<br>`assets/hearth.ico` (`16, 20, 24, 32, 40, 48, 64, 256`) | Chamfered octagonal dark obsidian tile (`#14171E → #0A0C10`) with brushed titanium-steel rim (`#5B6474 → #262B35`), beveled dark-titanium `H` pillars (`#96A0B2 → #677082` lit facet / `#5A6374 → #363C48` shaded facet), forged crossbar housing, and glowing molten ember crossbar slit (`#FF7A2F → #FFD08A → #FFE7B8`). **Strictly no text inside the icon.** |
| **Hearth Banner** | `docs/brand/hearth-banner.svg` (`1280×320`) | Calm `#090A0D` obsidian backdrop with subtle `32px` `#1F2532` hairline grid, Forged `H`-Gate on the left, crisp geometric `HEARTH` wordmark + subtitle, and zero-box hairline provider strip with official Antigravity arch and Claude starburst. |
| **Google Antigravity** | `antigravity.google/favicon.svg` (`draw_antigravity_logo`) | Exact cubic-bezier ascending arch with authentic 4-color Google spectral sweep (`#00B95C → #FBBC04 → #FC413D → #3186FF → #529BFF`). |
| **Anthropic Claude** | Official `viewBox="0 0 24 24"` starburst (`draw_claude_logo`) | Exact 24×24 vector starburst path filled flat in `#D97757`. |

### Mark Hygiene
- Preserve clear space equal to at least `12.5%` of icon width around standalone Forged `H`-Gate marks.
- Never alter provider aspect ratios, recolor the Claude starburst off `#D97757`, or place text inside the chamfered Hearth tile.
- When generating `.ico` updates, always embed crisp 32-bit RGBA PNG frames at all 8 Windows shell sizes (`16, 20, 24, 32, 40, 48, 64, 256`), matching `hearth_icon::ICON_SIZES`.

---

## 2. Color Tokens — Calm Obsidian Monochrome

All desktop tokens live in `crates/hearth-desktop/src/theme.rs` (`Palette` / `DARK`). TUI surfaces in `crates/hearth-tui/src/view.rs` map directly to the same RGB values on 24-bit terminals.

### Calm Obsidian Monochrome Ramp

| Token | Hex | RGB (TUI) | Role |
|---|---|---|---|
| `banner` / `recessed` | `#090A0D` | `9, 10, 13` | Brand banner backdrop & deep recessed troughs |
| `bg` / `canvas` | `#0B0C0F` | `11, 12, 15` | Primary application canvas, borderless Focus stream, Fleet lanes |
| `rail` / `bar` | `#0E1015` | `14, 16, 21` | Merged 42px top header bar, 264px calm aside rail, hairline right telemetry rail |
| `surface` | `#12151C` | `18, 21, 28` | Flat interactive inputs, composer well, subtle controls (zero nested boxes) |
| `surface_hover` | `#171B24` | `23, 27, 36` | Pointer hover fill on interactive rows & buttons |
| `selection` | `#1A202C` | `26, 32, 44` | Active selected thread / repo row highlight |

### Hairlines & Ink Ramp

| Token | Hex | RGB (TUI) | Role |
|---|---|---|---|
| `line` | `#1F2532` | `31, 37, 50` | `1px` structural hairlines, rail dividers, 50/50 Fleet split seam, chart gridlines |
| `ink` | `#F3F6FC` | `243, 246, 252` | Primary headings, active titles, KPI values |
| `body` | `#CDD5E3` | `205, 213, 227` | Primary readable body copy & conversation prose |
| `muted` | `#848FA6` | `132, 143, 166` | Metadata, timestamps, tracked section labels, idle ink |
| `on_accent` | `#0A0C10` | `10, 12, 16` | High-contrast ink over filled ember action buttons |

### Forged Ember Accent (Active Focus & `H`-Gate Only)

| Token | Hex | RGB (TUI) | Role |
|---|---|---|---|
| `accent` | `#E87A30` | `232, 122, 48` | Strictly active focus indicator, active nav cue, primary CTA, and Hearth brand chrome |
| `accent_hover` | `#F59247` | `245, 146, 71` | Primary button hover state |
| `ember_slit` | `#FF7A2F → #FFD08A` | `255, 122, 47 → 255, 208, 138` | Molten crossbar slit inside the Forged `H`-Gate emblem |
| `ember_soft` | `#281B12` | `40, 27, 18` | Subtle warm tint for waiting-for-input callouts |
| `ember_bright` | `#F6B05B` | `246, 176, 91` | Waiting-for-input badge ink & ember highlights |

### Provider Accents

Providers are always distinguished by both **official mark** and **hue** — never by color alone.

| Provider | Token | Hex | RGB (TUI) | Role |
|---|---|---|---|---|
| **Google Antigravity** | `google` | `#4DA3FF` | `77, 163, 255` | Antigravity telemetry, quota meter, lane accent (paired with official ascending arch) |
| | `google_soft` | `#112036` | `17, 32, 54` | Subtle tinted state surface when selected/active |
| | `google_hover` | `#192E4D` | `25, 46, 77` | Hover fill for Antigravity actions |
| **Anthropic Claude** | `anthropic` | `#D97757` | `217, 119, 87` | Official Claude terracotta mark & telemetry (paired with official starburst) |
| | `anthropic_soft` | `#291B15` | `41, 27, 21` | Subtle tinted state surface when selected/active |
| | `anthropic_hover` | `#3B261E` | `59, 38, 30` | Hover fill for Claude actions |

### Status Tokens

| State | Ink Token | Ink Hex | Ink RGB | Surface Token | Surface Hex | Surface RGB |
|---|---|---|---|---|---|---|
| **Answering / Live** | `green` | `#36D98B` | `54, 217, 139` | `green_bg` | `#0F291E` | `15, 41, 30` |
| **Tool Use / Active Work** | `amber` | `#F0B44C` | `240, 180, 76` | `amber_bg` | `#2B2112` | `43, 33, 18` |
| **Waiting / Needs Input** | `ember_bright` | `#F6B05B` | `246, 176, 91` | `ember_soft` | `#281B12` | `40, 27, 18` |
| **Idle** | `muted` | `#848FA6` | `132, 143, 166` | `idle_bg` | `#1A1F2B` | `26, 31, 43` |
| **Error** | `red` | `#F26868` | `242, 104, 104` | `red_bg` | `#301619` | `48, 22, 25` |
| **Destructive Action** | `danger` / `danger_hover` | `#C42B1C` / `#D93B2B` | `196, 43, 28` / `217, 59, 43` | — | — | — |

> **TUI alignment note:** `hearth-tui` uses 24-bit `Color::Rgb(...)` constants in `crates/hearth-tui/src/view.rs`. Keep TUI semantic roles aligned with this table (`EMBER` / `ARCANE` / `EMERALD` / `GOLD` / `RUBY` / `BORDER` / `MUTED` / `INK`), converging exact RGB values whenever TUI styles are updated.

---

## 3. Geometry & Layout Rules

Every surface follows calm, architectural hairline discipline:

- **Zero Nested Boxes**: Do not stack bordered cards inside bordered panels. Separate primary regions with single `1px` `#1F2532` hairlines and subtle plane contrast (`#0B0C0F` canvas vs. `#0E1015` rails).
- **Sharp Radii (`0px`–`2px`)**: Buttons, inputs, status tags, and progress tracks use `0px` or `2px` corner radius. Never use bubbly `999px` pill capsules or large rounded squircles.
- **Restrained `2px` Focus Indicator**: Use a crisp `2px` `#E87A30` ember bar strictly to mark the active view tab, selected row, or focused input — never decorate idle containers with warm stripes.
- **`1px` Obsidian Hairlines**: Separate structural regions, list sections, and the 50/50 Fleet lanes with solid `1px` `line` (`#1F2532`) seams rather than drop shadows or blurred halos.
- **`4px` Spacing Grid**: All padding, gaps, and control heights snap to `4px` increments (`4, 8, 12, 16, 20, 24px`).
- **`14px` Scrollbar Clearance Rule**: Every vertically scrollable container reserves at least **`14px` of trailing right padding** so badges, timestamps, and action buttons never clip behind or collide with the scrollbar thumb.
- **Crisp Rectangular Telemetry Meters**: Quota gauges, context-window bars, and token share meters use sharp `0px` rectangular fills inside `0px`–`1px` hairline tracks.

---

## 4. Typography & Tabular Numerals

Hearth pairs two bundled Figtree cuts (`crates/hearth-desktop/src/theme.rs`), with `Segoe UI` as the Windows fallback:

| Role | Font Family | Weights | Size | Rules |
|---|---|---|---|---|
| **UI Copy & Prose** | `Figtree` | Regular, Medium, SemiBold | `12px–14px` | Navigation, repo names, conversation messages, composer input, tooltips |
| **Section Headers** | `Figtree` | SemiBold | `10.5px–12px` | **UPPERCASE**, tracked letter-spacing (`+0.08em`–`+0.12em`), `muted` (`#848FA6`) or semantic accent ink |
| **Numeric Telemetry** | `FigtreeTab` | Regular, Medium, Bold | `11px–20px` | **Mandatory** for all timers, turn durations, token counts, costs, percentages, session counts, and table numbers so 500ms live ticks never jitter horizontally |

---

## 5. Shell Information Architecture — Hybrid A + B Single-Bar Shell

The locked desktop layout combines **single-bar chrome** (no stacked title + nav bars) with **calm hairline rails** and **borderless workspaces**:

### Shell Hierarchy (Desktop)

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│  Merged Top Header Bar (42px · #0E1015 · bottom 1px #1F2532 hairline)       │
│  [H-Gate + View Tabs: Focus · Fleet · Gallery · Claims · Charts · Settings] │
│                                  [Compact Quota · Anvil Lock · Win Controls]│
├──────────────────┬─────────────────────────────────────────┬────────────────┤
│ Calm Aside Rail  │ Main Canvas (#0B0C0F · zero nested box) │ Hairline Right │
│ (264px · #0E1015)│                                         │ Telemetry Rail │
│                  │ • Focus: Borderless conversation stream │ (#0E1015,      │
│ • Search         │          + flat docked composer         │  collapsible   │
│ • Active /       │ • Fleet: Hairline 50/50 split lanes     │  via Alt+I)    │
│   Provider       │          [Antigravity │ Claude]         │                │
│ • Repos          │          divided by 1px #1F2532 seam    │ • Status/Times │
│ • Threads        │ • Gallery: Generated image artifacts    │ • Token Split  │
│                  │ • Claims: Territory + Anvil Build Lock  │ • Artifacts    │
│                  │ • Charts: Tokens, Activity, Quota       │                │
│                  │ • Settings / Diagnostics                │                │
└──────────────────┴─────────────────────────────────────────┴────────────────┘
  ↑ 1px #1F2532 hairline                                     ↑ 1px #1F2532
```

### Core Structural Guarantees
1. **Single Merged `42px` Top Header Bar (`#0E1015`)**: hosts the Forged `H`-Gate mark, primary view navigation (active tab underscored by `#E87A30`), compact live telemetry/lock indicators, and native window controls in one calm horizontal band.
2. **`264px` Calm Aside Rail (`#0E1015`)**: houses session search, provider filter, repository index, and thread rows separated cleanly by `1px` `#1F2532` hairlines — no boxed list containers.
3. **Borderless Focus Stream (`#0B0C0F`) + Hairline Right Telemetry Rail (`#0E1015`)**: conversation prose breathes directly on the `#0B0C0F` canvas with zero nested message cards; the right telemetry rail (`Alt+I`) sits flush behind a `1px` `#1F2532` hairline.
4. **Hairline 50/50 Split Fleet Lanes (`#0B0C0F`)**: Google Antigravity on the left and Anthropic Claude on the right, separated strictly by a single `1px` `#1F2532` vertical hairline and headed by each provider's official mark.

### Keyboard Shortcut Map & TUI Parity

| Action | Desktop (`hearth-desktop`) | TUI (`hearth`) |
|---|---|---|
| Switch primary views | `Ctrl+1` Focus · `Ctrl+2` Fleet · `Ctrl+3` Gallery · `Ctrl+4` Claims · `Ctrl+5` Charts · `Ctrl+6` View 6 | `1` Camp · `2` Anthropic · `3` Google · `4` Loot · `5` Claims |
| Open Settings / Preferences | `Ctrl+,` | CLI flags / config file |
| Focus live session search | `Ctrl+F` | `/` (typeahead filter, `Esc` clear) |
| Cross-provider handoff | `Ctrl+H` | `h` or `/handoff [msg]` |
| Send prompt from composer | `Ctrl+Enter` | `i` to compose, `Enter` to send |
| Refresh sessions & live quota | `F5` | `r` (or `/usage`) |
| Toggle Right Telemetry Rail | `Alt+I` | `b` (toggle Dossier / compact switcher) |
| Toggle Focus / single-thread mode | `Ctrl+1` | `f` (hide Repos rail for wide Focus Dossier) |
| Navigate sessions / repos | Click / Arrow keys | `j` / `k` (`↑`/`↓`) sessions · `[` / `]` (`←`/`→`) repos |
| Jump to highest-urgency session | Triage Strip *Jump* button | `!` (Error > Waiting > Tool > Answering) |
| Command Palette / Help | Top bar controls | `?` or `Ctrl+P` or `/help` |

---

## 6. Public-Readiness Checklist

Before publishing or tagging a public release, verify every gate below:

- [ ] **Zero secrets**: no API keys, bearer tokens, OAuth cookies, or private credentials anywhere in source, git history, test fixtures, or storyboard screenshots.
- [ ] **Zero personal hardcoded paths**: no user-specific home paths (e.g., `C:\Users\<name>`, machine hostnames, or local drive tool directories) hardcoded in production code or public docs — derive paths via OS standard directories (`dirs` / environment variables) with clean fallbacks.
- [ ] **Dual licensing**: repository root contains both [`LICENSE-MIT`](../LICENSE-MIT) and [`LICENSE-APACHE`](../LICENSE-APACHE), matching `license = "MIT OR Apache-2.0"` in `Cargo.toml`.
- [ ] **Read-only provider observation**: default inspection reads local Antigravity and Claude session files strictly read-only at **0 token cost**; active dispatch or terminal launch only occurs on explicit user action, with no shell-interpolation injection vectors.
- [ ] **Brand asset hygiene**: `docs/brand/hearth-icon.svg`, `docs/brand/hearth-banner.svg`, `assets/hearth-icon.png`, and `assets/hearth.ico` all match `crates/hearth-icon/src/lib.rs` (Forged `H`-Gate) and are verified crisp across dark/light backgrounds and all 8 Windows icon sizes (`16, 20, 24, 32, 40, 48, 64, 256`).
