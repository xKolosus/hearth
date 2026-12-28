# Setting up Hearth

About ten minutes, on Windows. An agent can do it for you: see [setup-agent.md](setup-agent.md).

If the [releases](https://github.com/xKolosus/hearth/releases) have an installer, download `hearth-setup-<version>.exe`, run it and
go on with [step 2](#2-check-it). It needs no administrator. An installer that is not signed makes Windows warn you: compare its
sum with the one in `SHA256SUMS.txt` before you go on (`Get-FileHash hearth-setup-<version>.exe`). Otherwise build it yourself.

## What you need

- To build it: [Rust](https://rustup.rs) (the current stable) with the C++ build tools it asks for, and Git.
- At least one of [Claude Code](https://code.claude.com/docs) (`claude`) or Google Antigravity (`agy`), signed in.

## 1. Build it

```powershell
git clone https://github.com/xKolosus/hearth
cd hearth
cargo build --release --locked --workspace
```

Cargo fetches the UI library, Hyperpane, by itself, at the commit Hearth was tested with. After you update Hearth, only the last
line is needed. The [phone app](remote-mobile.md#building-the-app) is built on its own.

This makes `hearth`, `hearth-desktop`, `hearth-tray` and `hearth-mcp` in `target\release`. Put them together in a folder
that stays, for example `%LOCALAPPDATA%\Programs\Hearth`, and add it to your `PATH`.

## 2. Check it

```powershell
hearth doctor
```

It says which agents it found and what is missing. It costs no tokens and changes nothing. If your projects are not found,
name the folders they are in:

```powershell
setx HEARTH_CODE_ROOTS "C:\code"
```

## 3. Open it

Start `hearth-desktop`. The first time, it shows which assistants are there and signed in, and takes API keys if you use any.
It can also install Claude Code or Antigravity with its maker's own installer. Then it lists the projects it found, all ticked:
untick any you don't want to see, then **Open Hearth**. It only hides them, and **Settings** or a right click on a project
changes it later.

Your sessions are on the left, the conversation is in the middle, and the panel on the right shows the session's team, tokens
and files. The tray icon starts with it and keeps the build queue and quota one click
away. Close the window and the icon stays; **Quit Hearth** in its menu (right-click) closes both. The build queue keeps
going either way, and an answer that is still coming can too.

## 4. Let your agents hear from Hearth (recommended)

A session that is open in another app reads messages from Hearth through a hook. Add these to `~/.claude/settings.json`,
beside any hooks you already have:

```json
{
  "hooks": {
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "hearth inbox --hook=context", "timeout": 10 }] }],
    "PostToolUse": [{ "hooks": [{ "type": "command", "command": "hearth inbox --hook=tool", "timeout": 10 }] }],
    "Stop": [{ "hooks": [{ "type": "command", "command": "hearth inbox --hook=stop", "timeout": 10 }] }]
  }
}
```

For Antigravity, in `~/.gemini/config/hooks.json`:

```json
{
  "hearth-inbox": {
    "PreInvocation": [{ "type": "command", "command": "hearth inbox --hook=agy-pre", "timeout": 5 }],
    "Stop": [{ "type": "command", "command": "hearth inbox --hook=agy-stop", "timeout": 5 }]
  }
}
```

For OpenCode, copy `integrations/opencode/hearth-inbox.js` into `~/.config/opencode/plugins/`. It hands a session its
messages after the next tool it uses.

Sessions with OpenRouter, Mistral, Groq, Google AI Studio, Vercel and any platform you add run inside Hearth and need nothing: their messages go with the
next prompt you send them.

Open sessions pick the change up when they are started again.

## 5. Give your agents Hearth's tools (optional)

```powershell
claude mcp add --scope user hearth -- hearth-mcp
agy mcp add hearth hearth-mcp
```

For OpenCode, in `~/.config/opencode/opencode.json`:

```json
{
  "mcp": {
    "hearth": { "type": "local", "command": ["hearth-mcp"], "enabled": true }
  }
}
```

They can then show you the steps of their work, see each other, claim files, wait for a build slot and send messages. **Settings**,
**Agent Tools** says what is connected.

Three short [skills](../skills/README.md) teach them when to use all that. Copy their folders into `~/.claude/skills` for Claude
Code, and into `~/.agents/skills` for Antigravity, OpenCode and Codex.

## Which model does which work (optional)

In **Settings**, **Who Does What** lists the models for each kind of work, best first. An agent that hands work to another asks
Hearth, and gets the first one with room left on its plan. **Usage Limits** says how much of each plan stays free for you.

## Add another platform (optional)

Any service with an OpenAI-compatible address works: a cloud platform such as NaN, or a server on this PC such as Ollama
or LM Studio. Open **Settings**, **API Keys**, find **Other Platforms**, and give it a name, its address up to `/v1` and its key.
Hearth asks it for its models at once and tells you whether it answered.

The address must start with `https`, except for a server on this PC, which needs no key.

## Where your API keys are

Hearth tests a key you give it, then keeps it in Windows Credential Manager, which encrypts it for your account. It is
never shown again and never written to `config.json`. **Settings**, **API Keys** changes or removes it.

You can also keep keys as files in a folder of your choice and tell Hearth where it is: `groq.env`, or `groq.txt` with
only the key in it. Those files are plain text, so anyone who can open the folder can read them. **Copy to Windows** on
the setup page (**Settings**, **Assistants**, **Guided Setup**) tests each one and copies it into Credential Manager; the files stay until you delete them.

Either way, a program that runs as you, an agent included, could ask for the keys too: set a spending limit on each one
at its provider.

## Your first ten minutes

- Pick a session and write to it. If it is open in another app, your message waits for its next step there; **Continue here**
  ends it there and runs it from Hearth.
- The mode in the composer decides what a run may do. With **Ask me** both Claude and Antigravity stop and ask you on a card
  before writing or running commands. **Auto** lets the agent's own safety check decide. **Plan first** only looks and proposes.
  You can change it while Claude works: it counts at once, and *Auto* also says yes to what is waiting. Antigravity takes it from
  your next message. In **Settings**, *Never ask* lets every session of that assistant do anything without asking.
- Run heavy commands through the queue so two agents never build at once: `hearth run -- cargo test`.
  Add `--name "Tests for the search page"` and the queue shows that instead of the command.
  It exits with the command's own code, and `hearth anvil` shows a job that failed or could not start as FAILED.
- `hearth status`, `hearth usage` and `hearth anvil` show the same things in a terminal.
- Right-click a project and pick **Project & Worktrees…** to see its files, what changed, and the copies agents work in.
- Want to hear of a newer Hearth? Turn on **Check for Updates** in **Settings**, **About**. It asks GitHub once a day and is off
  until you do.
- See it all from your phone: [remote-mobile.md](remote-mobile.md).

## When something is off

| You see | Try |
|---|---|
| No sessions | `hearth doctor`; start one with `claude` or `agy` first |
| A project missing from the lists | **Settings**, **Projects**, *Choose…*: it may be unticked |
| The build cannot fetch Hyperpane | check that `git ls-remote https://github.com/xKolosus/hyperpane.git` answers; behind a proxy, set `CARGO_NET_GIT_FETCH_WITH_CLI=true` |
| The build warns that Hyperpane comes from `hyperpane-local.toml` | delete `.cargo/hyperpane-local.toml`, unless you put it there to work on Hyperpane |
| A session listed under the wrong project | set `HEARTH_CODE_ROOTS` to the folders your projects are in |
| "Rate / quota limit reached" | the plan is used up; the popover in the titlebar says when it is back |
| Claude's quota shown with a "~" | an estimate from your own use; see `hearth quota --help` for a real reading |

## Removing it

Take the hooks and the MCP entries out again (`claude mcp remove hearth`, `agy mcp remove hearth`), then delete the program
folder and `~/.hearth`. Remove your keys on the **API Keys** page before that, or later in Windows' Credential Manager. Your agents' own conversations are not touched.
