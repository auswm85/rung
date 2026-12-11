//! `rung sync` command - Sync the stack by rebasing all branches.
//!
//! This command performs a full sync operation:
//! 1. Detects PRs/MRs merged externally (via the forge's web UI)
//! 2. Updates stack topology for merged branches
//! 3. Rebases remaining branches onto their new parents
//! 4. Updates PR/MR base branches on the forge
//! 5. Pushes all synced branches

use anyhow::{Context, Result, bail};
use rung_core::sync::{
    self, ReconcileResult, SyncConflictPrediction, SyncResult, predict_sync_conflicts,
};
use rung_core::{Config, State};
use rung_forge::{ForgeApi, RepoId};
use rung_git::Repository;
use serde::Serialize;

use crate::forge::Forge;

use crate::commands::utils;
use crate::output;
use crate::services::SyncService;

/// JSON output for sync command.
#[derive(Debug, Serialize)]
struct SyncOutput {
    status: SyncStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    branches_rebased: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict_branch: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    conflict_files: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    forge_auth_unavailable: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum SyncStatus {
    AlreadySynced,
    Complete,
    Conflict,
    Aborted,
}

/// JSON output for dry-run mode.
#[derive(Debug, Serialize)]
struct DryRunOutput {
    dry_run: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    merged_prs: Vec<DryRunMergedPr>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    branches_to_rebase: Vec<DryRunRebase>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    forge_auth_unavailable: bool,
}

#[derive(Debug, Serialize)]
struct DryRunMergedPr {
    branch: String,
    pr_number: u64,
    merged_into: String,
}

#[derive(Debug, Serialize)]
struct DryRunRebase {
    branch: String,
    new_base: String,
}

/// JSON output for conflict prediction.
#[derive(Debug, Serialize)]
struct ConflictPredictionOutput {
    check: bool,
    has_conflicts: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    branches: Vec<BranchConflictOutput>,
}

#[derive(Debug, Serialize)]
struct BranchConflictOutput {
    branch: String,
    onto: String,
    conflicts: Vec<CommitConflictOutput>,
}

#[derive(Debug, Serialize)]
struct CommitConflictOutput {
    commit: String,
    message: String,
    files: Vec<String>,
}

/// Run the sync command.
#[allow(clippy::fn_params_excessive_bools)]
pub fn run(
    json: bool,
    dry_run: bool,
    check: bool,
    continue_: bool,
    abort: bool,
    no_push: bool,
    base: Option<&str>,
) -> Result<()> {
    let repo = Repository::open_current().context("Not inside a git repository")?;
    let workdir = repo.workdir().context("Cannot run in bare repository")?;
    let state = State::new(workdir)?;

    if !state.is_initialized() {
        bail!("Rung not initialized - run `rung init` first");
    }

    if continue_ && abort {
        bail!("Cannot use --continue and --abort together");
    }

    // Handle abort (no forge needed)
    if abort {
        return handle_abort(&repo, &state, json);
    }

    // Handle continue (no forge needed)
    if continue_ {
        return handle_continue(&repo, &state, json, no_push);
    }

    // Check for existing sync in progress (before branch validation for better error messages)
    if state.is_sync_in_progress() {
        bail!("Sync already in progress - use --continue to resume or --abort to cancel");
    }

    // Ensure on branch
    utils::ensure_on_branch(&repo)?;

    repo.require_clean()?;

    // Load config once; it carries any self-hosted GitLab host used for forge
    // detection and client construction below.
    let config = state.load_config()?;

    // Try to get the forge remote info (optional - needed for PR operations)
    let origin_url = repo.origin_url().ok();
    let forge_info = origin_url
        .as_deref()
        .and_then(|url| crate::forge::parse_remote(url, &config).ok())
        .map(|info| info.repo);

    // Create runtime once for all async operations
    let rt = tokio::runtime::Runtime::new()?;

    // Determine base branch
    let base_branch = determine_base_branch(base, origin_url.as_deref(), &config, &rt)?;

    // Fetch base branch (skip for --check to keep it side-effect free)
    if !check {
        if !json {
            output::info(&format!("Fetching {base_branch}..."));
        }
        if let Err(e) = repo.fetch(&base_branch)
            && !json
        {
            output::warn(&format!("Could not fetch {base_branch}: {e}"));
        }
    }

    // Create the forge client (if available)
    let mut forge_auth_unavailable = false;
    let client = match (forge_info.as_ref(), origin_url.as_deref()) {
        (Some(_), Some(url)) => Forge::for_remote(url, &config)
            .map_err(|_| {
                forge_auth_unavailable = true;
                if !json {
                    let forge_name = rung_forge::ForgeKind::detect(url)
                        .map_or("Forge", |kind| kind.display_name());
                    output::warn(&format!(
                        "{forge_name} auth unavailable - skipping merge detection"
                    ));
                }
            })
            .ok(),
        _ => None,
    };

    // Run the main sync phases
    run_sync_phases(
        &repo,
        &state,
        &base_branch,
        forge_info.as_ref(),
        client.as_ref(),
        &rt,
        json,
        dry_run,
        check,
        no_push,
        forge_auth_unavailable,
    )
}

/// Whether a forge remote exists but its auth is unavailable.
///
/// Used to annotate `--json` output: `true` only when there is a recognized
/// forge remote but a client for it cannot be constructed (auth failure).
fn forge_auth_unavailable(repo: &Repository, config: &Config) -> bool {
    repo.origin_url().ok().as_deref().is_some_and(|url| {
        crate::forge::parse_remote(url, config).is_ok() && Forge::for_remote(url, config).is_err()
    })
}

/// Handle --abort flag.
fn handle_abort(repo: &Repository, state: &State, json: bool) -> Result<()> {
    if !state.is_sync_in_progress() {
        bail!("No sync in progress to abort");
    }
    sync::abort_sync(repo, state)?;
    if json {
        return output_json(&SyncOutput {
            status: SyncStatus::Aborted,
            branches_rebased: None,
            backup_id: None,
            conflict_branch: None,
            conflict_files: vec![],
            // Best-effort: aborting must not depend on config parsing, so a
            // malformed config just yields the default (no self-hosted host)
            // rather than blocking the abort.
            forge_auth_unavailable: forge_auth_unavailable(
                repo,
                &state.load_config().unwrap_or_default(),
            ),
        });
    }
    output::success("Sync aborted - branches restored from backup");
    Ok(())
}

/// Handle --continue flag.
fn handle_continue(repo: &Repository, state: &State, json: bool, no_push: bool) -> Result<()> {
    if !state.is_sync_in_progress() {
        bail!("No sync in progress to continue");
    }
    if !json {
        output::info("Continuing sync...");
    }
    let result = sync::continue_sync(repo, state)?;

    // If sync completed successfully, push the branches
    if let SyncResult::Complete { .. } = &result
        && !no_push
    {
        push_stack_branches(repo, state, json)?;
    }

    // Best-effort config load: continuing a sync must not fail on a malformed
    // config (the value only annotates JSON output).
    handle_sync_result(
        result,
        json,
        forge_auth_unavailable(repo, &state.load_config().unwrap_or_default()),
    )
}

/// Determine base branch from --base flag or the forge API.
fn determine_base_branch(
    base: Option<&str>,
    origin_url: Option<&str>,
    config: &Config,
    rt: &tokio::runtime::Runtime,
) -> Result<String> {
    if let Some(b) = base {
        return Ok(b.to_string());
    }

    let url = origin_url.ok_or_else(|| {
        anyhow::anyhow!(
            "Could not detect forge remote (no origin or unsupported URL). Use --base <branch> to specify manually."
        )
    })?;
    let rung_forge::RemoteInfo { repo: repo_id, .. } =
        crate::forge::parse_remote(url, config).map_err(|_| {
            anyhow::anyhow!(
                "Could not detect forge remote (unsupported URL). Use --base <branch> to specify manually."
            )
        })?;
    let client = Forge::for_remote(url, config).context(
        "Forge auth required to detect default branch. Use --base <branch> to specify manually.",
    )?;
    rt.block_on(client.get_default_branch(&repo_id))
        .context("Could not fetch default branch. Use --base <branch> to specify manually.")
}

/// Run the main sync phases.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn run_sync_phases(
    repo: &Repository,
    state: &State,
    base_branch: &str,
    forge_info: Option<&RepoId>,
    client: Option<&Forge>,
    rt: &tokio::runtime::Runtime,
    json: bool,
    dry_run: bool,
    check: bool,
    no_push: bool,
    forge_auth_unavailable: bool,
) -> Result<()> {
    // Create SyncService once if the forge client is available
    let service = match (client, forge_info) {
        (Some(client), Some(repo_id)) => Some(SyncService::new(repo, client, repo_id.clone())),
        _ => None,
    };

    // Handle --check mode early (side-effect free)
    // Skip reconcile/stale removal phases to keep check purely read-only
    if check {
        let stack = state.load_stack()?;
        if stack.is_empty() {
            if json {
                let output = ConflictPredictionOutput {
                    check: true,
                    has_conflicts: false,
                    branches: vec![],
                };
                println!("{}", serde_json::to_string_pretty(&output)?);
                return Ok(());
            }
            output::info("No branches in stack - nothing to check");
            return Ok(());
        }

        let plan = if let Some(service) = &service {
            service.create_sync_plan(&stack, base_branch)?
        } else {
            sync::create_sync_plan(repo, &stack, base_branch)?
        };

        let predictions = predict_sync_conflicts(repo, &plan)?;
        return print_conflict_predictions(&predictions, json);
    }

    // Phase 1: Detect merged PRs
    let reconcile_result = run_phase_detect_merged(service.as_ref(), state, base_branch, rt, json)?;

    // Phase 2: Remove stale branches
    run_phase_remove_stale(repo, service.as_ref(), state, json)?;

    // Load stack and check if empty
    let stack = state.load_stack()?;
    if stack.is_empty() {
        return handle_empty_stack(json, forge_auth_unavailable);
    }

    // Phase 3: Create sync plan
    let plan = if let Some(service) = &service {
        service.create_sync_plan(&stack, base_branch)?
    } else {
        sync::create_sync_plan(repo, &stack, base_branch)?
    };

    // Handle --dry-run mode
    if dry_run {
        return print_dry_run(&plan, &reconcile_result, json, forge_auth_unavailable);
    }

    // Execute sync
    let sync_result = execute_sync_plan(repo, service.as_ref(), state, &plan, json)?;

    // If paused on conflict, return early
    if let SyncResult::Paused { .. } = &sync_result {
        return handle_sync_result(sync_result, json, forge_auth_unavailable);
    }

    // Phase 4 & 5: Update PR bases and push
    run_phase_finalize(
        service.as_ref(),
        state,
        repo,
        &reconcile_result,
        rt,
        json,
        no_push,
    )?;

    handle_sync_result(sync_result, json, forge_auth_unavailable)
}

/// Phase 1: Detect merged PRs and reconcile stack.
fn run_phase_detect_merged(
    service: Option<&SyncService<'_, Repository, Forge>>,
    state: &State,
    base_branch: &str,
    rt: &tokio::runtime::Runtime,
    json: bool,
) -> Result<ReconcileResult> {
    let Some(service) = service else {
        return Ok(ReconcileResult::default());
    };

    if !json {
        output::info("Checking PRs and validating bases...");
    }
    let result = rt.block_on(service.detect_and_reconcile_merged(state, base_branch))?;
    print_reconcile_results(&result, json);
    Ok(result)
}

/// Phase 2: Remove stale branches from stack.
fn run_phase_remove_stale(
    repo: &Repository,
    service: Option<&SyncService<'_, Repository, Forge>>,
    state: &State,
    json: bool,
) -> Result<()> {
    let stale_result = if let Some(service) = service {
        service.remove_stale_branches(state)?
    } else {
        sync::remove_stale_branches(repo, state)?
    };

    if !json && !stale_result.removed.is_empty() {
        output::warn(&format!(
            "Removed {} stale branch(es) from stack:",
            stale_result.removed.len()
        ));
        for branch in &stale_result.removed {
            println!("  → {branch}");
        }
    }
    Ok(())
}

/// Handle empty stack case.
fn handle_empty_stack(json: bool, forge_auth_unavailable: bool) -> Result<()> {
    if json {
        return output_json(&SyncOutput {
            status: SyncStatus::AlreadySynced,
            branches_rebased: Some(0),
            backup_id: None,
            conflict_branch: None,
            conflict_files: vec![],
            forge_auth_unavailable,
        });
    }
    output::info("No branches in stack - nothing to sync");
    Ok(())
}

/// Execute the sync plan.
fn execute_sync_plan(
    repo: &Repository,
    service: Option<&SyncService<'_, Repository, Forge>>,
    state: &State,
    plan: &sync::SyncPlan,
    json: bool,
) -> Result<SyncResult> {
    if plan.is_empty() {
        return Ok(SyncResult::AlreadySynced);
    }

    if !json {
        output::info(&format!("Syncing {} branches...", plan.branches.len()));
    }

    if let Some(service) = service {
        Ok(service.execute_sync(state, plan.clone())?)
    } else {
        Ok(sync::execute_sync(repo, state, plan.clone())?)
    }
}

/// Phase 4 & 5: Update PR/MR bases on the forge and push branches.
fn run_phase_finalize(
    service: Option<&SyncService<'_, Repository, Forge>>,
    state: &State,
    repo: &Repository,
    reconcile_result: &ReconcileResult,
    rt: &tokio::runtime::Runtime,
    json: bool,
    no_push: bool,
) -> Result<()> {
    // Update PR bases if needed
    if let Some(service) = service
        && (!reconcile_result.reparented.is_empty() || !reconcile_result.repaired.is_empty())
    {
        if !json {
            output::info("Updating PR/MR base branches on the forge...");
        }
        rt.block_on(service.update_pr_bases(reconcile_result))?;
        print_pr_updates(reconcile_result, json);
    }

    // Push branches
    if !no_push {
        push_branches(service, state, repo, json)?;
    }

    Ok(())
}

/// Push all stack branches to remote.
fn push_branches(
    service: Option<&SyncService<'_, Repository, Forge>>,
    state: &State,
    repo: &Repository,
    json: bool,
) -> Result<()> {
    if let Some(service) = service {
        let push_results = service.push_stack_branches(state)?;
        if !json {
            let pushed = push_results.iter().filter(|p| p.success).count();
            for result in push_results.iter().filter(|p| !p.success) {
                output::warn(&format!("Could not push {}", result.branch));
            }
            if pushed > 0 {
                output::success(&format!("Pushed {pushed} branch(es)"));
            }
        }
    } else {
        push_stack_branches(repo, state, json)?;
    }
    Ok(())
}

/// Print reconcile results.
fn print_reconcile_results(result: &ReconcileResult, json: bool) {
    if json {
        return;
    }
    for merged in &result.merged {
        output::success(&format!(
            "PR #{} ({}) merged into {}",
            merged.pr_number, merged.name, merged.merged_into
        ));
    }
    for reparent in &result.reparented {
        output::info(&format!(
            "Re-parented {} → {} (was {})",
            reparent.name, reparent.new_parent, reparent.old_parent
        ));
    }
    for repair in &result.repaired {
        let pr_display = repair
            .pr_number
            .map_or_else(|| "no PR".to_string(), |n| format!("PR #{n}"));
        output::warn(&format!(
            "Ghost parent: {pr_display} ({}) base was '{}', correcting to '{}'",
            repair.name, repair.old_parent, repair.new_parent
        ));
    }
}

/// Print dry run info (human-readable or JSON).
fn print_dry_run(
    plan: &rung_core::sync::SyncPlan,
    reconcile_result: &ReconcileResult,
    json: bool,
    forge_auth_unavailable: bool,
) -> Result<()> {
    if json {
        let output = DryRunOutput {
            dry_run: true,
            merged_prs: reconcile_result
                .merged
                .iter()
                .map(|m| DryRunMergedPr {
                    branch: m.name.clone(),
                    pr_number: m.pr_number,
                    merged_into: m.merged_into.clone(),
                })
                .collect(),
            branches_to_rebase: plan
                .branches
                .iter()
                .map(|action| DryRunRebase {
                    branch: action.branch.clone(),
                    new_base: action.new_base.clone(),
                })
                .collect(),
            forge_auth_unavailable,
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    output::info("Dry run - would perform the following:");
    if !reconcile_result.merged.is_empty() {
        println!("  Merged PRs detected: {}", reconcile_result.merged.len());
    }
    if !plan.is_empty() {
        println!("  Branches to rebase:");
        for action in &plan.branches {
            // Use char-safe truncation to avoid UTF-8 boundary panic
            let base_short: String = action.new_base.chars().take(8).collect();
            println!("    → {} (onto {base_short})", action.branch);
        }
    }
    Ok(())
}

/// Print conflict predictions (human-readable or JSON).
fn print_conflict_predictions(predictions: &SyncConflictPrediction, json: bool) -> Result<()> {
    if json {
        let output = ConflictPredictionOutput {
            check: true,
            has_conflicts: predictions.has_conflicts(),
            branches: predictions
                .branches
                .iter()
                .map(|b| BranchConflictOutput {
                    branch: b.branch.clone(),
                    onto: b.onto.clone(),
                    conflicts: b
                        .conflicts
                        .iter()
                        .map(|c| CommitConflictOutput {
                            commit: c.commit_hash.clone(),
                            message: c.commit_summary.clone(),
                            files: c.files.clone(),
                        })
                        .collect(),
                })
                .collect(),
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }

    if !predictions.has_conflicts() {
        output::success("No conflicts found - sync should be clean");
        return Ok(());
    }

    output::warn(&format!(
        "⚠️  Potential conflicts detected in {} branch(es):",
        predictions.conflict_count()
    ));
    println!();

    for branch_prediction in &predictions.branches {
        println!(
            "  {} → {}",
            branch_prediction.branch, branch_prediction.onto
        );
        for conflict in &branch_prediction.conflicts {
            // Truncate commit hash for display
            let hash_short: String = conflict.commit_hash.chars().take(7).collect();
            println!("    • {} (\"{}\"):", hash_short, conflict.commit_summary);
            for file in &conflict.files {
                println!("      - {file}");
            }
        }
        println!();
    }

    output::info("Consider resolving these conflicts before syncing.");
    Ok(())
}

/// Print PR update results.
fn print_pr_updates(reconcile_result: &ReconcileResult, json: bool) {
    if json {
        return;
    }
    for reparent in reconcile_result
        .reparented
        .iter()
        .chain(reconcile_result.repaired.iter())
    {
        if let Some(pr_num) = reparent.pr_number {
            output::success(&format!(
                "Updated PR #{pr_num} base: {} → {}",
                reparent.old_parent, reparent.new_parent
            ));
        }
    }
}

/// Push all branches in the stack to remote.
fn push_stack_branches(repo: &Repository, state: &State, json: bool) -> Result<()> {
    let stack = state.load_stack()?;

    if stack.is_empty() {
        return Ok(());
    }

    if !json {
        output::info("Pushing to remote...");
    }

    let mut pushed = 0;
    for branch in &stack.branches {
        if repo.branch_exists(&branch.name) {
            match repo.push(&branch.name, true) {
                Ok(()) => pushed += 1,
                Err(e) => {
                    if !json {
                        output::warn(&format!("Could not push {}: {e}", branch.name));
                    }
                }
            }
        }
    }

    if !json && pushed > 0 {
        output::success(&format!("Pushed {pushed} branch(es)"));
    }

    Ok(())
}

fn handle_sync_result(result: SyncResult, json: bool, forge_auth_unavailable: bool) -> Result<()> {
    match result {
        SyncResult::AlreadySynced => {
            if json {
                return output_json(&SyncOutput {
                    status: SyncStatus::AlreadySynced,
                    branches_rebased: Some(0),
                    backup_id: None,
                    conflict_branch: None,
                    conflict_files: vec![],
                    forge_auth_unavailable,
                });
            }
            output::success("Stack is already up-to-date");
        }
        SyncResult::Complete {
            branches_rebased,
            backup_id,
        } => {
            if json {
                return output_json(&SyncOutput {
                    status: SyncStatus::Complete,
                    branches_rebased: Some(branches_rebased),
                    backup_id: Some(backup_id),
                    conflict_branch: None,
                    conflict_files: vec![],
                    forge_auth_unavailable,
                });
            }
            // Use char-safe truncation for backup_id display
            let backup_short: String = backup_id.chars().take(8).collect();
            output::success(&format!(
                "Synced {branches_rebased} branches (backup: {backup_short})"
            ));
        }
        SyncResult::Paused {
            at_branch,
            conflict_files,
            backup_id,
        } => {
            if json {
                output_json(&SyncOutput {
                    status: SyncStatus::Conflict,
                    branches_rebased: None,
                    backup_id: Some(backup_id),
                    conflict_branch: Some(at_branch.clone()),
                    conflict_files,
                    forge_auth_unavailable,
                })?;
            } else {
                output::warn(&format!("Conflict in branch '{at_branch}'"));
                output::info("Conflicting files:");
                for file in &conflict_files {
                    println!("  → {file}");
                }
                println!();
                output::info("Resolve conflicts, then run: rung sync --continue");
                output::info("Or abort with: rung sync --abort");
            }
            bail!("Rebase conflict in '{at_branch}' - resolve and run `rung sync --continue`");
        }
    }
    Ok(())
}

/// Output sync result as JSON.
fn output_json(output: &SyncOutput) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(output)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused() -> SyncResult {
        SyncResult::Paused {
            at_branch: "b".to_string(),
            conflict_files: vec!["a.txt".to_string()],
            backup_id: "backup123".to_string(),
        }
    }

    #[test]
    fn paused_sync_is_an_error_in_text_mode() {
        assert!(handle_sync_result(paused(), false, false).is_err());
    }

    #[test]
    fn paused_sync_is_an_error_in_json_mode() {
        assert!(handle_sync_result(paused(), true, false).is_err());
    }
}
