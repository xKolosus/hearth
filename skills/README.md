# Skills for agents that use Hearth

Five short instructions that an agent loads when it needs them. They are for the projects you work on with Hearth, with any
assistant that reads the [Agent Skills](https://agentskills.io) format: Claude Code, Antigravity, OpenCode, Codex.

| Skill | For | Always loaded | When used |
|---|---|---|---|
| [hearth-run-build-or-test](hearth-run-build-or-test/SKILL.md) | Builds and tests through the queue, waiting at no cost | ~56 | ~406 |
| [hearth-ask-another-agent](hearth-ask-another-agent/SKILL.md) | A question, a review or a hand-over, on the cheapest model that will do | ~65 | ~586 |
| [hearth-edit-beside-others](hearth-edit-beside-others/SKILL.md) | Claims and worktrees, so that two agents don't edit the same files | ~54 | ~349 |
| [hearth-see-a-local-page](hearth-see-a-local-page/SKILL.md) | Open, inspect, drive and screenshot a local dev-server page in Hearth's window | ~61 | ~410 |
| [hearth-use-phone](hearth-use-phone/SKILL.md) | An Android emulator or a phone by cable, one agent at a time | ~55 | ~563 |

Tokens, estimated as characters divided by four. *Always loaded* is the name and description, which most assistants show the
model at every turn. The names say the task too: some assistants list only those.

## Installing them

Hearth does not install them yet. By hand, copy the five folders:

| Assistant | For all your projects | For one project |
|---|---|---|
| Claude Code | `~/.claude/skills/` | `.claude/skills/` |
| Antigravity, OpenCode, Codex | `~/.agents/skills/` | `.agents/skills/` |

OpenCode reads both places and keeps one of each name. They need `hearth` on the `PATH`; some steps also have a tool of
`hearth-mcp`.

## Changing one

Keep the description to one or two sentences on what it does and when to use it, and the body under 40 lines. Leave out what
`hearth <command> --help` or a tool's own description says already. A skill that isn't used often enough to pay for its
description goes.
