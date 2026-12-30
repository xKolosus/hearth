---
name: hearth-see-a-local-page
description: Opens, reads, drives and screenshots a local dev-server page inside Hearth's window (`hearth page`). Use when you want to verify a web app, mobile web layout or PWA running on localhost while the person watches.
---

`hearth page` talks to the open Hearth window. Only plain `http://` loopback addresses work (`localhost`, `127.0.0.1`, `[::1]`, never Hearth's own ports). Internet websites in Hearth's `Pages` tab (`OnlinePage`) stay human-only.

## Commands

```
hearth page open http://localhost:3000 --label app          # add --mobile for phone/PWA or --size WxH
hearth page list [--all] [--json]
hearth page snap <tab>                                      # returns text and @eN refs
hearth page act <tab> click @e3                             # also: fill, type, press, scroll, wait
hearth page act <tab> wait text:Saved --ms 5000             # or @eN, CSS selector, gone:<sel>, ms:<N>
hearth page viewport <tab> --mobile                         # or --desktop, --size WxH
hearth page shot <tab> [--out path.png]                     # saves PNG + newest console errors
hearth page console <tab> [--clear]                         # console logs + blocked external hosts
hearth page close <tab>
```

## Rules

- Pass `--session <id>` if your harness does not set `HEARTH_SESSION_ID` or `CLAUDE_CODE_SESSION_ID` (subagents should always pass it). Never pass `person`.
- Re-run `hearth page snap <tab>` after navigation or DOM changes: `@eN` refs go stale on a new page.
- Reuse `--label <name>` when reopening the same app so tabs do not pile up.
- `--out` copies the screenshot from Hearth's shots folder and refuses to overwrite an existing file.
- External requests (fonts, CDNs, APIs outside loopback) are blocked and listed in `snap`, `shot` and `console`.
- Opening a tab never steals focus from the person's active tab or composer.
