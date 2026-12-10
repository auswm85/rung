---
title: skill
description: Install the rung skill so coding agents use rung's workflow.
since: "unreleased"
---

Install a skill that teaches coding agents (Claude Code, Codex, opencode) to drive rung: create stacked branches with `rung create`, submit and sync with rung instead of raw `git rebase` or `gh pr create`, read state with `--json`, resolve sync conflicts, and avoid commands that would wait on an interactive prompt.

The skill is embedded in the rung binary, so installs work offline and always match your installed rung version.

## Usage

```bash
rung skill install --agent <agent> [--project]
rung skill install --path <dir>
rung skill uninstall --agent <agent> [--project]
rung skill uninstall --path <dir>
rung skill show
```

## Subcommands

| Subcommand  | Description                                                               |
| ----------- | ------------------------------------------------------------------------- |
| `install`   | Write the skill to the agent's skills directory, replacing any older copy |
| `uninstall` | Remove the installed skill                                                |
| `show`      | Print the skill to stdout                                                 |

## Options

| Option            | Description                                                                       |
| ----------------- | --------------------------------------------------------------------------------- |
| `--agent <agent>` | `claude`, `codex`, or `opencode`                                                  |
| `--project`       | Install into the current repository instead of your user config (needs `--agent`) |
| `--path <dir>`    | Any other skills directory; the skill is written to `<dir>/rung/`                 |
| `--json`          | `install`/`uninstall`: print the path and files as JSON                           |

## Install Locations

| Agent      | User (default)                    | Project (`--project`)    |
| ---------- | --------------------------------- | ------------------------ |
| `claude`   | `~/.claude/skills/rung/`          | `.claude/skills/rung/`   |
| `codex`    | `~/.agents/skills/rung/`          | `.agents/skills/rung/`   |
| `opencode` | `~/.config/opencode/skills/rung/` | `.opencode/skills/rung/` |

User-level paths honor `CLAUDE_CONFIG_DIR` (Claude Code) and `XDG_CONFIG_HOME` (opencode) when they are set.

opencode also loads skills from `.claude/skills` and `.agents/skills`, so a skill installed for Claude Code or Codex is already available in opencode. Install for opencode separately only if you don't use those locations; otherwise opencode sees the skill twice.

Use `--project` and commit the directory to share the skill with everyone who works in the repository.

## Examples

```bash
# Install for Claude Code, for every repository
rung skill install --agent claude

# Share with your team through the repository
rung skill install --agent opencode --project
git add .opencode/skills/rung

# Another agent: point at its skills directory
rung skill install --path ~/.my-agent/skills

# Refresh after upgrading rung
rung update && rung skill install --agent claude
```

## What the Skill Covers

- When to use rung: any repository with a `.git/rung/` directory
- The core workflow: `create`, commit, `submit`, `sync`, `merge`
- Reading state with `rung status --json`
- Resolving conflicts with `rung sync --continue`, `rung sync --abort`, and `rung undo`
- Flags that skip interactive prompts, and the commands agents should not run (`move`, `split`)

## Notes

- Claude Code, Codex, and opencode pick up new or updated skills without a restart.
- `install` and `uninstall` refuse to touch a `rung/` directory that isn't a rung skill.
- Reinstalling replaces the whole `rung/` directory, so keep any files of your own elsewhere.
- Skill installation is separate from `rung init`; nothing is installed unless you ask.

## Related Commands

- [`init`](/commands/init/) — Initialize rung in a repository
- [`update`](/commands/update/) — Update rung, then reinstall the skill
