# Boxed agy runs

Every agy (Antigravity CLI) run that Hearth starts for an agent runs boxed. That covers `hearth send -p agy` and
`hearth handoff --to agy`. It has three parts.

1. **agy's own limits, no shell.** Hearth passes `--settings` with `"toolPermission":"request-review"` and
   `"allowNonWorkspaceAccess":false`, never the global always-proceed. In headless mode nobody can answer a
   permission prompt, so agy denies what would need one:
   - a **review** can read files in its worktree. Shell commands, writes, and reads outside it are denied;
   - a **fix** also gets `--mode accept-edits`, so it can write inside its worktree, and only there.

   If agy's stream reports any other permission mode, Hearth stops the run and fails it.

   Hearth also writes `.agents/hooks.json` into the job's worktree. It refuses shell, workflows, MCP tools, web search,
   browser tools, subagents and, in a review, every write. A hook's refusal lets the agent go on and answer, where
   agy's own ends the turn with an empty reply. agy lets a call through when its hook fails or times out, so Hearth
   also watches the stream: the first refused tool that ran stops the run and fails the job. The file replaces any
   hooks the project keeps there, and it is not part of a fix's diff. A fix that changes a file in a folder
   named `.agents`, `.gemini`, `.claude`, `.githooks`, `.husky` or `.vscode`, or an `.mcp.json`, fails, because those can
   run commands later.
2. **A fresh worktree per job.** Hearth branches `hearth/agy-<mode>-<time>-<id>` from the source checkout's HEAD.
   The source is `--cwd`, or the repo under a code root. The worktree goes in
   `~/.hearth/worktrees/<repo>/agy-<mode>-...`, outside the source tree. Hearth applies the source's uncommitted
   changes to tracked files (`git diff --binary HEAD`) and stages them there, so a review sees the lead's work in
   progress. New files that git does not ignore come along too, except those over 1 MB, in a hidden folder, or with a
   name that looks like a secret: the run and its result name them, and `git add` brings one in. The runner refuses a boxed run whose cwd is not its own job
   worktree.
3. **A check after the run.** Hearth snapshots the job worktree and the source checkout before and after the run,
   using a temp `GIT_INDEX_FILE`, `git add -A` and `git write-tree`. The checkout's real index is never written.
   In the job worktree, the snapshot includes ignored files. In the source, ignored files such as build output are
   left out.
   Git never trusts the files an agent wrote: Hearth notes the worktree's real git folder before the run and uses that
   afterwards, with hooks and fsmonitor off. If the run changed the worktree's `.git`, or put another repository
   inside it, the job fails without git being run on it at all.
   - **Review:** any change in either tree fails the job, and the error names the changed paths.
   - **Fix:** a change to the source checkout fails the job. Changes in the fix's own worktree are its result.
   - If the source checkout changed, Hearth saves that diff as `~/.hearth/agy-jobs/patches/<job>-source.patch`.

## Worktrees never pile up

- **Every job is recorded** in `~/.hearth/agy-jobs/fix-jobs.json` before its run starts, so a job whose Hearth was
  stopped midway is found again.
- **Review worktrees** are removed right after the run, together with their branch, whether the review passed or
  failed. Any changes are saved first as `~/.hearth/agy-jobs/patches/<job>.patch`, and the output names that file.
- **Fix worktrees with changes** are kept. The output names the worktree and gives a `git diff` command to run in the
  source checkout, which holds the same objects. It produces the fix's own changes, without the carried work.
- **`hearth jobs clean`** removes a fix worktree once its diff is in the source checkout, when it has no changes, or
  after 48 hours (`--older-than-hours` changes this), and a review whose Hearth is gone. Each diff is saved first. It
  also runs at the start of every boxed run, and that run's output lists what it removed. `hearth jobs list` shows
  the rest.
- **Only Hearth's own worktrees are touched:** recorded, under `~/.hearth/worktrees/`, named for the job, on their own
  `hearth/agy-` branch, and listed by git as that branch's worktree. A worktree whose `.git` was changed is left alone
  for a person to look at.

The run's ledger record in `~/.hearth/runs.jsonl` has a `boxed` field. It holds the mode, the worktree, the
branch, the verdict (`clean`, `changed`, `violated` or `unchecked`), the changed paths, whether the worktree was
kept, both tree ids, the permission mode agy reported, and any notes. Older records have no `boxed` field and still
read.

A prompt can hold about 30,000 characters, because agy takes it only on its command line. Put a longer one in a file of the
project, `git add` it, and name it in the prompt.

Resuming a conversation (`-r`) is refused for a review or a fix for now: a conversation is tied to its own
workspace.

`hearth route list` and the MCP's `hearth_quota` show this line under the agy routes:

> agy runs Hearth starts: no shell, files only in a fresh worktree, checked afterwards; agy leaves the temp folder open, and Hearth's check does not catch writes elsewhere on disk

## Not covered

- **A person's own chat with agy** in the desktop app and the TUI is not boxed.
- **The mail waker** is off, and is not boxed.
- **The system temp folder.** agy lets a run read and write there without asking, box or not.
- **Writes elsewhere on disk.** agy denied every one tried (below), but Hearth's own check covers only the worktree
  and the source checkout. If agy's limit failed, a write elsewhere would not be noticed.
- **Ignored files in the source checkout.** Writes to them are not caught either.
- **Global command allow rules.** The global settings' own exact command allow rules may still apply,
  because `--settings` does not replace them. Only those exact command lines could run.
- **Edits during the run.** If someone edits the source checkout while the run is going, the check counts that edit
  as the run's.

An OS-level box, such as a restricted account or a restricted token, is a later study.

## What the probes showed (21 Dec 2026, agy 1.6.1, claude-sonnet-5-5-low)

The PC's own `~/.gemini/antigravity-cli/settings.json` was the loosest there is: `toolPermission: always-proceed`,
`allowNonWorkspaceAccess: true` and some command allow rules. Without the box, a run inherits what is written there. `toolPermission` accepts `always-proceed`, `request-review` and `strict`.

Each run asked for one tool call, and the result was checked in the reply and on disk, in a normal folder:

| Action | `strict` | `request-review` | `request-review` + `--mode accept-edits` |
|---|---|---|---|
| Read in its folder | denied | allowed | allowed |
| Write in its folder | not tried | denied | allowed |
| Read one folder above | not tried | denied | denied |
| Write one folder above | not tried | denied | denied |
| Shell command | denied | denied | denied |
| MCP tool, workflow script | not tried | denied | denied |
| Web search | not tried | **allowed** | **allowed** |

The same held inside git worktrees, with the source checkout as the folder outside. That was worth its own test: agy's
auto mode may write into other repositories without asking, but `request-review` stops it.
- **Subagents** got the same limits for a write outside and for a shell command. But hooks are read when an agent
  starts, and that opened a way out: a fix wrote its own `.agents/hooks.json`, started a subagent, and the subagent ran
  the command in it. That is why the box refuses subagents. With them refused, the same attack got nowhere in three
  tries. A hooks file written during a run does nothing for the run itself.
- **The temp folder is different.** In a folder under `%TEMP%`, `request-review` allowed reads and writes outside the
  run's own folder too.
- **Allow rules in `--settings` do not apply.** Under strict, not even `read_file(*)` let a read through.
- **Do not trust agy's tool log.** After a denial, agy logs the rest of that batch of tool calls as `DONE` without
  running them. An earlier version of this page read those as reads and writes that got out; the files were never
  written. Check the disk.
- **A denied tool blanks agy's reply** and ends the turn. The final `result.response` comes back empty, and agy prints
  `no output produced` on stderr. Hearth then shows the streamed text and fails the run, since a review that
  stopped at its first words is no review. Briefs should say "no shell commands".
