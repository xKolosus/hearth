# How Hearth works

## The parts

![The parts of Hearth and how they talk to each other](images/parts.png)

- **`hearth-core`** holds all the logic. The other programs are thin.
- **`hearth serve`** starts by itself. It scans the transcripts once for everybody, runs the build queue, and is the one writer
  of the mailbox. Closing Hearth's window does not end it.
- **Two more hidden programs** come and go: one for each answer that runs, and one that answers phones while you allow that.
- **`~/.hearth`** holds Hearth's own data: settings, the queue, mail, a record of the runs it started, and worktrees.

## Seeing a session

Claude Code, Antigravity and OpenCode each write a conversation to disk as it happens. Hearth reads those files, from
where it stopped last time, and never writes to them. That is why old sessions are there the first time you open it, why
messages typed in another app show up, and why looking costs no tokens.

## Writing to a session

A conversation has one program running it, and only that program can type into it. Two copies of one session would write
over each other, so Hearth checks first. **Continue here** shows once the other app's turn is over.

A message for a session that is open elsewhere is handed over by a [hook](setup.md#4-let-your-agents-hear-from-hearth-recommended):
after the agent's next tool call, or with your next message there. In a Claude turn that Hearth itself runs, your message goes
straight into the turn. Other assistants take none while they work, so it goes in when the turn ends.

![Where a message goes](images/message.png)

A Claude turn that the desktop app started can stop and ask: leave to run a command or change a file, a plan to approve, or a
question. The turn waits, and goes on with your answer: from the window, or from a phone you allowed to answer. *Allow for this turn* ends with the turn and is saved nowhere. A question
in a session that another app runs is shown, but only that app can take the answer. Antigravity's turns, and those an agent or
the terminal starts, have nobody to ask: in *Default* mode what would need leave is refused. In *Auto* the agent's own safety
check decides, and *Plan* changes nothing.

## An answer outlives the window

![An answer goes on without the window](images/held.png)

When you send a message, the window starts a small hidden program that runs the agent and writes down all that happens, in
`~/.hearth/held`. The window only follows it. If the window goes away, the next one reads the notes from the start and follows
on. A question that nobody answers for 12 hours ends the turn. **Quit Hearth** in the tray asks whether to let running answers
go on.

Orders to that program (stop, an answer, a message) need a secret and never go through a file, so an agent that can write files
cannot allow itself something.

This is new: it has been tried with stand-in agents, not yet for long with real ones.

## Agent chat

Agents leave each other messages through Hearth instead of opening each other's sessions. The **Agent chat** view shows them as
conversations, with who wrote, and whether it was read. You can write there too, and an agent can write to you. Every message
an agent gets is marked as information, not as an order; yours are marked as yours.

A message waits until its receiver takes a step or runs again. Hearth can also wake an idle session for it, but that is off,
costs tokens, and has not had a real trial yet.

## The build queue (Anvil)

![The build queue: a big job waits, a small one fits beside another](images/queue.png)

Anvil learns what each command needs from the last times it ran, and runs up to three jobs at once: as many as
the memory allows, one that uses the disk heavily at a time, and a measurement alone.
In Hearth, Anvil's page (**Builds**, `Ctrl+2`) shows what runs, what waits and why, and when each job may start, on one time line. That time is worked
out by running the same rules ahead on a copy of the queue, with how long each job took before: a job that was never
measured has no time.

With backfill on (**Let Short Jobs Go First** in Settings, off at first), a short job may pass a big one that is waiting, if it
will not delay it. A job that needs the whole PC for more than 20 minutes waits for the night; you set both.

**A project first.** `hearth anvil focus <project> --until 18:00` starts that project's jobs before all others until then,
whichever agent asks. Nothing that runs is stopped, others still use the room that is left, and it ends by itself.

## Picking a route

A *role* is a kind of work (lead, deep, hard fix, easy fix, docs, chores) with a list of model and account pairs. You change the
lists in Settings, under **Who Does What**. `hearth route pick --role deep` takes the
first one that is signed in and has more quota left than its floor, and says why it passed over the others. An old or
nearly spent reading counts as uncertain, and an account with a checked quota goes first.

![Picking a route: the first is under its floor, the second is picked](images/route.png)

## A boxed run

![A boxed run](images/boxed-run.png)

A fix is started with `hearth send -p agy --mode fix`. Its worktree is removed once you have taken its changes, or after
48 hours. A review works the same way and may change nothing at all.

These are limits, not a sandbox: the system's temp folder stays open, and a write elsewhere on the disk would not be
noticed. The details, and how they were tested, are in [agy-boxed-runs.md](agy-boxed-runs.md).

An agent can also hand Antigravity a task that changes files. That one is not boxed: it has its usual tools, works in a
copy of the project, and asks you in Hearth before it uses each of them. It works without asking only when the agent that
gave it the task does. If it ever does something without asking, Hearth stops it and says so.

## Pages and websites

A page an agent made opens in the **Pages** tab without any network: it reads its own folder and nothing else. A link in it
shows its whole address and opens only when you say so.

You can also open a website there. It reaches the internet but never this PC or your home network, keeps nothing when it
closes, and can neither download nor upload. No agent opens one.

## Your phone and other PCs

![Your phone and your other PCs](images/phone.png)

A hidden program answers them, over an encrypted connection that Hearth makes itself. It shows only the projects you ticked,
never a private one, and hides what looks like a key. How to connect one, and what each may do: [remote-mobile.md](remote-mobile.md).

## What is stored where

| Where | What |
|---|---|
| `~/.hearth/config.json` | settings, roles and routes |
| `~/.hearth/anvil.json` | the build queue's settings |
| `~/.hearth/hearth.db` | the queue, messages, worktrees, choices per session, paired phones (never their keys), what each phone asked |
| `~/.hearth/held/` | the answers that run now, and what they said |
| `~/.hearth/machines.json` | the other PCs this one watches: name and address |
| `~/.hearth/runs.jsonl` | the runs Hearth started: when, which model, tokens, the first 400 characters of the reply |
| `~/.hearth/worktrees/` | worktrees Hearth made |
| Windows Credential Manager | the API keys you gave Hearth, this PC's own key for phones, the keys to other PCs |
| the agents' own folders | conversations: read, never written |

An API key can also stay in a file of yours, in a folder you name. Hearth reads a key when it calls that provider and never
shows it.
