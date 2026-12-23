# How Hearth works

## The parts

![The parts of Hearth and how they talk to each other](images/parts.png)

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
over each other, so Hearth checks first. **Continue here** waits for a turn that is still going.

![Where a message goes](images/message.png)

A Claude turn that the desktop app started can stop and ask: leave to run a command or change a file, a plan to approve, or a
question. The turn waits, and goes on with your answer. *Allow for this turn* ends with the turn and is saved nowhere. A question
in a session that another app runs is shown, but only that app can take the answer. Antigravity's turns, and those an agent or
the terminal starts, have nobody to ask: in *Default* mode what would need leave is refused. In *Auto* the agent's own safety
check decides, and *Plan* changes nothing.

## The build queue (Anvil)

![The build queue: a big job waits, a small one fits beside another](images/queue.png)

Anvil learns what each command needs from the last times it ran, and starts a job only when the cores and memory are there.
In Hearth, Anvil's page (`Ctrl+8`) shows what runs, what waits and why, and when each job may start. That time is worked
out by running the same rules ahead on a copy of the queue, with how long each job took before: a job that was never
measured has no time.

With backfill on (a setting, off at first), a short job may pass a big one that is waiting, if it will not delay it.

## Picking a route

A *role* (review, hard fix, easy fix, docs) has a list of model and account pairs. `hearth route pick --role deep` takes the
first one that is signed in and has more quota left than its floor, and says why it passed over the others. An old or
nearly spent reading counts as uncertain, and an account with a checked quota goes first.

![Picking a route: the first is under its floor, the second is picked](images/route.png)

## A boxed run

![A boxed run](images/boxed-run.png)

A fix is started with `hearth send -p agy --mode fix`. Its worktree is removed once you have taken its changes, or after
48 hours. A review works the same way and may change nothing at all.

These are limits, not a sandbox: the system's temp folder stays open, and a write elsewhere on the disk would not be
noticed. The details, and how they were tested, are in [agy-boxed-runs.md](agy-boxed-runs.md).

## What is stored where

| Where | What |
|---|---|
| `~/.hearth/config.json` | settings, roles and routes |
| `~/.hearth/hearth.db` | the queue, mail, worktrees, choices per session |
| `~/.hearth/runs.jsonl` | the runs Hearth started: when, which model, tokens, the first 400 characters of the reply |
| `~/.hearth/worktrees/` | worktrees Hearth made |
| the agents' own folders | conversations: read, never written |

API keys stay in the files you keep them in. Hearth reads a key when it calls that provider, and never shows or copies it.
