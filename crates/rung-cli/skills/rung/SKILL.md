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
4. **Check exit codes.** Non-zero means the command failed or paused; read stderr
   before running anything else.
5. When state looks wrong, run `rung doctor --json` before trying to fix anything.

## Core workflow

```bash
rung status --json                        # where am I, what's in the stack
rung create -m "feat: add user model"     # new branch on top of the current one, with a commit
# ...edit files...
rung submit -m "feat: validate email"     # commit pending changes, push all stack branches, create/update PRs
rung sync                                 # after a parent moved or a PR merged: rebase the stack and push
rung merge                                # merge the current branch's PR, delete it, check out the parent
```

- `rung create <name>` creates a branch without committing. `rung create -m "<msg>"`
  derives the branch name from the message and commits: only the staged changes if
  anything is staged, otherwise every change in the working tree.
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

`rung sync` exits with code 1 when a rebase hits a conflict and pauses with the
conflicting branch checked out.

1. `git status` to list unmerged files; edit them and remove all conflict markers.
2. `git add <files>`
3. `rung sync --continue` (repeat if another branch conflicts).
4. To give up instead: `rung sync --abort`. After a completed sync, `rung undo`
   restores every branch to its pre-sync state.

Predict conflicts without changing anything: `rung sync --check`.
`rung restack` pauses the same way; finish it with `rung restack --continue` or
`rung restack --abort`.

## More

See [references/commands.md](references/commands.md) for every command, flag,
and the JSON output shape.
