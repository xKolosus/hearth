# Security

## Which version is looked after

Only the newest [release](https://github.com/xKolosus/hearth/releases), and the `main` branch. A fix comes as a new release; older ones
get none.

## Tell us in private

Found a way to do what Hearth should not allow? Please do not open an issue. On GitHub, open the repository's **Security** tab and press
**Report a vulnerability**. Only the maintainer sees it.

Say which version, what you did and what happened. Leave out real keys, tokens and conversations: made-up ones show it as well. Hearth
is made by one person, so an answer can take some days. You are named in the release's notes if you wish.

## What counts

- A phone or another PC that sees or does more than it was given: a project without a tick, an act by one that may only watch.
- Anyone on the network who gets an answer without a token, or reads what is sent.
- A key, token or password in a file, a log, an error or an answer.
- An agent that allows itself something in the person's place, or a boxed run that gets out of the limits below.
- A folder, a transcript or a web page that makes Hearth run a program just because it is shown.
- The installer changing or running something other than Hearth.

## What does not

- **A program that runs as you.** It can read your files, change Hearth's database and ask Windows for the keys, with or without Hearth.
- **An agent you allowed everything,** with *Never ask* or in its own settings.
- **Faults in Claude Code, Antigravity, OpenCode, Tailscale or a provider.** Tell their makers.
- Someone who holds your unlocked phone or sits at your unlocked PC.

## Boxed runs

Work handed to Antigravity runs in a copy of the project, without a shell, web access or other agents, and its files are compared
before and after. **It is a set of limits, not a sandbox:** the program still runs as you, and the system's temp folder stays open, for
example. Do not give it a project that you would not open yourself. [What the box does and does not do](docs/agy-boxed-runs.md) says it in
full.

## Is this app really ours?

Each release has a `SHA256SUMS.txt`. In PowerShell, `Get-FileHash <file>` shows the sum of what you downloaded. It tells a damaged download, not
one that somebody replaced together with the sums.

The phone app is signed with one key that never changes, and Android refuses an update signed with another. Before you install it the first
time, compare the fingerprint of its certificate:

```
apksigner verify --print-certs hearth-phone-<version>.apk
```

The line `certificate SHA-256 digest` must be the one below. It is written here once the first signed app is out; until then there is no app
of ours to compare, and an `.apk` that says it is Hearth's is not from us.

> Not published yet.

A certificate that says `CN=Hearth debug` or `CN=Android Debug` belongs to an app that somebody built to try it, never to a release.
