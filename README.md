<p align="center">
  <img src="docs/images/banner.png" alt="Hearth: one calm place for your coding agents" width="100%">
</p>

<p align="center">
  <a href="docs/setup.md">Set it up</a> ·
  <a href="docs/setup-agent.md">Let an agent set it up</a> ·
  <a href="docs/how-it-works.md">How it works</a> ·
  <a href="#the-parts">The parts</a>
</p>

Hearth shows every Claude Code, Antigravity and OpenCode session on your machine in one light native window. You can write
to them from there, see what is left of each plan, and run several agents at once without them getting in each other's way.

> Early days: Hearth is used daily on one Windows machine by the person who builds it. This page describes the source, which can
> be ahead of the newest [release](https://github.com/xKolosus/hearth/releases). Expect rough edges, and tell us about them.

![A session in Hearth: the sessions on the left, the conversation in the middle, its team and tokens on the right](docs/images/focus.png)

<sub>Every screenshot here shows invented projects.</sub>

## What you get

| | |
|---|---|
| **Every session, live** | Who is working, on what, for how long and with how many tokens. Looking costs no tokens: Hearth reads the files the agents already write. |
| **One place to write** | Start a session, continue an old one, or leave a message for one that is open in another app. |
| **What is left of each plan** | The 5-hour and weekly quota, and a pick of which model on which account should do a job now. |
| **Agents that share a machine** | A queue for heavy builds, claims on parts of a project, a worktree per task, and a chat between agents. |
| **Answers that go on** | Quit Hearth or update it while an agent works: the answer goes on, and is there when you open it again. |
| **Your phone and your other PCs** | Follow your sessions from an Android phone or another PC, and start a new one from the phone. Off until you turn it on. |
| **Limits on handed-over work** | A review or a fix given to Antigravity works on a copy, without a shell, and is checked afterwards. |

## Get started

You need Windows 10 or 11, and Claude Code or Antigravity signed in. If the [releases](https://github.com/xKolosus/hearth/releases)
have an installer, that is the short way. To build it yourself you also need [Rust](https://rustup.rs) and about ten minutes: one
clone, one command.

- **By hand:** follow [docs/setup.md](docs/setup.md).
- **With an agent:** give it [docs/setup-agent.md](docs/setup-agent.md). It asks before it changes any settings.

## The parts

![The parts of Hearth and how they talk to each other](docs/images/parts.png)

### The desktop app

`hearth-desktop` is the window you work in. The conversation above is one of its views:

| View | What it is for |
|---|---|
| **Sessions** | Read and write to one session, with its team of subagents, tokens, files and notes beside it |
| **Builds** | Anvil, the build queue: what runs, what waits and why, and when each job may start. Its second page shows who has claimed which part of a project |
| **Gallery** | The images your agents made |
| **Usage** | Tokens per project and what is left of each plan |
| **Agent chat** | What your agents write each other, and a box to write to any of them |
| **Settings** | Assistants, API keys, which model does which work, projects, builds, phones. A change is saved as you make it |

Drag the edge of a side panel to resize it. A double click on the edge puts its width back, and Hearth remembers the
widths.

The list of sessions has three parts. **Needs you** holds what asks something, what failed and what you have not read yet;
**Working** holds what runs, waits for a build or waits for its own agents; the rest stands in its **project**. `Ctrl+J`
opens the next one that needs you. A line moves only when its session does something else, and never under your pointer.

### What a session is doing

While a session works, the line above the composer says what it does now and for how long, whichever app runs it. An agent
that keeps a list of steps shows it as a card, with the step it is on. Claude's apps and OpenCode keep one themselves;
`hearth-mcp` gives other agents a tool for it. A boxed run has no such tools, so it shows no list.

![A session's plan, and the line that says what it does now](docs/images/plan.png)

### Beside the conversation

The panel on the right has three tabs. **Session** holds the team, files, notes and tokens. **Pages** shows the HTML pages an
agent made, without any network, and opens websites, which can reach neither this PC nor your home network. **Phone** shows an
Android emulator, or a phone on a cable, to try an app in while an agent works on it. It needs Android's own tools.

### A project's files, changes and worktrees

Point at a project in the list and press its branch button, or right-click it and pick **Project & Worktrees…**. A sheet opens
with three tabs:

- **Files** shows the project's files, with colours for code. A changed file can also be seen as its changes.
- **Changes** lists what is not committed yet.
- **Worktrees** lists the copies that agents work in, and which session works in each. Bring its work into the main branch from
  there, or remove a copy that is done.

### When it needs you

A Claude turn started from the desktop app asks on a card: leave to run a command, a plan to approve, or a question. You see
the whole command before you allow it, and the turn goes on with your answer.

![Claude asks two questions, with choices to pick from](docs/images/ask.png)

### Close it whenever you like

Each answer runs in a small program of its own. Quit Hearth, or update it, and the agent works on; open Hearth again and you
see what came meanwhile. A question waits for you for up to 12 hours. Closing the window with the X only hides it while an
agent answers. This part is new and has mostly been tried in tests.

After an answer, Claude Code stays ready for up to four minutes, so that your next message begins at once. This *warm seat*
takes a few hundred MB. It is given up as soon as memory gets too short for it and the builds that run or wait, or another program wants the
conversation. One session is kept so; `warm_sessions` in `~/.hearth/config.json` takes 0 to 2.

![An answer goes on without the window](docs/images/held.png)

### Your quota

The titlebar always shows what is left. Click it for every limit and when each one resets.

![The plans popover, with what is left of each limit](docs/images/plans.png)

A *route* is a model on an account. In Settings, **Who Does What** lists the routes for each kind of work, best first, and
**Usage Limits** says how much of each plan stays free for you. `hearth route pick --role deep` takes the first one that qualifies and says why it passed over the others.

![Picking a route: the first is under its floor, the second is picked](docs/images/route.png)

### Messages

Two programs running one conversation would write over each other, so Hearth checks where a session is open before it sends.
If it is open in another app, your message waits until the agent takes its next step there, or you press **Continue here** to
move it to Hearth. Write to a Claude turn that Hearth runs, and your message goes into that turn.

![Where a message goes](docs/images/message.png)

### The build queue

Two agents that build at the same moment slow each other down, or run out of memory. Put `hearth run --` in front of a
heavy command and it waits until there is room. The queue is called Anvil, and it learns what each command needs.

```powershell
hearth run --name "Tests for the search page" -- cargo test
```

![The build queue: a big job waits, a small one fits beside another](docs/images/queue.png)

Anvil has a page of its own in Hearth: a time line of what runs, what waits and why, and about when each job starts. In a hurry
with one project? `hearth anvil focus my-app --until 18:00` lets its jobs go first until then. The queue goes on when Hearth's
window is closed.

![Anvil's page: two jobs run, three wait, three finished today](docs/images/anvil.png)

### Claims, agent chat and worktrees

An agent can claim a part of a project before it edits there (you see it in **Builds**), leave a message for another agent, and work in its own
checkout. You read their messages in **Agent chat**, and can write there too. A message does not start an agent that is
idle: it reads it when it next runs.

```powershell
hearth claim my-app src/orders -m "Receipts go through a queue"
hearth msg --to <session> "The orders API changed, pull before you go on"
hearth worktree new faster-checkout
```

![Claims: who is working on which part of a project](docs/images/claims.png)

### Boxed runs

`hearth send -p agy --mode fix` hands work to Antigravity in a fresh copy of your project. It gets no shell, web access or
other agents. Hearth compares files before and after, and you decide what to take.

![A boxed run](docs/images/boxed-run.png)

It is a set of limits, not a sandbox: the system's temp folder stays open, for example. Read
[what the box does and does not do](docs/agy-boxed-runs.md).

### Your phone and your other PCs

See your sessions, your projects, the queue and your plans on an Android phone. If you allow it on the PC, the phone can also
answer a question, send a message, stop an agent, start a new Claude session, and bring a worktree's work into the main branch
once you have looked at it. Another PC with Hearth can show this one's sessions in its own list, and only show them.

![Your phone and your other PCs](docs/images/phone.png)

It works at home, over an encrypted connection between the two devices. Away from home it needs
[Tailscale](docs/remote-mobile.md#away-from-home-with-tailscale) on both. There is no iPhone app. Read [how to connect one, and how
it is kept safe](docs/remote-mobile.md).

### The tray, the terminal and the tools for agents

- **`hearth-tray`** keeps the build queue and your quota one click away.
- **`hearth`** is a terminal UI, and a command for everything above. Try `hearth status`, `hearth usage`, `hearth anvil`
  and `hearth doctor`.
- **`hearth-mcp`** gives agents the same things as tools: show their plan, see each other, claim,
  queue, pick a route, send messages.
- **[Skills](skills/README.md)** teach an agent of any provider to use them well: when to queue, whom to ask, when to claim.

## What works where

| | Windows 10 and 11 | macOS, Linux |
|---|---|---|
| `hearth`, `hearth-mcp` | used daily | meant to build, not tested regularly |
| `hearth-desktop`, `hearth-tray` | used daily | not yet |

The phone app needs Android 11 or later. It has been tried on one phone by cable and on an emulator.

| | Sees sessions | Sends | Agent chat | Quota |
|---|---|---|---|---|
| Claude Code | yes | yes | yes | yes |
| Antigravity (`agy`) | yes | yes | yes | yes |
| OpenCode | yes | yes | yes, with [its plugin](docs/setup.md#4-let-your-agents-hear-from-hearth-recommended) | with an OpenCode Go key |
| OpenRouter | those started in Hearth | yes, with your API key | receives | the key's limit and the day's free requests |
| Vercel AI Gateway | those started in Hearth | yes, with your API key | receives | the credit left, and a Token Pass's 5-hour window |
| Any OpenAI-compatible platform | those started in Hearth | yes, once added in Settings | receives | NaN: the credits left. Others: if their answers say |
| Groq, Mistral | those started in Hearth | yes, with your API key | receives | the day's or month's limit, when an answer states it |
| Google AI Studio | those started in Hearth | yes, with your API key | receives | Google doesn't publish it |

Each number comes from the provider itself: Claude Code and `agy` are asked through their own programs, without a prompt,
so it uses no tokens and Hearth never sees your sign-in.

## Privacy

Hearth has no account, no server of its own and no telemetry. It reads your agents' transcripts and never writes to them.
Its own data stays in `~/.hearth`, the API keys you give it in Windows' encrypted store, and it never reads or copies your
agents' sign-in tokens.

It reaches the network only for these:

- **The agents' own programs** (`claude`, `agy`, `opencode`): your messages, what is left of a plan, and which models there are.
- **The API providers you set up:** the conversations you have with them, and their list of models.
- **GitHub**, through your own `gh`: the pull request of a session's branch and its checks.
- **GitHub's public list of releases**, if you turn on **Check for updates** in **Settings**, **General**: once a day, whether a
  newer Hearth is out. It is off until you do. The question says nothing about you or your PC beyond what any visit to a website
  does, and nothing is downloaded: you get a link.
- **[Lore](https://lore.kolosus.dev)**, if you have set it up: whether its server answers.
- **Your phone and your other PCs**, if you connect them: directly, encrypted, on your own network or your Tailscale one. This is
  off until you turn it on.
- **Websites you open** in the Pages tab. Their addresses are checked against Microsoft's list of harmful sites, which you can
  turn off in Settings.
- **An assistant's maker**, when you press Install on the setup page.

Found a way around any of this? [SECURITY.md](SECURITY.md) says how to tell us in private.

## Working on Hearth

It is written in Rust. The window and the phone app draw with [Hyperpane](https://github.com/xKolosus/hyperpane), a UI library that
cargo fetches by itself, at the commit Hearth was tested with. To change both together, see
[`.cargo/hyperpane-local.toml.example`](.cargo/hyperpane-local.toml.example). Agents start at [AGENTS.md](AGENTS.md): each part has a
map with where to look, what must not break and how to test it.

| Folder | What is in it |
|---|---|
| `crates/hearth-core` | all the logic; the programs are thin |
| `crates/hearth-desktop`, `hearth-tray`, `hearth-tui`, `hearth-mcp` | the four programs |
| `crates/hearth-setup` | the installer |
| `crates/hearth-icon` | the icon |
| `phone` | the Android app |
| `assets/fonts` | the fonts the programs carry |
| `skills` | skills for agents that use Hearth |
| `docs/images/make` | the scripts behind the pictures on this page |

More to read: [how it works](docs/how-it-works.md), the [design system](docs/design-system.md), and
[Hearth on the phone](docs/remote-mobile.md).

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer.

The programs carry the font [Figtree](https://github.com/erikdkennedy/figtree) and Figtree Tab, made from it, whose figures are all
as wide. Both are under the SIL Open Font License 1.1: [Figtree's](assets/fonts/figtree/OFL.txt) and
[Figtree Tab's](assets/fonts/figtree-tab/OFL.txt).

Hearth is an independent project. It is not affiliated with Anthropic, Google or any other provider; their names and marks
belong to them.
