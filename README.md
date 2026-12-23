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

> Early days: Hearth is used daily on one Windows machine by the person who builds it. Expect rough edges, and tell us
> about them.

![A session in Hearth: the sessions on the left, the conversation in the middle, its team and tokens on the right](docs/images/focus.png)

<sub>Every screenshot here shows invented projects.</sub>

## What you get

| | |
|---|---|
| **Every session, live** | Who is working, on what, for how long and with how many tokens. Looking costs no tokens: Hearth reads the files the agents already write. |
| **One place to write** | Start a session, continue an old one, or leave a message for one that is open in another app. |
| **What is left of each plan** | The 5-hour and weekly quota, and a pick of which model on which account should do a job now. |
| **Agents that share a machine** | A queue for heavy builds, claims on parts of a project, a worktree per task, and mail between agents. |
| **Limits on handed-over work** | A review or a fix given to Antigravity works on a copy, without a shell, and is checked afterwards. |

## Get started

You need Windows 10 or 11, [Rust](https://rustup.rs), and Claude Code or Antigravity signed in. It takes about ten minutes.

- **By hand:** follow [docs/setup.md](docs/setup.md).
- **With an agent:** give it [docs/setup-agent.md](docs/setup-agent.md). It asks before it changes any settings.

## The parts

![The parts of Hearth and how they talk to each other](docs/images/parts.png)

### The desktop app

`hearth-desktop` is the window you work in. The conversation view above is one of six:

| View | What it is for |
|---|---|
| **Conversation** | Read and write to one session, with its team of subagents, tokens, files and notes beside it |
| **Board** | Every session side by side, one column per provider |
| **Gallery** | The images your agents made |
| **Anvil** | The build queue: what runs, what waits and why, and when each job may start |
| **Claims** | Who is working on which part of a project |
| **Usage** | Tokens per project and what is left of each plan |

Drag the edge of a side panel to resize it. A double click on the edge puts its width back, and Hearth remembers the
widths.

![The board: one column per provider](docs/images/board.png)

### What a session is doing

While a session works, the line above the composer says what it does now and for how long, whichever app runs it. An agent
that keeps a list of steps shows it as a card, with the step it is on. Claude's apps and OpenCode keep one themselves;
`hearth-mcp` gives other agents a tool for it. A boxed run has no such tools, so it shows no list.

![A session's plan, and the line that says what it does now](docs/images/plan.png)

### When it needs you

A Claude turn started from the desktop app asks on a card: leave to run a command, a plan to approve, or a question. You see
the whole command before you allow it, and the turn goes on with your answer.

![Claude asks two questions, with choices to pick from](docs/images/ask.png)

### Your quota

The titlebar always shows what is left. Click it for every limit and when each one resets.

![The plans popover, with what is left of each limit](docs/images/plans.png)

A *route* is a model on an account. For each kind of work you list the routes you would use, best first, and the least quota
each should keep. `hearth route pick --role deep` takes the first one that qualifies and says why it passed over the others.

![Picking a route: the first is under its floor, the second is picked](docs/images/route.png)

### Messages

Two programs running one conversation would write over each other, so Hearth checks where a session is open before it sends.
If it is open in another app, your message waits for its next turn, or you press **Continue here** to move it to Hearth.

![Where a message goes](docs/images/message.png)

### The build queue

Two agents that build at the same moment slow each other down, or run out of memory. Put `hearth run --` in front of a
heavy command and it waits until there is room. The queue is called Anvil, and it learns what each command needs.

```powershell
hearth run --name "Tests for the search page" -- cargo test
```

![The build queue: a big job waits, a small one fits beside another](docs/images/queue.png)

Anvil has a page of its own in Hearth. It shows what your PC lends, what runs, what waits and why, and about when each job
starts.

![Anvil's page: two jobs run, three wait, three finished today](docs/images/anvil.png)

### Claims, mail and worktrees

An agent can claim a part of a project before it edits there, leave a message for another agent, and work in its own
checkout.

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

### The tray, the terminal and the tools for agents

- **`hearth-tray`** keeps the build queue and your quota one click away.
- **`hearth`** is a terminal UI, and a command for everything above. Try `hearth status`, `hearth usage`, `hearth anvil`
  and `hearth doctor`.
- **`hearth-mcp`** gives agents the same things as tools: show their plan, see each other, claim,
  queue, pick a route, send mail.

## What works where

| | Windows 10 and 11 | macOS, Linux |
|---|---|---|
| `hearth`, `hearth-mcp` | used daily | meant to build, not tested regularly |
| `hearth-desktop`, `hearth-tray` | used daily | not yet |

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
Its own data stays in `~/.hearth`, and it never reads or copies your agents' sign-in tokens.

It reaches the network only for these:

- **The agents' own programs** (`claude`, `agy`, `opencode`): your messages, what is left of a plan, and which models there are.
- **The API providers you set up:** the conversations you have with them, and their list of models.
- **GitHub**, through your own `gh`: the pull request of a session's branch and its checks.
- **[Lore](https://lore.kolosus.dev)**, if you have set it up: whether its server answers.
- **Your other PCs running Hearth**, if you pair them. This is off until you turn it on, and it needs a tunnel program on
  each of those PCs until Hearth encrypts the connection itself.

## Working on Hearth

It is written in Rust. The desktop app draws with [Hyperpane](https://github.com/xKolosus/hyperpane), a UI library expected
in a folder beside this one.

| Folder | What is in it |
|---|---|
| `crates/hearth-core` | all the logic; the programs are thin |
| `crates/hearth-desktop`, `hearth-tray`, `hearth-tui`, `hearth-mcp` | the four programs |
| `crates/hearth-icon` | the icon |
| `docs/images/make` | the scripts behind the pictures on this page |

More to read: [how it works](docs/how-it-works.md), the [design system](docs/design-system.md), and what is planned for
[remote access and mobile](docs/remote-mobile.md).

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer.

Hearth is an independent project. It is not affiliated with Anthropic, Google or any other provider; their names and marks
belong to them.
