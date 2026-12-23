# Setting up Hearth

About ten minutes, on Windows. An agent can do it for you: see [setup-agent.md](setup-agent.md).

## What you need

- [Rust](https://rustup.rs) (stable) and Git.
- At least one of [Claude Code](https://code.claude.com/docs) (`claude`) or Google Antigravity (`agy`), signed in.

## 1. Build it

Hearth expects its UI library in a folder beside it:

```powershell
git clone https://github.com/xKolosus/hyperpane
git clone https://github.com/xKolosus/hearth
cd hearth
cargo build --release --workspace
```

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

Start `hearth-desktop`. The first time, it lists the projects it found, all ticked: untick any you don't want to see, then
**Open Hearth**. It only hides them, and **Settings** or a right click on a project changes it later. Your sessions are on the left, the conversation is in the middle, and the Inspector on the right
shows the session's team, tokens and files. The tray icon starts with it and keeps the build queue and quota one click
away. Close the window and the icon stays; **Quit Hearth** in its menu (right-click) closes both. The build queue keeps
going either way.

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

They can then show you the steps of their work, see each other, claim files, wait for a build slot and send mail.

## Add another platform (optional)

Any service with an OpenAI-compatible address works: a cloud platform such as NaN, or a server on this PC such as Ollama
or LM Studio. Open **Settings**, find **Other platforms**, and give it a name, its address up to `/v1` and its key.
Hearth asks it for its models at once and tells you whether it answered.

The address must start with `https`, except for a server on this PC, which needs no key.

## Where your API keys are

Hearth tests a key you give it, then keeps it in Windows Credential Manager, which encrypts it for your account. It is
never shown again and never written to `config.json`. In **Settings**, the setup page changes or removes it.

You can also keep keys as files in a folder of your choice and tell Hearth where it is: `groq.env`, or `groq.txt` with
only the key in it. Those files are plain text, so anyone who can open the folder can read them. **Copy to Windows** on
the setup page tests each one and copies it into Credential Manager; the files stay until you delete them.

Either way, a program that runs as you, an agent included, could ask for the keys too: set a spending limit on each one
at its provider.

## Your first ten minutes

- Pick a session and write to it. If it is open in another app, your message waits for its next turn; **Continue here**
  ends it there and runs it from Hearth.
- **Mode** in the composer decides what a run may do. In *Default* a Claude turn stops and
  asks you on a card; an Antigravity turn cannot ask, so there it is refused. *Auto* lets the agent's own safety check decide. *Plan* only looks and proposes.
- Run heavy commands through the queue so two agents never build at once: `hearth run -- cargo test`.
  Add `--name "Tests for the search page"` and the queue shows that instead of the command.
  It exits with the command's own code, and `hearth anvil` shows a job that failed or could not start as FAILED.
- `hearth status`, `hearth usage` and `hearth anvil` show the same things in a terminal.

## When something is off

| You see | Try |
|---|---|
| No sessions | `hearth doctor`; start one with `claude` or `agy` first |
| A project missing from the lists | **Settings**, *Choose Projects…*: it may be unticked |
| A session listed under the wrong project | set `HEARTH_CODE_ROOTS` to the folders your projects are in |
| "Rate / quota limit reached" | the plan is used up; the popover in the titlebar says when it is back |
| Claude's quota shown with a "~" | an estimate from your own use; see `hearth quota --help` for a real reading |

## Removing it

Take the hooks and the MCP entries out again (`claude mcp remove hearth`, `agy mcp remove hearth`), then delete the program
folder and `~/.hearth`. Your agents' own conversations are not touched.
