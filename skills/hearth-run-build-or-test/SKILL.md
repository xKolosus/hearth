---
name: hearth-run-build-or-test
description: Runs a build, test suite, benchmark or scan through Hearth's queue and waits for it without spending tokens. Use before any command that compiles, tests or loads this PC for more than a few seconds.
---

Other agents build on this PC too. `hearth run` waits for room, runs the command and exits with its code.

## Short job (under two minutes)

```
hearth run -k test --name "Tests for the search page" --max-minutes 5 -- <command>
```

- `-k`: `build`, `test`, `bench`, `scan` or `other`. A timed benchmark also gets `--exclusive`.
- `--name`: what it is for, in words. The person sees it in the queue.
- `--max-minutes`: past it, the job and all it started are ended, with exit 124.
- Not Claude Code? Add `-p agy` or `-p opencode`, so that the queue shows whose job it is.

## Long job

1. Start the same command in the background, with its output in a file:
   `hearth run … -- <command> > job.log 2>&1`
2. Your shell tells you when a background command ends? Then go on with other work, or end your turn. Nothing to wait for.
3. Otherwise take the slot number from the first lines of `job.log` and wait for it: `hearth wait 10m --slot <N>`, or
   the tool `hearth_wait` with `slot`. A message ends the wait early: answer only if it asks something, then wait again.
4. Read only what you need: the exit code, then the last lines or the failures.

## Keep it cheap

- Test what you changed (one package, one module). The whole set runs once, at the end.
- Never `sleep`, never look again and again, never print a whole log.
- Do not pipe the job into `tail` or `grep`: the pipe hides its exit code.
- It waits long? `hearth anvil` says why. Do not start it a second time and do not run it outside the queue.
- It failed with nothing in the log about your code? Look for `Stopped at its cap` (time) or `Cancelled slot`, before you
  change any code.
