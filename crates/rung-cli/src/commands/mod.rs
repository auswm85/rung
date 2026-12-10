//! CLI command definitions and handlers.

use clap::{Parser, Subcommand};

pub mod absorb;
pub mod adopt;
pub mod completions;
pub mod create;
pub mod doctor;
pub mod fold;
pub mod init;
pub mod log;
pub mod merge;
pub mod mv;
pub mod navigate;
pub mod restack;
pub mod skill;
pub mod split;
pub mod status;
pub mod submit;
pub mod sync;
pub mod undo;
pub mod update;
mod utils;

/// Rung - The developer's ladder for stacked PRs.
///
/// A lightweight orchestration layer for Git that enables "linear-parallel"
/// development by automating the management of dependent PR stacks.
#[derive(Parser)]
#[command(name = "rung")]
#[command(author, version, about, long_about = None)]
#[command(propagate_version = true)]
pub struct Cli {
    /// Output as JSON (for tooling integration).
    ///
    /// Supported by: status, doctor, sync, submit, merge, log, restack, fold,
    /// skill install, skill uninstall
    #[arg(long, global = true)]
    pub json: bool,

    /// Suppress informational output.
    ///
    /// Only errors and essential results (like PR URLs) are printed.
    /// Exit code 0 indicates success.
    #[arg(short, long, global = true, conflicts_with = "json")]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Commands,
}

/// Available commands.
#[derive(Subcommand)]
pub enum Commands {
    /// Initialize rung in the current repository.
    Init,

    /// Adopt an existing branch into the stack. [alias: ad]
    ///
    /// Brings an existing Git branch into the rung stack by establishing
    /// its parent relationship. The branch must already exist in Git.
    #[command(alias = "ad")]
    Adopt {
        /// Branch to adopt. Defaults to the current branch.
        branch: Option<String>,

        /// Parent branch for the adopted branch.
        /// If not provided, an interactive picker is shown.
        #[arg(long, short)]
        parent: Option<String>,

        /// Show what would be done without making changes.
        #[arg(long)]
        dry_run: bool,
    },

    /// Create a new branch in the stack. [alias: c]
    ///
    /// Creates a new branch with the current branch as its parent.
    /// Optionally stages all changes and creates a commit with the given message.
    ///
    /// If --message is provided without a branch name, the name is derived
    /// from the commit message (e.g., "feat: add auth" becomes "feat-add-auth").
    #[command(alias = "c")]
    #[command(group(
        clap::ArgGroup::new("create_input")
            .required(true)
            .multiple(true)
            .args(["name", "message"])
    ))]
    Create {
        /// Name of the new branch. Optional if --message is provided.
        name: Option<String>,

        /// Commit message. If provided, stages all changes and creates a commit.
        #[arg(long, short)]
        message: Option<String>,

        /// Show what would be done without making changes.
        #[arg(long)]
        dry_run: bool,
    },

    /// Display the current stack status. [alias: st]
    ///
    /// Shows a tree view of all branches in the stack with their
    /// sync state and PR status.
    #[command(alias = "st")]
    Status {
        /// Fetch latest remote state before showing status.
        #[arg(long)]
        fetch: bool,
    },

    /// Sync the stack by rebasing all branches. [alias: sy]
    ///
    /// Detects merged PRs/MRs, updates stack topology, rebases branches,
    /// updates PR/MR base branches on the forge, and pushes all changes.
    #[command(alias = "sy")]
    Sync {
        /// Show what would be done without making changes.
        #[arg(long)]
        dry_run: bool,

        /// Predict conflicts without performing sync.
        /// Shows which branches would have conflicts and which files.
        #[arg(long)]
        check: bool,

        /// Continue a paused sync after resolving conflicts.
        #[arg(long, name = "continue")]
        continue_: bool,

        /// Abort the current sync and restore from backup.
        #[arg(long)]
        abort: bool,

        /// Skip pushing branches to remote after sync.
        #[arg(long)]
        no_push: bool,

        /// Base branch to sync against (defaults to "main").
        #[arg(long, short)]
        base: Option<String>,
    },

    /// Push branches and create/update PRs. [alias: sm]
    ///
    /// Pushes all stack branches to the remote and creates or
    /// updates pull requests with stack navigation links.
    ///
    /// If there are uncommitted changes, you'll be prompted to choose:
    /// - Amend to last commit
    /// - Create a new commit
    /// - Skip (proceed without committing)
    ///
    /// Use --amend or -m "message" to skip the prompt.
    #[command(alias = "sm")]
    Submit {
        /// Create PRs as drafts (won't trigger CI).
        #[arg(long)]
        draft: bool,

        /// Show what would be done without making changes.
        #[arg(long)]
        dry_run: bool,

        /// Force push even if lease check fails.
        #[arg(long)]
        force: bool,

        /// Custom PR title for current branch (overrides auto-generated title).
        #[arg(long, short)]
        title: Option<String>,

        /// Amend staged changes to the last commit before pushing.
        /// Stages all changes first if working directory is dirty.
        #[arg(long, conflicts_with = "message")]
        amend: bool,

        /// Create a new commit with this message before pushing.
        /// Stages all changes first if working directory is dirty.
        #[arg(long, short, conflicts_with = "amend")]
        message: Option<String>,
    },

    /// Undo the last sync operation. [alias: un]
    ///
    /// Restores all branches to their state before the last sync.
    #[command(alias = "un")]
    Undo,

    /// Merge the current branch's PR/MR and clean up. [alias: m]
    ///
    /// Merges the PR (GitHub) or MR (GitLab) via the forge API, deletes the
    /// remote branch, removes it from the stack, and checks out the parent.
    #[command(alias = "m")]
    Merge {
        /// Merge method: squash (default), merge, or rebase.
        #[arg(long, short, default_value = "squash")]
        method: String,

        /// Don't delete the remote branch after merge.
        #[arg(long)]
        no_delete: bool,
    },

    /// Navigate to the next branch in the stack (child). [alias: n]
    #[command(alias = "n")]
    Nxt,

    /// Navigate to the previous branch in the stack (parent). [alias: p]
    #[command(alias = "p")]
    Prv,

    /// Interactive branch picker for quick navigation. [alias: mv]
    ///
    /// Opens a TUI list to select and jump to any branch in the stack.
    #[command(alias = "mv")]
    Move,

    /// Move a branch to a different parent in the stack. [alias: re]
    ///
    /// Reparents a branch by rebasing it onto a new parent branch.
    /// Updates the stack topology and optionally moves descendant branches.
    #[command(alias = "re")]
    Restack {
        /// Branch to move. Defaults to the current branch.
        branch: Option<String>,

        /// New parent branch to rebase onto.
        #[arg(long)]
        onto: Option<String>,

        /// Show what would be done without making changes.
        #[arg(long)]
        dry_run: bool,

        /// Continue a paused restack after resolving conflicts.
        #[arg(long, name = "continue")]
        continue_: bool,

        /// Abort the current restack and restore from backup.
        #[arg(long)]
        abort: bool,

        /// Also move all descendant branches (children, grandchildren, etc.).
        #[arg(long)]
        include_children: bool,

        /// Force restack even if branches have diverged from remote.
        #[arg(long)]
        force: bool,
    },

    /// Diagnose issues with the stack and repository. [alias: doc]
    ///
    /// Checks stack integrity, git state, sync status, and forge connectivity.
    #[command(alias = "doc")]
    Doctor,

    /// Update rung to the latest version. [alias: up]
    ///
    /// Checks crates.io for the latest version and installs it using
    /// cargo-binstall (fast) or cargo install (fallback).
    #[command(alias = "up")]
    Update {
        /// Only check for updates without installing.
        #[arg(long)]
        check: bool,
    },

    /// Generate shell completions. [alias: comp]
    ///
    /// Outputs completion script to stdout. Redirect to a file and
    /// source it in your shell configuration.
    #[command(alias = "comp")]
    Completions {
        /// Shell to generate completions for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Show commits between the base branch and HEAD
    Log,

    /// Absorb staged changes into the appropriate commits. [alias: ab]
    ///
    /// Analyzes staged hunks and automatically creates fixup commits
    /// targeting the commits that last modified those lines.
    #[command(alias = "ab")]
    Absorb {
        /// Show what would be absorbed without making changes.
        #[arg(long)]
        dry_run: bool,

        /// Base branch to determine rebaseable range (defaults to auto-detect).
        #[arg(long, short)]
        base: Option<String>,
    },

    /// Split a branch into multiple stacked branches. [alias: sp]
    ///
    /// Interactively select commits to split into separate branches,
    /// creating a stack of smaller, focused PRs.
    #[command(alias = "sp")]
    Split {
        /// Branch to split. Defaults to the current branch.
        branch: Option<String>,

        /// Show what would be done without making changes.
        #[arg(long, conflicts_with = "abort")]
        dry_run: bool,

        /// Abort the current split and restore from backup.
        #[arg(long, conflicts_with = "dry_run")]
        abort: bool,
    },

    /// Fold adjacent branches into one. [alias: fo]
    ///
    /// Combines multiple adjacent branches in the stack into a single branch.
    /// This is the inverse of `rung split`.
    #[command(alias = "fo")]
    Fold {
        /// Branches to fold (must be adjacent in stack).
        /// If not specified, interactive selection is used.
        #[arg(conflicts_with_all = ["into_parent", "include_children"])]
        branches: Vec<String>,

        /// Fold current branch into its parent.
        #[arg(long, conflicts_with_all = ["include_children", "branches"])]
        into_parent: bool,

        /// Fold children into current branch.
        #[arg(long, conflicts_with_all = ["into_parent", "branches"])]
        include_children: bool,

        /// Show what would be done without making changes.
        #[arg(long, conflicts_with = "abort")]
        dry_run: bool,

        /// Abort the current fold and restore from backup.
        #[arg(long, conflicts_with = "dry_run")]
        abort: bool,
    },

    /// Install the rung skill for coding agents.
    ///
    /// The skill teaches coding agents (Claude Code, Codex, opencode) to use
    /// rung's workflow and to run its commands without interactive prompts.
    Skill {
        #[command(subcommand)]
        command: skill::SkillCommand,
    },
}
