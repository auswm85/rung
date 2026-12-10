---
name: rung
description: Manage stacked branches and pull requests with the rung CLI. Use in any git repository that contains a .git/rung/ directory, or when the user mentions rung, stacked PRs, or stacked branches. Covers creating stacked branches, committing, submitting PRs/MRs, syncing after parent changes or merges, resolving sync conflicts, and merging, all without interactive prompts.
---

# rung

rung manages a stack of dependent branches and their pull requests (GitHub) or
merge requests (GitLab). It records branch relationships in `.git/rung/stack.json`.
Raw `git checkout -b`, `git rebase`, `git push --force`, or `gh pr create` on stack
branches bypass that record and leave the stack out of sync, so use rung commands
for branch and PR operations.

## When to use it

- `.git/rung/` exists in the repository: use rung for creating branches, rebasing,
  pushing, and opening or merging PRs.
- `.git/rung/` does not exist: only run `rung init` if the user asks to start using rung.

## Rules

1. **Never trigger an interactive prompt.** A prompt waits for input you cannot
   give, and the command hangs. Always pass the flags in the table below.
2. **Read state as JSON.** Use `rung status --json`, not the text tree.
3. **Don't rewrite stack branches by hand.** No `git rebase`, `git reset --hard`, or
   force-push on branches in the stack. Use `rung sync`, `rung restack`, or `rung undo`.
   The one exception is the absorb recipe in the command reference.
4. **Check results.** A non-zero exit means the command failed or paused; read
   stderr before running anything else. `rung sync` is the exception: it exits 0
   even when it pauses on a conflict, so run it with `--json` and check `status`
   (see Conflicts).
5. When state looks wrong, run `rung doctor --json` before trying to fix anything.

## Core workflow

```bash
rung status --json                        # where am I, what's in the stack
rung create -m "feat: add user model"     # new branch on top of the current one, with a commit
# ...edit files...
rung submit -m "feat: validate email"     # commit pending changes, push all stack branches, create/update PRs
rung sync --json                          # after a parent moved or a PR merged: rebase the stack and push
rung merge                                # merge the current branch's PR, delete it, check out the parent
```

- `rung create <name>` creates a branch without committing. `rung create -m "<msg>"`
  derives the branch name from the message and commits:
  - if anything is staged, only the staged changes;
  - otherwise, if a tracked file changed, every change, new files included;
  - if the only changes are untracked new files, nothing (the branch has no commit).

  To control what goes in, `git add` exactly those files first.
- `rung submit -m "<msg>"` and `rung submit --amend` run `git add -A` whenever
  anything is staged or a tracked file changed, so they also commit unrelated
  untracked files; with only untracked files they commit nothing. To commit
  selected files, `git add <files> && git commit -m "<msg>"` first, then run plain
  `rung submit`.
- `rung submit --draft` opens PRs as drafts. `rung submit --dry-run` previews.
- `rung submit --amend` rewrites the last commit. If that commit was already
  pushed, the push is rejected; see the command reference for `--force`.
- Move between branches with `rung nxt` (child), `rung prv` (parent), or
  `git checkout <branch>`.

## Avoiding prompts

| Command        | Prompt it can show                  | How to avoid it                                                                                        |
| -------------- | ----------------------------------- | ------------------------------------------------------------------------------------------------------ |
| `rung submit`  | what to do with uncommitted changes | `rung submit -m "<msg>"` or `rung submit --amend` (or commit first)                                    |
| `rung adopt`   | parent branch picker                | `rung adopt <branch> --parent <parent>`                                                                |
| `rung restack` | new parent picker                   | `rung restack --onto <parent>`                                                                         |
| `rung fold`    | branch picker and confirmation      | `rung fold --into-parent --json`, `rung fold --include-children --json`, or `rung fold <a> <b> --json` |
| `rung move`    | branch picker                       | never use it; use `rung nxt`, `rung prv`, or `git checkout`                                            |
| `rung split`   | commit picker and name prompts      | never use it; there is no non-interactive mode. Ask the user to run it.                                |

## Conflicts

When a rebase hits a conflict, `rung sync` pauses with the conflicting branch
checked out, but still exits 0. With `--json` it prints `"status": "conflict"`
plus `conflict_branch` and `conflict_files`; other values are `complete`,
`already_synced`, and `aborted`.

1. `git status` to list unmerged files; edit them and remove all conflict markers.
2. `git add <files>`
3. `rung sync --continue --json`. If `status` is `conflict` again with
   `conflict_files`, the next branch conflicted: repeat from step 1. If it is
   `conflict` with no `conflict_files`, the rebase failed for another reason:
   stop, read stderr and `git status`, and tell the user.
4. To give up instead: `rung sync --abort`. After a completed sync, `rung undo`
   restores every branch to its pre-sync state.

Running `rung sync` again while it is paused fails with "Sync already in
progress"; to check for a paused sync later, use `rung doctor --json`.

Predict conflicts without changing anything: `rung sync --check`.
`rung restack` pauses the same way; finish it with `rung restack --continue` or
`rung restack --abort`.

## More

See [references/commands.md](references/commands.md) for every command, flag,
and the JSON output shape.
