# How Hearth works

## The parts

```mermaid
flowchart LR
  subgraph You
    D[hearth-desktop]
    T[hearth-tray]
    C["hearth (CLI, terminal UI)"]
  end
  subgraph Agents
    CC[Claude Code]
    AG[Antigravity]
    OC[OpenCode]
  end
  M[hearth-mcp]
  S[hearth serve]
  H[("~/.hearth")]
  F[("Agents' own transcripts")]
  D & T & C --> S
  CC & AG -->|tools| M --> S
  CC & AG & OC --> F
  S -->|reads only| F
  S --> H
  D & C -->|starts runs| CC & AG & OC
```

- **`hearth-core`** holds all the logic. The other programs are thin.
- **`hearth serve`** starts by itself. It scans the transcripts once for everybody, runs the build queue, and is the one writer
  of the mailbox.
- **`~/.hearth`** holds Hearth's own data: settings, the queue, mail, a record of the runs it started, and worktrees.

## Seeing a session

Claude Code, Antigravity and OpenCode each write a conversation to disk as it happens. Hearth reads those files, from
where it stopped last time, and never writes to them. That is why old sessions are there the first time you open it, why
messages typed in another app show up, and why looking costs no tokens.

## Writing to a session

A conversation has one program running it, and only that program can type into it. Two copies of one session would write
over each other, so Hearth checks first.

```mermaid
flowchart TD
  A[You press Send] --> B{Is it open in another app?}
  B -->|No| C[Hearth runs the next turn. Your message is a normal one]
  B -->|Yes| D[Your message goes to the session's inbox]
  D --> E[The session's hook hands it over at its next turn]
  E --> F[Shown in Hearth as waiting, then read]
  B -->|You press Continue here| G{Is it working there?}
  G -->|Yes| H[Wait for its turn to end]
  G -->|No| I[Hearth ends it there] --> C
```

Turns that Hearth runs have nobody to answer a permission prompt. In *Default* mode what would need one is refused; in *Auto*
the agent's own safety check decides; *Plan* changes nothing.

## The build queue (Anvil)

```mermaid
sequenceDiagram
  participant A as Agent A
  participant B as Agent B
  participant Q as Anvil
  A->>Q: hearth run -- cargo test
  Q-->>A: slot, 4 cores
  B->>Q: hearth run -- cargo build
  Q-->>B: queued, first in line
  A->>Q: done
  Q-->>B: slot
```

Anvil learns what each command needs from the last times it ran, and starts a job only when the cores and memory are there.
A small job may pass a big one that is waiting, if it will not delay it.

## Picking a route

A *role* (review, hard fix, easy fix, docs) has a list of model and account pairs. `hearth route pick --role deep` takes the
first one that is signed in and has more quota left than its floor, and says why it passed over the others. An old or
nearly spent reading counts as uncertain, and an account with a checked quota goes first.

## A boxed run

```mermaid
flowchart LR
  A["hearth send -p agy --mode fix"] --> B[Fresh worktree from your checkout]
  B --> C[Antigravity: no shell, web, MCP or subagents. Files only in that worktree]
  C --> D{Hearth compares the files before and after}
  D -->|Only its own worktree changed| E[You get the diff to review]
  D -->|Anything else changed| F[The job fails and says what]
  E --> G[Worktree removed once its diff is taken, or after 48 hours]
```

A review works the same way and may change nothing at all. The limits, and how they were tested, are in
[agy-boxed-runs.md](agy-boxed-runs.md).

## What is stored where

| Where | What |
|---|---|
| `~/.hearth/config.json` | settings, roles and routes |
| `~/.hearth/hearth.db` | the queue, mail, worktrees, choices per session |
| `~/.hearth/runs.jsonl` | the runs Hearth started: when, which model, tokens, the first 400 characters of the reply |
| `~/.hearth/worktrees/` | worktrees Hearth made |
| the agents' own folders | conversations: read, never written |

API keys stay in the files you keep them in. Hearth reads a key when it calls that provider, and never shows or copies it.
