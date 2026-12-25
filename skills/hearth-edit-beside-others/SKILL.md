---
name: hearth-edit-beside-others
description: Keeps two agents from editing the same files, with Hearth's claims and worktrees. Use before the first edit in a checkout where other agents may be at work, and when a claim overlaps yours.
---

1. **Look:** `hearth agents` shows who is busy; the tool `hearth_claims` with the repo shows what is claimed.
2. **Same checkout, other files:** claim what you will edit, as narrow as it goes: a folder or a file, not `*`.
   - Tool `hearth_claim`, with your `session_id`. Keep the id it returns (`clm-…`): only that ends the claim.
   - Or `hearth claim <repo> <path> -p <claude|agy|opencode> -m "<why>"`. Without `-p` it counts as Antigravity's.
3. **Same files, or a change over many of them:** take a checkout of your own instead.
   `hearth worktree new "<task>"` makes the branch `hearth/<task>` and prints its folder. Work and commit there. A project that
   needs another folder beside it may not build from there: check before you edit.
4. **Someone has it already?** The command refuses; the tool only warns, and then your claim is in the list too: end it.
   Ask the other session (`hearth msg`), take other work meanwhile, or tell the person. Do not edit "just a little".
5. **Done:** end your claims as soon as the edits are committed. `hearth_unclaim` with the id, or
   `hearth claim <repo> <path> --release`. The command ends every claim on exactly that path, whoever made it: use it only
   for a path you claimed.

A claim is a note to others, not a lock: nothing stops an edit. Changes in the checkout that are not yours belong to someone:
never revert, stash or commit them.
