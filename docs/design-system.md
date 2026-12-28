# Hearth Design System v2 — Calm Charcoal & Option A Chrome

Shared visual language, design tokens, shell architecture, tray popup specification, and public-readiness rules across **Hearth Desktop** (native Hyperpane), **Hearth Tray** (native Win32 popup), and **Hearth TUI** (cross-platform Ratatui).

---

## 1. Brand Mark & Philosophy — The Fireplace & Calm Charcoal

Hearth is a multi-provider command deck tuned for long-session visual comfort (inspired by Claude Desktop, T3 Code, and Codex). Its identity pairs one printed brand mark with warm-neutral charcoal surfaces and translucent hairlines:

- **Brand mark**: a small `h` that is a fireplace (its stem the chimney, its arch the opening, a fire on two logs inside), drawn like a matchbox label or an old engraving. Anvil's mark is its companion: an anvil just struck. Flat inks only: no gradient, no glow, nothing that looks rendered.
- **Locked Chrome (Calm Charcoal)**: `#141518` primary canvas, `#101114` titlebar/rail chrome, `#1B1C21` elevated surfaces, translucent white alpha hairlines (`WHITE.alpha(16)` / `WHITE.alpha(28)`) instead of heavy opaque box outlines, and soft off-white ink (`#E6E7EC`, ~12:1 contrast) to eliminate harsh OLED halation. Ember `#E27D3E` is reserved for Hearth identity, active focus cues, and primary actions.

Avoid nested opaque card-in-card outlines, soft glassmorphism, heavy drop shadows, or decorative gradients inside dense workspace views.

### Iconography & Brand Assets

Both marks are drawn once, in `docs/brand/make.py`, which writes the SVG files and the shapes `crates/hearth-icon` rasters. All 7 provider marks are rendered from authentic W3C SVG geometry in `crates/hearth-desktop/src/logos.rs`.

| Mark | Source / Asset | Specification |
|---|---|---|
| **Hearth** | `docs/brand/hearth.svg`<br>`assets/hearth-icon.png` (`512×512`)<br>`assets/hearth.ico` (`16, 20, 24, 32, 40, 48, 64, 256`) | The night print: paper `#F3EADA` on ink `#211C19`, shade in `#D9481C` lines, fire in `#F6B733`. The programs' icon, and the mark inside Hearth. **No text inside the icon.** |
| **Anvil** | `docs/brand/anvil.svg` | The same inks: sparks `#D9481C` over a hot piece `#F6B733`. |
| **Other printings** | `*-paper.svg`, `*-lined.svg` | `paper`: an orange letter on a paper tile, for dark backgrounds. `lined`: outline and orange lines, only large, on pages and documents. |
| **Small and switching** | `*-small.svg`, `*-tab.svg` | `small`: under 32 px, without logs or engraved lines. `tab`: a browser tab's icon, paper where the browser is dark and night where it is light. The tray does the same with the taskbar. |
| **Hearth Banner** | `docs/brand/hearth-banner.svg` (`1280×320`) | Dark backdrop with subtle hairline grid, Hearth's mark on the left, geometric `HEARTH` wordmark + subtitle, and hairline provider strip. |
| **README pictures** | `docs/images/*.png` | The README's banner, diagrams and screenshots. Made by `docs/images/make/` from this page's colours and Figtree; the screenshots use an invented home folder. |
| **Google Antigravity** | `antigravity.google/favicon.svg` (`draw_antigravity_logo`) | Exact cubic-bezier ascending arch. Its top runs from green through yellow and orange to red, and blue `#3D90FB` covers it from the middle down, as in the app's own icon. |
| **Anthropic Claude** | Official `viewBox="0 0 24 24"` starburst (`draw_claude_logo`) | Exact 24×24 vector starburst path filled flat in `#D97757`. |
| **OpenCode** | `opencode.ai/favicon.svg` (`draw_opencode_logo`) | Dark rounded tile (`#131010`, border `#2C2828`), inner `#5A5858` counter block, and crisp 4-bar white `O`-frame. |
| **OpenRouter** | Simple Icons `viewBox="0 0 24 24"` split-arrow (`draw_openrouter_logo`) | Exact split-arrow SVG path with violet linear gradient (`#C4B5FD → #8B5CF6 → #6D28D9`). |
| **Mistral** | `mistral-color.svg`, `viewBox="0 0 24 24"` (`draw_mistral_logo`) | Exact 5-band warm pixel mosaic (`#FFD800`, `#FFAF00`, `#FF8205`, `#FA500F`, `#E10500`). |
| **Groq** | `groq.svg`, `viewBox="0 0 24 24"` (`draw_groq_logo`) | Exact geometric `g`-hook SVG path filled flat in `#F55036`. |
| **Google AI Studio** | `aistudio.svg`, `viewBox="0 0 24 24"` (`draw_google_api_logo`) | Rounded code frame (`#4285F4 → #60A5FA`) plus Gemini 4-point spark (`#3186FF → #38BDF8 → #34A853`). |

### Mark Hygiene
- Preserve clear space equal to at least `12.5%` of icon width around a standalone mark.
- Always render authentic W3C SVG provider logos without altering aspect ratios, recoloring brand marks (e.g., Claude `#D97757`, Groq `#F55036`), or substituting generic glyphs.
- Never place text inside the tile, and never put gradients, glows or shadows on the marks.
- Try an icon on light, dark and coloured taskbars before changing its tile: an orange tile vanishes on an orange system colour.
- When updating `.ico` files, always embed crisp 32-bit RGBA PNG frames at all 8 Windows shell sizes (`16, 20, 24, 32, 40, 48, 64, 256`), matching `hearth_icon::ICON_SIZES`.

---

## 2. Color Tokens — Calm Charcoal

Canonical desktop tokens live in `crates/hearth-desktop/src/theme.rs` (`Palette` / `DARK`). `hearth-tray` mirrors them 1:1 in `crates/hearth-tray/src/popup_layout.rs`, and `hearth-tui` maps semantic roles directly to the same RGB values on 24-bit terminals.

### Calm Charcoal Surface, Hairline & Ink Ramp

| Token | Value | RGB | Role |
|---|---|---|---|
| `bg` | `#141518` | `20, 21, 24` | Primary application canvas, conversation stream, workspace lanes |
| `bar` / `rail` | `#101114` | `16, 17, 20` | Minimal 36px titlebar, 48px far-left icon rail, tray popup header |
| `surface` | `#1B1C21` | `27, 28, 33` | Elevated panels, inputs, composer surface, quota track |
| `surface_alt` | `#22242B` | `34, 36, 43` | Secondary recessed/raised surface & tray separators |
| `surface_hover` | `#292C34` | `41, 44, 52` | Pointer hover fill on buttons/rows & tray outer border |
| `selection` | `#23262F` | `35, 38, 47` | Active selected thread/row highlight & pressed ghost fill |
| `bubble_user` | `#1E2027` | `30, 32, 39` | User message bubble fill |
| `code_bg` | `#0F1014` | `15, 16, 20` | Recessed code block & inline preformatted backdrop |
| `line` | `WHITE.alpha(16)` | `255, 255, 255, 16` | Default translucent structural hairline & chart gridline |
| `hairline_strong` | `WHITE.alpha(28)` | `255, 255, 255, 28` | Emphasized translucent hairline (focused/elevated edges) |
| `ink` | `#E6E7EC` | `230, 231, 236` | Primary headings, active titles, KPI values (~12:1 on `bg`) |
| `body` | `#B4B8C5` | `180, 184, 197` | Readable body copy & conversation prose |
| `muted` | `#787E8F` | `120, 126, 143` | Metadata, timestamps, uppercase section labels, idle ink |
| `on_accent` | `#111215` | `17, 18, 21` | High-contrast ink over filled ember actions |

### Forged Ember Accent (Identity, Active Focus & Primary Actions)

| Token | Hex | RGB | Role |
|---|---|---|---|
| `accent` | `#E27D3E` | `226, 125, 62` | Active rail/nav bar, focus indicator, primary CTA, Hearth identity |
| `accent_hover` | `#EE8E52` | `238, 142, 82` | Primary button hover state |
| `ember_soft` | `#281D17` | `40, 29, 23` | Warm tint for waiting-for-input callouts & tray count badge |
| `ember_bright` | `#F0AE62` | `240, 174, 98` | Waiting-for-input badge ink & warm highlights |

### Provider Tokens

Every provider is identified by **its authentic W3C SVG mark**. Its hue lives **only in that mark** (and in the Usage charts' series, which are a legend): lane and card titles are `ink`, toggles are `accent`, buttons are neutral (`surface_alt`, `line` border, `body` ink), a picked provider filter is the neutral segmented-track selection, a selected row's stripe is `accent`, and quota gauges take the quota tone (below), not the provider's colour. The triplets below are kept for the marks, the charts and the tray.

| Provider | Token Base | Primary | Soft Bg | Hover Bg | Authentic Logo Rule |
|---|---|---|---|---|---|
| **Google Antigravity** | `google` | `#6BA8F2` | `#182334` | `#1F2E44` | `antigravity.google/favicon.svg` ascending arch |
| **Anthropic Claude** | `anthropic` | `#D98262` | `#281D18` | `#35261F` | Official 24×24 starburst (`#D97757`) |
| **OpenCode** | `opencode` | `#38BDF8` | `#112430` | `#163142` | `opencode.ai/favicon.svg` 4-bar `O`-frame tile |
| **OpenRouter** | `openrouter` | `#A78BFA` | `#211A33` | `#2D2345` | Simple Icons 24×24 split-arrow mark |
| **Mistral** | `mistral` | `#FB923C` | `#2A1D12` | `#382618` | `mistral-color.svg` 5-band warm pixel mosaic |
| **Groq** | `groq` | `#F87171` | `#2B181A` | `#3A2023` | `groq.svg` 24×24 geometric `g`-hook (`#F55036`) |
| **Google AI Studio** | `google_api` | `#2DD4BF` | `#122626` | `#183434` | `aistudio.svg` frame + Gemini 4-point spark |
| **Vercel** | `vercel` | `#D5D9E3` | `#24262D` | `#30333C` | Simple Icons 24×24 triangle, white |

### Status Tokens

Desaturated for calm legibility on charcoal (`status_colors()` and `Tone` in `theme.rs`). Status colour stays wherever it says something: pills, dots, the running card's stripe, quota gauges.

| State | Ink Token | Ink Hex | Surface Token | Surface Hex |
|---|---|---|---|---|
| **Answering / Live** | `green` | `#4CC88E` | `green_bg` | `#152720` |
| **Tool Use / Active Work** | `amber` | `#E5B45B` | `amber_bg` | `#272015` |
| **Waiting / Needs Input** | `ember_bright` | `#F0AE62` | `ember_soft` | `#281D17` |
| **Idle** | `muted` | `#787E8F` | `idle_bg` | `#1F2128` |
| **Error** | `red` | `#E56F72` | `red_bg` | `#2B191B` |
| **Destructive Action** | `danger` / `danger_hover` | `#C42B1C` / `#D93B2B` | — | — |

### Pills (`theme::pill`, `theme::set_pill`)

A pill says one thing about its subject: **sentence case** ("Running command", "Connected", "MCP linked", "Key found", "Pinned", "Stale", "Free"), `PILL_H` (**20px**) tall, `7px` side padding, `RADII.badge`, Figtree Medium `TEXT_SECONDARY` (12px) in its `Tone`'s ink on its `*_bg` fill: `Green`, `Amber`, `Red`, `Ember` (waiting for input), `Idle` (`muted` on `idle_bg`) or `Neutral` (`body` on `surface_alt`). Provider hue is never a tone, and a provider is never a pill: its mark says it.

### Quota tone (`theme::quota_tone_color`)

A quota number and its gauge take one colour from what is left: **green** above 40%, **amber** above 15%, **red** at or below 15%, and **muted** for an estimate (a guess is never coloured as a reading). A plan below its route's floor (`RouteConfig.floors`, default 15%) is red. Gauges are `4px` tall, `surface_alt` track, round caps (`theme::draw_gauge`).

### The tightest window

A plan's one number is its **tightest window**: the reported window with the least left; an estimate only when the plan has no reported window (`quota_policy::tightest_window`). A window below its route's floor is never hidden behind a roomier one. Labels say what is **left**: "5h 27% left", "Wk 1% left", "~5h 82% left" (estimate).

---

## 3. Corner-Radius Hierarchy (`RADII`) & Geometry Rules

All corner radii come from `RADII` in `crates/hearth-desktop/src/theme.rs`:

| Token | Radius | Usage |
|---|---|---|
| `composer` | `14px` | Floating composer dock and modal surfaces |
| `card` | `10px` | User message bubbles, cards, and code blocks |
| `control` | `7px` | Primary buttons, search inputs, segmented tracks, and sidebar rows |
| `badge` | `6px` | Pills, titlebar chips, file chips, popover rows, and tray popup rows |

Additional layout discipline:
- **Translucent Alpha Hairlines**: separate regions with `1px` `line` (`WHITE.alpha(16)`) or `hairline_strong` (`WHITE.alpha(28)`) rather than heavy opaque borders or drop shadows.
- **Restrained `2px` Ember Active Bar**: mark the active icon-rail destination (and focused row/input cue) with a crisp `2px` `#E27D3E` ember bar — never decorate idle containers with warm stripes.
- **`4px` Spacing Grid**: snap padding, gaps, and control heights to `4px` increments (`4, 8, 12, 16, 20, 24px`).
- **`14px` Scrollbar Clearance**: every vertically scrollable container reserves at least `14px` trailing right padding so badges, timestamps, and buttons never clip behind the scrollbar thumb.

---

## 4. Typography, Type Scale & Zoom

Hearth bundles two Figtree cuts in `crates/hearth-desktop/src/theme.rs`, falling back to `Segoe UI` on Windows if registration fails. Every text size is a named token in `theme.rs`; no builder writes a literal size, and nothing is drawn below **11px** at 100% zoom (`TEXT_MIN`, checked by `ui/tests_type_scale.rs` over every view).

| Token | Size | Line height | Used for |
|---|---|---|---|
| `TEXT_PROSE` | `15px` | `1.4` (`LINE_PROSE`) | Transcript prose, the composer input, Markdown body in the artifact preview |
| `TEXT_TITLE` | `15px` SemiBold | single line | View and card titles, Markdown headings (weight, not size, sets them above prose) |
| `TEXT_DISPLAY` | `18px` SemiBold | single line | A document's first-level heading in the artifact preview — the only text above 15px |
| `TEXT_UI` | `13px` | `1.25–1.3` (`LINE_UI`) | Sidebar rows, buttons, pickers, tabs, menu items, row titles |
| `TEXT_SECONDARY` | `12px` | `1.25–1.3` | Metadata, timestamps, Inspector values, badges, chart labels, code and diffs |
| `TEXT_HEADER` | `11px` | single line | Section headers: **UPPERCASE**, SemiBold, `muted`; the floor for everything else. Section headers are the only uppercase text: titles, pills and labels are sentence case |

- **Numeric telemetry** (timers, turn durations, token counts, costs, percentages, table numbers) keeps **`FigtreeTab`** at whichever token the row uses, so live ticks never jitter horizontally.
- Wrapped text sets its line height with `theme::leading(font, LINE_PROSE | LINE_UI)`, which turns a target line height into Hyperpane's `Paragraph::leading` (a multiple of the font's own line height).
- Section headers are not letter-spaced yet: Hyperpane's `Label` has no tracking. Uppercase + SemiBold carries them until it does.

### Interface Zoom

- `Ctrl+=` (or `Ctrl++`) zooms in, `Ctrl+-` out, `Ctrl+0` back to 100%; Settings → General has the same control as a picker.
- Steps of **10%**, from **80%** to **150%** (`ZOOM_MIN`, `ZOOM_MAX`, `ZOOM_STEP`, `ZOOM_LEVELS`), always on whole percents.
- One factor scales text, spacing, radii and control heights together: text through Hyperpane's text scale (system text size × zoom), geometry through `zoom::ZoomPass`, which rescales fixed sizes, paddings, gaps, radii and virtual-list rows once per node after every callback. At 100% the pass returns immediately. Hairlines (1px borders) stay 1px.
- Builders keep writing 100% values. A builder that turns a measured on-screen width into a fixed size divides it back with `theme::unzoom`, and a fixed-height paragraph takes its height from `theme::para_height`.
- The pass tracks each field on its own: a field the pass wrote keeps its 100% base; a field a builder set since (an in-place restyle, a reused node) is a fresh 100% value. Restyling one field never rescales the others.
- Hyperpane's context menus size themselves from shaped (already zoomed) text, so the pass leaves them alone and `calm_charcoal_style` zooms their rows, padding and radius instead.
- A `ui.custom` painter that places things by literal offsets multiplies them by `theme::zoom()` (the charts, the quota gauges, the diff lines); a painter that only fills its rect needs nothing.
- Zoom above 100% is capped so the window still holds the 1020×640 layout in 100% units (`theme::fit_zoom`): the chosen level is kept and comes back when the window grows; the status line says which level fits. Zooming out is never capped.
- A zoom change rebuilds the feed (its paragraphs are measured at the zoom) and keeps the reader at the same share of the scroll.
- The level is saved as `ui_zoom` in `config.json` through `save_config_guarded`, which refuses to write over a broken file; the status line says "Zoom 110%" for about two seconds (and that it was not saved, when the file is broken).
- The tray popup is a separate Win32 process with its own metrics: it follows the Windows DPI and text size, not the desktop zoom.
- Not yet scaled: text and offsets drawn directly on chart canvases use the text scale for glyphs but fixed offsets.

### Spacing & Heights

The type grew; the layout did not get roomier. Density matches dense desktop tools (VS Code, Linear, Slack).

| Token / rule | Value | Used for |
|---|---|---|
| `ROW_H`, `MENU_ROW_H` | `30px` | Picker and context-menu rows; list rows stay at about 28–30px |
| `CONTROL_H` | `28px` | Buttons, fields and picker triggers in forms and Settings |
| `CONTROL_H_SM` | `24px` | Inline controls: the composer's model/effort/plan row, chips with a 13px label |
| Card padding | `12px` | Cards and Inspector sections; `16px` only on the composer and modals |
| Section gaps | unchanged | Grown only where the bigger type made a row cramped |
| Dense views | as before | Team list, Anvil queue, tables and Inspector fields keep their row pitch; only single-line rows whose text no longer fit grew by 2px |

### Pickers

Every dropdown — the composer's model and effort, every Settings select, the claim provider — is the one shared picker in `pickers.rs`:
- **Trigger**: a `CONTROL_H` (or `CONTROL_H_SM`) button, `RADII.control`, `surface` fill, `1px` `line` border, `surface_hover` on hover, label and chevron.
- **List**: a popover in the Calm Charcoal context-menu style (`POPOVER_BG`, `POPOVER_BORDER`, `RADII.card`, shadow, 5px inset), at least as wide as its trigger. Rows are `MENU_ROW_H` (44px with a one-line description), `RADII.badge` hover, an ember check on the current value; optional uppercase section headers when the list has more than one section.
- **Keys**: Up/Down move, Home/End jump, Enter picks, Esc closes, typing jumps to the first match (1s window); Down, Up or F4 on a focused trigger opens it. The list closes on an outside click, a view switch and `Ctrl+K`.
- **Model names**: display names, never ids ("Claude Opus 5.5", "Gemini 4 Neon (High)"); aliases fold into one row per family; the id is still what is sent. A model the session runs that is not in the list is added and selected.

---

## 5. Locked Shell Architecture — Option A (Approved 2026-12-20)

Option A replaces the legacy v1 `42px` stacked tab bar (`Focus / Fleet / Charts`) with a minimal `36px` titlebar, a `48px` far-left icon rail, and collapsible side drawers so utility views reclaim maximum horizontal canvas.

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│  Minimal Titlebar (36px · #101114 · drag region + OS window controls)       │
│  [Hearth]  Sessions / Repo  / Active Session        [Quota · Lock · ─ □ ×]  │
├───┬──────────────────┬───────────────────────────────────────┬──────────────┤
│48 │ Sessions Drawer  │ Main Canvas (#141518)                 │ Inspector    │
│px │ (248px, collaps- │                                       │ Rail         │
│   │  ible · Ctrl+B)  │ • Sessions: Stream + 14px composer    │ (collapsible │
│▌S │                  │ • Builds: Jobs, Claims and lock       │  Alt+I /     │
│ B │ • Search (Ctrl+F)│ • Gallery: Generated image artifacts  │  Ctrl+B)     │
│ G │ • Filter button  │ • Usage: Tokens, Activity, Quota      │              │
│ U │ • Needs you,     │ • Agent chat, Settings                │ • Status     │
│ C │   Working,       │                                       │ • Tokens     │
│   │   Projects       │                                       │ • Diffs      │
│   │ Auto-hidden on   │                                       │ • Artifacts  │
│[◧]│ Builds, Usage…   │                                       │              │
│[⚙]│ (+216px canvas)  │                                       │              │
└───┴──────────────────┴───────────────────────────────────────┴──────────────┘
  ↑ 48px Rail (#101114)  ↑ 1px WHITE.alpha(16) hairlines
```

### Shell Structure & Guarantees
1. **Minimal `36px` Titlebar (`#101114`)**: pure window drag area, contextual breadcrumb, quiet telemetry chips, the Inspector toggle and native OS window captions — no primary nav tabs competing for width.
   - **Chips** (`ui/titlebar.rs`): `CHIP_H` (**24px**), `RADII.badge`, `8px` side padding, `6px` gap, 12px `body` text with `FigtreeTab` numbers, no fill until hovered; the chip whose popover is open takes `selection`. Each is a focusable button (Tab reaches it, Enter opens it). Left to right:
     - **Running** — a green dot (red when one failed) and "3 running" (" · 1 error"); hidden when nothing runs. Opens the running list: the live sessions, most urgent first, each opening in Focus. It replaces the old ember "needs attention" strip: the titlebar says what is running, and each screen keeps a single ember primary action.
     - **Anvil and lock** — the anvil glyph and "2 run · 3 queued" (when Anvil answers), a `1×12` `hairline_strong` rule, then a lock glyph with the holder in `amber`, or overlaps in `red`; what has nothing to say is hidden. Opens Builds, on its claims while they overlap.
     - **Mail** — unread agent mail; hidden at 0. Opens a list of the sessions with unread mail; a click opens that session.
     - **Plans** — per plan with a reading, its mark, a `22×4` gauge and its tightest window ("15%", "~5%"), in the quota tone; the three tightest plans, then "+N", then a chevron; "Quota" when nothing has been read. Opens the plans popover.
   - **Plans popover**: `400px` wide, right-aligned to its chip `4px` below it, in the picker list's style (`POPOVER_BG`, `POPOVER_BORDER`, `RADII.card`, `5px` inset, `8px` at the bottom). A `30px` header ("PLANS AND QUOTA", "6 plans"); per plan a `30px` row (mark, name `TEXT_UI` SemiBold `ink`, vendor `muted`, state dot and text: "Reported" green, "Estimated" muted, "Below floor" red) and one `24px` row per window (label `118px` `muted` ellipsised, gauge filling the rest, "62% left" `60px` right-aligned, reset "in 4h 59m" `76px` right-aligned `muted`); then "Refresh quota" and "Usage and limits…" (`Ctrl+4`). Every width is fixed or a share of the popover's and every text is ellipsised, so nothing reaches outside it at 80–150%; a body taller than the window scrolls inside it with the 14px clearance (`ui/tests_titlebar.rs` lays out six plans with long names at 80, 100 and 150%). It closes on Esc, an outside click, a view switch and a zoom change.
   - The Inspector toggle is a `28×28` icon button (`selection` when the pane is open). F5 refreshes the snapshot; the plans popover's "Refresh quota" probes agy.
2. **Far-Left `48px` Calm Charcoal Icon Rail (`#101114`)**:
   - Primary destinations (top): **Sessions**, **Builds**, **Gallery**, **Usage**, **Agent chat** — active item signaled by a **`2px` `#E27D3E` ember bar**.
   - Utility controls (bottom): **Toggle Drawer** (`Ctrl+B`) and **Settings** (`Ctrl+,`).
3. **Collapsible Sessions Drawer** (`248px`, dragged by its edge from `220px` to `420px`): houses New session, search with the filter button beside it, repository index, and thread list. The button opens one panel (what to show, whose, how it is arranged); only the filters that are on show as chips under the search. The agents of a session are folded behind their number on its line, which a click opens. Auto-hides on utility pages (**Usage**, **Builds**, **Gallery**, **Settings**) to yield **`+216px` net canvas width**.
   - **Three parts** (`ui/sections.rs`): **Needs you** (asks first, then failed, then answers nobody opened, the longest wait first; `10`, then "more"), **Working** (at work in any app, waiting for a build, or for its own agents; `5`, then "more"), **Projects**. A session stands in one part only, with its agents under it. It changes part only when its state does, never while the pointer is on the list. After two days an unread answer goes back to its project and keeps its mark.
   - **The mark at the end of a line**: "Asks you" amber pill, "Failed" red pill, "Question" amber dot (the answer ends with one), "Answer" blue dot, "Job runs" or "In queue" green, else the time.
4. **Collapsible Right Inspector Rail** (`276px`, dragged from `240px` to `520px`; the centre always keeps `480px`. A double click on an edge resets it, a pull far past the minimum closes the panel): toggled via `Alt+I` (or panel controls with `Ctrl+B`), showing session status, token breakdown, diffs, and artifacts behind a `1px` `WHITE.alpha(16)` hairline. Three tabs head it: **Session** (all of that), **Phone** (an Android emulator or a phone by cable) and **Pages** (`Ctrl+Shift+P`), the HTML pages of the session. A page opens there beside the conversation, and the panel takes a width of its own (`560px`, `360px` to `1000px`); in a window without room for both it opens in the centre. *Larger* moves it to the centre and `Esc` brings it back, without loading it again. Pages stay offline: blocked addresses are counted in a line, and a link clicked in one shows its whole address and opens only with *Open link*. An address field heads the tab: it opens a **website** in the same place, with Back, Forward, Reload, *Larger* and *In browser*. A website reaches the internet but never this PC or the home network, keeps nothing (private mode), and takes no downloads or uploads. The field always shows the address the engine tells, from its beginning, never a page's title. Words are not searched: they get a hint. No agent opens a website.
5. **The conversation**: provider marks, no provider tags.
   - **Plan card** (Conversation, the last thing in the feed before Team): `surface`, hairline, `RADII.card`, `6px` inset. A `28px` header (chevron, "Plan", "Step 2 of 4" or "1 of 3 done") and one `26px` row per step with the Team card's status icons: running with `ink` text, done `muted`, pending `body`. Open while the session works, one line when it is quiet, gone when it is finished.
   - **Live strip** (above the composer): the dots, what the session does now in words ("Run every test", "Thinking") and for how long, then the step it is on. It also shows for a session at work in another app, without a Stop button. A session that waits for an answer shows none.
   - **Ask card** (above the composer): `surface`, `accent` hairline, `RADII.card`. One line that says who wants what ("Claude wants to run a command"), the whole command, change or plan in a `code_bg` box that scrolls past `220px`, then one filled button (Allow, Approve, Send answer) and outlined ones (Allow for this turn, Deny). What "this turn" covers is always written beside the buttons. Choices are `30px` rows with a round mark, or a square one when several may be picked. Several requests wait in line, oldest first.
6. **Builds** (`ui/builds.rs`): two pages, *Jobs* and *Claims and lock*, whose tab turns `red` when two claims cover the same files. **Jobs** is Anvil's page (`ui/anvil_page.rs`, `ui/anvil_timeline.rs`): a head (the mark, one line on what it is for, "How it works"), then one card where every job is a line on the same time line.
   - **The PC's figures**: processor as one square per core in the colours of the projects that hold them (a bar above `8` cores), memory, disk. They stand in the head from `960px` on, else under it.
   - **A line**: mark, name (`190px` to `300px`), its bar on the time line, how it goes (`118px`), and an arrow. A click opens it: the whole command, what it needs, why it waits. The bar's colour is the project's.
   - **Running now** (`60px` a line), **Waiting, in this order** (`52px`, `20` at a time, with why it waits), **Finished today** (`44px`, `6` at first; the title says how many didn't end well). A start that cannot be worked out is never guessed.
   - A job shows the name its agent gave it, else its kind and command.
   - **How it works** (`288px`, at the right, remembered): four steps and two facts. In a window narrower than `860px` it covers the page. With nothing to show, the steps stand in the middle of the page.
7. **Settings** (`ui/build_settings.rs`, `ui/settings_table.rs`): sections on the left (`212px`) under a search (`Ctrl+F`), one section at a time beside them, never wider than `700px`. A row is a name, a few words, and its control at the right.
   - A change is kept at once: there is no Save button. An arrow back to the usual shows only while a setting is something else.
   - A new setting is a row in the table, not a layout of its own, so the search finds it.

### Hearth vs. Hyperpane Ownership
- **`hyperpane::platform::TitleBar`** owns **OS hit-testing, Windows Snap Layouts, and caption button clicks only**.
- **Navigation chrome lives 100% inside `hearth-desktop`** (titlebar breadcrumb/telemetry, `48px` icon rail, collapsible drawer, and view routing). Keeping chrome out of the platform widget yields identical geometry across Windows captions and macOS traffic lights.

### Keyboard Shortcut Map & TUI Parity

| Action | Desktop (`hearth-desktop`) | TUI (`hearth`) |
|---|---|---|
| Switch primary views | `Ctrl+1` Sessions · `Ctrl+2` Builds · `Ctrl+3` Gallery · `Ctrl+4` Usage · `Ctrl+5` Agent chat · `Ctrl+6` Settings | `1` Camp · `2` Anthropic · `3` Google · `4` Loot · `5` Claims |
| Next session that needs you | `Ctrl+J` | `!` |
| Open Command Palette | `Ctrl+K` | `?` or `Ctrl+P` or `/help` |
| Open Settings / Preferences | `Ctrl+,` | CLI flags / config file |
| Focus live session search | `Ctrl+F` | `/` (typeahead filter, `Esc` clear) |
| Cross-provider handoff | `Ctrl+H` | `h` or `/handoff [msg]` |
| Toggle Sessions Drawer | `Ctrl+B` | `f` (hide Repos rail for wide Focus Dossier) |
| The session's pages beside the conversation | `Ctrl+Shift+P` | — |
| In an open website: address, reload, back, forward | `Ctrl+L`, `F5`, `Alt+Left`, `Alt+Right` | — |
| Toggle Right Inspector Rail | `Alt+I` | `b` (toggle Dossier / compact switcher) |
| Toggle Diff panel | `d` (plain key when no field has keyboard focus) | — |
| Send prompt from composer | `Enter`, or `Ctrl+Enter` if Settings says so | `i` to compose, `Enter` to send |
| Refresh sessions & live quota | `F5` | `r` (or `/usage`) |
| Zoom in / out / reset | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | — |
| New session | `Ctrl+N` (first button of the Sessions drawer) | — |
| Stop active run / New worktree | `Ctrl+.` / `Ctrl+Shift+N` | — |
| Navigate sessions / repos | Click / Arrow keys | `j` / `k` (`↑`/`↓`) sessions · `[` / `]` (`←`/`→`) repos |

---

## 6. Calm Charcoal Win32 Tray Popup (`hearth-tray`)

The Windows system tray popup (`crates/hearth-tray/src/popup_layout.rs` + `crates/hearth-tray/src/win/hearth_popup.rs`) is a pure Win32 FFI (`user32`, `gdi32`, `dwmapi`, `kernel32`) surface implementing Calm Charcoal directly at 0 runtime framework overhead.

### Window, Rendering & Memory Rules
- **Window Class**: `HearthTrayPopupClass`
- **Double-Buffered GDI**: renders the entire frame into an offscreen bitmap (`CreateCompatibleDC` / `CreateCompatibleBitmap`) and blits once to eliminate flicker; strict GDI handle cleanup on every paint cycle.
- **Windows 11 Rounded Corners**: applies `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND` and `DWMWA_BORDER_COLOR` matching `BORDER_FRAME`.
- **Keyboard Navigation**: `Up` / `Down` step through actionable rows (`step_selection`), `Enter` dispatches the selected row action, and `Esc` dismisses.
- **Working-Set Trim on Hide**: invokes `SetProcessWorkingSetSize` (`ffi::trim_working_set()`) whenever the popup hides to keep idle tray footprint minimal.

### Logical Metrics (96 DPI Baseline)

| Metric | Value | Constant |
|---|---|---|
| Popup width (default / min) | `360px` / `220px` | `POPUP_WIDTH_LOGICAL` / `MIN_POPUP_WIDTH_LOGICAL` |
| Header / Section heading height | `34px` / `24px` | `HEADER_HEIGHT_LOGICAL` / `HEADING_HEIGHT_LOGICAL` |
| Item row / Note row height | `30px` / `22px` | `ITEM_HEIGHT_LOGICAL` / `NOTE_HEIGHT_LOGICAL` |
| Separator height / Bottom pad | `9px` / `8px` | `SEPARATOR_HEIGHT_LOGICAL` / `BOTTOM_PAD_LOGICAL` |
| Row horizontal margin / radius | `10px` / `6px` | `ROW_MARGIN_X_LOGICAL` / `ITEM_RADIUS_LOGICAL` |
| Quota mini-bar (`W × H`) | `48px × 5px` | `QUOTA_BAR_WIDTH_LOGICAL` / `QUOTA_BAR_HEIGHT_LOGICAL` |

### 1:1 Palette Mapping (`popup_layout::palette`)

| Tray Constant | Hex | Matches `theme.rs` | Usage |
|---|---|---|---|
| `BG_CARD` / `BG_HEADER` | `#141518` / `#101114` | `bg` / `bar` | Popup canvas / top header band |
| `BORDER_FRAME` / `SEPARATOR` | `#292C34` / `#22242B` | `surface_hover` / `surface_alt` | Outer frame / section dividers |
| `HOVER_ROW` | `#23262F` | `selection` | Active/hovered row fill |
| `DANGER_HOVER` / `DANGER_TEXT` | `#2B191B` / `#E56F72` | `red_bg` / `red` | Destructive row hover & ink |
| `TEXT_PRIMARY` / `TEXT_SECONDARY` / `TEXT_HEADING` | `#E6E7EC` / `#B4B8C5` / `#787E8F` | `ink` / `body` / `muted` | Primary label / subtitle / section heading |
| `ACCENT_EMBER` / `BADGE_BG` | `#E27D3E` / `#281D17` | `accent` / `ember_soft` | Hearth mark accent / badge fill |
| `DOT_GREEN` / `DOT_EMBER` / `DOT_STEEL` | `#4CC88E` / `#E5B45B` / `#787E8F` | `green` / `amber` / `muted` | Live / tool-use / idle status dots |
| `QUOTA_TRACK` | `#1B1C21` | `surface` | `5px` quota mini-bar track |
| `QUOTA_GREEN` / `QUOTA_AMBER` / `QUOTA_RED` | `#4CC88E` / `#E5B45B` / `#E56F72` | `green` / `amber` / `red` | Mini-bar fill (`> 40%` green, `> 15%` amber, `≤ 15%` red) |

### Colored Provider Pills (`ProviderTag::colors_for`)

| Tag | Foreground | Background | Provider |
|---|---|---|---|
| `[CLAUDE]` | `#D98262` | `#281D18` | Anthropic Claude |
| `[AGY]` | `#6BA8F2` | `#182334` | Google Antigravity |
| `[OC]` | `#38BDF8` | `#112430` | OpenCode (and default fallback) |
| `[OR]` | `#A78BFA` | `#211A33` | OpenRouter |
| `[GROQ]` | `#F87171` | `#2B181A` | Groq |
| `[MISTRAL]` | `#FB923C` | `#2A1D12` | Mistral |
| `[AI STUDIO]` | `#2DD4BF` | `#122626` | Google AI Studio |
| `[VERCEL]` | `#D5D9E3` | `#24262D` | Vercel AI Gateway |
| its name | `#9DB0E0` | `#1C2130` | A platform added in Settings; its mark is its first letter on a tile |

---

## 7. Public-Readiness Checklist

Before publishing or tagging a public release, verify every gate below:

- [ ] **Zero secrets**: no API keys, bearer tokens, OAuth cookies, or private credentials anywhere in source, git history, test fixtures, or screenshots.
- [ ] **Zero personal hardcoded paths**: no user-specific home paths, machine hostnames, or local tool directories hardcoded in production code or public docs — derive paths via OS standard directories (`dirs` / environment variables) with clean fallbacks.
- [ ] **Dual licensing**: repository root contains both [`LICENSE-MIT`](../LICENSE-MIT) and [`LICENSE-APACHE`](../LICENSE-APACHE), matching `license = "MIT OR Apache-2.0"` in `Cargo.toml`.
- [ ] **Read-only provider observation**: default inspection reads local provider session files strictly read-only at **0 token cost**; active dispatch or terminal launch only occurs on explicit user action, with no shell-interpolation injection vectors.
- [ ] **Brand asset hygiene**: `docs/brand/*.svg` and `crates/hearth-icon/src/marks.rs` are what `docs/brand/make.py` writes, and `assets/hearth-icon.png` and `assets/hearth.ico` what `cargo run -p hearth-icon --example assets` writes.
