# rung command reference

Global flags work with every command: `--json` (machine-readable output where
supported) and `--quiet` / `-q` (errors and essential results only). They cannot
be combined.

## Stack setup

| Command | Purpose | Agent-relevant flags |
|---|---|---|
| `rung init` | Initialize rung in the repository (creates `.git/rung/`). | |
| `rung adopt [branch]` | Add an existing git branch to the stack. | `--parent <branch>` (required to avoid the picker), `--dry-run` |

## Branches and commits

| Command | Purpose | Agent-relevant flags |
|---|---|---|
| `rung create [name]` | Create a branch on top of the current branch. | `-m`/`--message <msg>` commits the staged changes, or stages everything when nothing is staged (but commits nothing when the only changes are untracked files); the name is derived from the message when omitted. `--dry-run` |
| `rung nxt` | Check out the child branch. | |
| `rung prv` | Check out the parent branch. | |
| `rung absorb` | Turn staged changes into fixup commits aimed at the commits that last touched those lines. | `--dry-run`, `--base <branch>` |
| `rung fold [branches...]` | Combine adjacent branches into one. | `--into-parent`, `--include-children`, `--json` (skips confirmation), `--dry-run`, `--abort` |
| `rung restack [branch]` | Move a branch onto a different parent. | `--onto <branch>` (required to avoid the picker), `--include-children`, `--dry-run`, `--continue`, `--abort`, `--force` |

Absorb into the current branch only, then apply the fixups without opening an
editor. Use this only on a branch with no children in the stack (no branch in
`rung status --json` lists it as `parent`): `rung sync` replays descendants with
a plain `git rebase`, which can conflict once a parent's commits are rewritten.

1. `rung absorb --base <parent-branch> --dry-run`. Continue only if it reports
   no hunks that "could not be absorbed" and a single target commit. Absorb
   commits the whole index into one fixup, so an unmapped hunk would be folded
   into the wrong commit. Otherwise unstage those hunks, or commit normally.
2. `rung absorb --base <parent-branch>`
3. `GIT_SEQUENCE_EDITOR=: git rebase -i --autosquash <parent-branch>`
4. If the branch was already pushed, `rung submit --force` (see below).

Without `--base`, absorb may target commits on ancestor branches, which this
rebase does not reach.

## Remote and PRs

| Command | Purpose | Agent-relevant flags |
|---|---|---|
| `rung submit` | Push every stack branch and create or update PRs/MRs. | `-m`/`--message <msg>` or `--amend` for uncommitted changes (both run `git add -A`, untracked files included, unless the only changes are untracked files), `--draft`, `-t`/`--title <title>`, `--dry-run`, `--force` (lease-protected force push), `--json` |
| `rung sync` | Detect merged PRs, rebase the stack, retarget PR bases, push. Exits 0 even when paused on a conflict; check `status` in `--json` output. | `--check` (predict conflicts only), `--continue`, `--abort`, `--no-push`, `-b`/`--base <branch>`, `--dry-run`, `--json` |
| `rung merge` | Merge the current branch's PR/MR, check out and pull the parent, delete the branch locally and on the remote. | `-m`/`--method squash\|merge\|rebase` (default squash), `--no-delete` (keep the remote branch), `--json` |
| `rung undo` | Restore all branches to their state before the last sync. | |

`rung submit` pushes without force, so the push is rejected for a branch whose
pushed commits were rewritten (`rung submit --amend` or the absorb recipe above).
Use `rung submit --force` then. `--force` also skips submit's check that the
stack is synced, so first confirm no branch in `rung status --json` has a
`state.status` of `diverged`.

## Inspection

| Command | Purpose | Agent-relevant flags |
|---|---|---|
| `rung status` | Show the stack with sync state and PR numbers. | `--json`, `--fetch` (fetch remote state first) |
| `rung log` | Commits between the base branch and HEAD. | `--json` |
| `rung doctor` | Diagnose stack, git, sync, and forge issues. | `--json` |

## Do not run

- `rung move`: interactive picker only.
- `rung split`: interactive only.
- `rung update`: replaces the installed binary; only when the user asks.

## `rung status --json`

```json
{
  "branches": [
    {
      "name": "feat-add-user-model",
      "parent": "main",
      "state": { "status": "synced" },
      "pr": 42,
      "is_current": true,
      "remote_divergence": { "status": "in_sync" }
    }
  ],
  "current": "feat-add-user-model"
}
```

- `state.status`: `synced`, `diverged` (parent moved; run `rung sync`), or `detached`
  (the branch or its parent no longer exists in git). `rung sync` removes stack
  branches deleted from git and reparents their children; for anything else, run
  `rung doctor --json`.
- `remote_divergence.status`: `in_sync`, `ahead`, `behind`, `diverged`, or
  `no_remote`, compared with the pushed branch. Omitted if it cannot be computed.
- `status` does not report a paused sync. The `rung sync --json` run that pauses
  prints `"status": "conflict"`; after that, `rung doctor --json` reports "Sync
  operation in progress" (running `rung sync` again fails with "Sync already in
  progress").
- `pr` is `null` until `rung submit` has opened one; `is_current` appears only on
  the checked-out branch.
- `current` is the checked-out branch, which may not be in the stack.
