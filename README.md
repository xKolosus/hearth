<p align="center">
  <img src="docs/brand/hearth-banner.svg" alt="Hearth" width="100%">
</p>

# Hearth

**One calm place for your coding agents.** Hearth shows every Claude Code and Google Antigravity session on your machine in
one light native window, lets you write to them, and keeps several of them from getting in each other's way.

> Early days: Hearth is used daily on one Windows machine by the person who builds it. Expect rough edges, and tell us
> about them.

## What it does

- **See everything.** Every session, live: who is working, on what, for how long, with how many tokens. Reading costs no
  tokens: Hearth reads the files the agents already write.
- **Write to any of them.** Start and continue sessions from Hearth. A session open in another app gets your message in its
  inbox, or press **Continue here** to run it from Hearth.
- **Know what you have left.** Each plan's 5-hour and weekly quota, and a route picker that says which model on which
  account should do a job now.
- **Run several agents safely.** One queue for heavy builds and tests (Anvil), claims on parts of a repository, a worktree
  per task, and mail between agents.
- **Delegate with limits.** Reviews and fixes handed to Antigravity run boxed: no shell, files only in their own
  throwaway worktree, checked afterwards. See [what the box does and does not do](docs/agy-boxed-runs.md).

It comes as a desktop app, a tray icon, a terminal UI and CLI (`hearth`), and an MCP server agents can use (`hearth-mcp`).

## Get started

- **For people:** [docs/setup.md](docs/setup.md), about ten minutes.
- **For an agent to do it for you:** give it [docs/setup-agent.md](docs/setup-agent.md). It asks before it changes any settings.

## Platforms

| | Windows 10 and 11 | macOS, Linux |
|---|---|---|
| `hearth` (CLI and terminal UI), `hearth-mcp` | used daily | meant to build, not tested regularly |
| `hearth-desktop`, `hearth-tray` | used daily | not yet |

The desktop app is built on [Hyperpane](https://github.com/xKolosus/hyperpane), a UI library expected in a folder beside
this one.

## Providers

| | Sees sessions | Sends | Quota |
|---|---|---|---|
| Claude Code | yes | yes | from its status line, or reported by a session |
| Antigravity (`agy`) | yes | yes | yes |
| OpenCode | yes | yes | no |
| OpenRouter, Mistral, Groq, Google AI Studio | those started in Hearth | yes, with your API key | no |

## Privacy

Everything stays on your machine. Hearth has no account, no server and no telemetry. It reads your agents' transcripts,
keeps its own data in `~/.hearth`, and talks to the network only through the agents' own programs and the API providers
you set up. It never reads or copies their sign-in tokens.

## Docs

- [How it works](docs/how-it-works.md), with diagrams
- [Boxed Antigravity runs](docs/agy-boxed-runs.md)
- [Design system](docs/design-system.md)
- [Remote access and mobile](docs/remote-mobile.md): what is planned

## Licence

MIT or Apache-2.0, whichever you prefer.

Hearth is an independent project. It is not affiliated with Anthropic, Google or any other provider; their names and marks
belong to them.
