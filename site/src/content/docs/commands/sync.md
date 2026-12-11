---
title: sync
description: Sync the stack by rebasing all branches when the base moves forward.
since: "0.1.0"
---

Sync the stack by rebasing all branches when their parent branches have moved forward. This is the core command for keeping your stack up-to-date.

## Usage

```bash
rung sync
rung sync --check           # Predict conflicts before syncing
rung sync --dry-run
rung sync --base develop
rung sync --continue
rung sync --abort
rung sync --no-push
```

## Aliases

- `rung sy` — shorthand for `rung sync`

## Options

| Option                | Description                                                        |
| --------------------- | ------------------------------------------------------------------ |
| `--check`             | Predict conflicts without performing sync _(v0.8.0+)_              |
| `--dry-run`           | Show what would be done without making changes                     |
| `-b, --base <branch>` | Base branch to sync against (default: repository's default branch) |
| `--continue`          | Continue after resolving conflicts                                 |
| `--abort`             | Abort and restore from backup                                      |
| `--no-push`           | Skip pushing branches to remote after sync                         |
| `--json`              | Output as JSON for tooling integration                             |

## How It Works

When you run `rung sync`:

1. **Fetch** — Fetches the base branch from the remote
2. **Merged PRs** — Detects merged PRs and moves their children onto the next parent (requires forge auth)
3. **Backup** — Creates backup refs for the branches it will rebase
4. **Rebase** — Rebases each branch that is behind its parent onto the parent's tip, parents first
5. **Push** — Pushes the rebased branches (skip with `--no-push`)

The base branch defaults to the repository's default branch, read from GitHub or GitLab. Without a recognized forge remote, pass `--base <branch>`.

### Example

```bash
$ rung sync
→ Fetching main...
→ Checking PRs and validating bases...
→ Syncing 2 branches...
→ Pushing to remote...
✓ Pushed 2 branch(es)
✓ Synced 2 branches (backup: 17969590)
```

### Dry Run

Preview changes without modifying anything:

```bash
$ rung sync --dry-run
→ Fetching main...
→ Dry run - would perform the following:
  Branches to rebase:
    → feat-add-user-model (onto 57ac135f)
    → feat-add-user-api (onto a363f67f)
```

## Conflict Prediction

Before syncing, you can check which branches would have conflicts using `--check`:

```bash
$ rung sync --check
! ⚠️  Potential conflicts detected in 1 branch(es):

  feat-add-user-api → main
    • abc1234 ("Add user creation"):
      - src/api/users.rs

→ Consider resolving these conflicts before syncing.
```

This simulates the rebase without making any changes, showing you:

- Which branches would conflict
- Which files would conflict
- Which commits cause each conflict

### JSON Output

For tooling integration:

```bash
$ rung sync --check --json
```

```json
{
  "check": true,
  "has_conflicts": true,
  "branches": [
    {
      "branch": "feat-add-user-api",
      "onto": "main",
      "conflicts": [
        {
          "commit": "abc1234",
          "message": "Add user creation",
          "files": ["src/api/users.rs"]
        }
      ]
    }
  ]
}
```

### When No Conflicts

If no conflicts are predicted:

```bash
$ rung sync --check
✓ No conflicts found - sync should be clean
```

This is useful for verifying your stack is ready to sync cleanly, especially before a team sync or after a complex merge.

## Handling Conflicts

If a conflict occurs during sync, rung pauses with the conflicting branch checked out and shows you what to do:

```bash
$ rung sync
→ Fetching main...
→ Syncing 2 branches...
! Conflict in branch 'feat-add-user-api'
→ Conflicting files:
  → src/api/users.rs

→ Resolve conflicts, then run: rung sync --continue
→ Or abort with: rung sync --abort
✗ Rebase conflict in 'feat-add-user-api' - resolve and run `rung sync --continue`
```

A paused sync exits with status 1 _(v1.1.0+)_, so scripts can detect it. Running `rung sync` again while paused fails with "Sync already in progress"; use `--continue` or `--abort`.

### Resolving Conflicts

1. Open the conflicting files and resolve the conflicts
2. Stage the resolved files:
   ```bash
   git add src/api/users.rs
   ```
3. Continue the sync:
   ```bash
   rung sync --continue
   ```
   If the next branch also conflicts, sync pauses again; repeat these steps.

### Aborting

If you want to discard the partial sync and restore your branches:

```bash
rung sync --abort
```

This restores all branches to their pre-sync state using the backup refs.

## Using a Different Base

By default, rung auto-detects your repository's default branch. To use a different base:

```bash
rung sync --base develop
```

## Sync State

During a sync operation, rung writes state to `.git/rung/sync_state.json`:

```json
{
  "started_at": "2024-01-15T10:30:00Z",
  "backup_id": "1704067200",
  "current_branch": "feat-add-user-api",
  "completed": ["feat-add-user-model"],
  "remaining": ["feat-add-user-tests"]
}
```

This allows `--continue` to resume from where it left off.

## JSON Output

```bash
$ rung sync --json
```

```json
{
  "status": "complete",
  "branches_rebased": 2,
  "backup_id": "1704067200"
}
```

Or if there's a conflict (the command also exits with status 1):

```json
{
  "status": "conflict",
  "backup_id": "1704067200",
  "conflict_branch": "feat-add-user-api",
  "conflict_files": ["src/api/users.rs"]
}
```

Other `status` values are `already_synced` (with `"branches_rebased": 0`) and `aborted` (from `rung sync --abort --json`). When the remote is on GitHub or GitLab but rung has no auth for it, the output also includes `"forge_auth_unavailable": true`.

`rung sync --dry-run --json` prints the planned rebases instead:

```json
{
  "dry_run": true,
  "branches_to_rebase": [
    {
      "branch": "feat-add-user-model",
      "new_base": "57ac135f816174bb4fa50227434c453d589a400d"
    }
  ]
}
```

## Notes

- Always commit or stash your changes before syncing
- The sync algorithm processes branches bottom-up (from root to tips)
- Backup refs are stored in `.git/rung/refs/` for undo capability
- If no branches need syncing, rung reports "Stack is already up-to-date"

## Related Commands

- [`undo`](/commands/undo/) — Restore from last sync backup
- [`status`](/commands/status/) — Check which branches need syncing
- [`submit`](/commands/submit/) — Push after syncing
