//! Sync engine for rebasing stack branches.
//!
//! This module contains the core logic for the `rung sync` command,
//! which recursively rebases all branches in a stack when the base moves.

mod execute;
mod plan;
mod predict;
mod reconcile;
mod types;
mod undo;

// Re-export all public types
pub use types::*;

// Re-export all public functions
pub use execute::{abort_sync, continue_sync, execute_sync};
pub use plan::create_sync_plan;
pub use predict::predict_sync_conflicts;
pub use reconcile::{reconcile_merged, remove_stale_branches};
pub use undo::undo_sync;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::stack::{Stack, StackBranch};
    use crate::state::State;
    use std::fs;
    use tempfile::TempDir;

    /// Create a test repository with an initial commit
    fn init_test_repo() -> (TempDir, rung_git::Repository, git2::Repository) {
        let temp = TempDir::new().unwrap();
        let git_repo = git2::Repository::init(temp.path()).unwrap();

        // Create initial commit
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        fs::write(temp.path().join("README.md"), "# Test").unwrap();

        let mut index = git_repo.index().unwrap();
        index.add_path(std::path::Path::new("README.md")).unwrap();
        index.write().unwrap();

        let tree_id = index.write_tree().unwrap();
        let tree = git_repo.find_tree(tree_id).unwrap();
        git_repo
            .commit(Some("HEAD"), &sig, &sig, "Initial commit", &tree, &[])
            .unwrap();
        drop(tree);

        let rung_repo = rung_git::Repository::open(temp.path()).unwrap();
        (temp, rung_repo, git_repo)
    }

    /// Add a commit to the current branch
    fn add_commit(temp: &TempDir, git_repo: &git2::Repository, filename: &str, message: &str) {
        commit_file(temp, git_repo, filename, "content", message);
    }

    /// Commit `content` to `filename` on the current branch
    fn commit_file(
        temp: &TempDir,
        git_repo: &git2::Repository,
        filename: &str,
        content: &str,
        message: &str,
    ) {
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        fs::write(temp.path().join(filename), content).unwrap();

        let mut index = git_repo.index().unwrap();
        index.add_path(std::path::Path::new(filename)).unwrap();
        index.write().unwrap();

        let tree_id = index.write_tree().unwrap();
        let tree = git_repo.find_tree(tree_id).unwrap();
        let parent = git_repo.head().unwrap().peel_to_commit().unwrap();

        git_repo
            .commit(Some("HEAD"), &sig, &sig, message, &tree, &[&parent])
            .unwrap();
    }

    #[test]
    fn test_sync_plan_empty_when_synced() {
        let (_temp, rung_repo, git_repo) = init_test_repo();

        // Get main branch name
        let main_branch = rung_repo.current_branch().unwrap();

        // Create feature branch at current HEAD
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Create stack with feature-a based on main
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());

        // Plan should be empty - feature-a is at same commit as main
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert!(plan.is_empty());
    }

    #[test]
    fn test_sync_plan_detects_divergence() {
        let (temp, rung_repo, git_repo) = init_test_repo();

        // Get main branch name
        let main_branch = rung_repo.current_branch().unwrap();

        // Create feature branch at current HEAD
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Add a commit to main (making feature-a diverge)
        add_commit(&temp, &git_repo, "main-update.txt", "Update main");

        // Create stack with feature-a based on main
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());

        // Plan should have one action - rebase feature-a
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert_eq!(plan.branches.len(), 1);
        assert_eq!(plan.branches[0].branch, "feature-a");
    }

    #[test]
    fn test_sync_plan_chain() {
        let (temp, rung_repo, git_repo) = init_test_repo();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create feature-a at current HEAD
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Checkout feature-a and add a commit
        git_repo.set_head("refs/heads/feature-a").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "feature-a.txt", "Feature A commit");

        // Create feature-b based on feature-a
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-b", &head, false).unwrap();

        // Go back to main and add a commit
        git_repo
            .set_head(&format!("refs/heads/{main_branch}"))
            .unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "main-update.txt", "Update main");

        // Create stack
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        stack.add_branch(StackBranch::try_new("feature-b", Some("feature-a")).unwrap());

        // Plan should cascade: feature-a needs rebase, so feature-b is also included
        // This ensures one sync handles the entire stack
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert_eq!(plan.branches.len(), 2);
        assert_eq!(plan.branches[0].branch, "feature-a");
        assert_eq!(plan.branches[1].branch, "feature-b");
    }

    #[test]
    fn test_sync_plan_cascade_deep_stack() {
        let (temp, rung_repo, git_repo) = init_test_repo();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create a 4-branch deep stack: main → A → B → C → D
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        git_repo.set_head("refs/heads/feature-a").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "a.txt", "A commit");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-b", &head, false).unwrap();

        git_repo.set_head("refs/heads/feature-b").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "b.txt", "B commit");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-c", &head, false).unwrap();

        git_repo.set_head("refs/heads/feature-c").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "c.txt", "C commit");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-d", &head, false).unwrap();

        // Go back to main and add a commit (causes cascade)
        git_repo
            .set_head(&format!("refs/heads/{main_branch}"))
            .unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "main-update.txt", "Update main");

        // Create stack
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        stack.add_branch(StackBranch::try_new("feature-b", Some("feature-a")).unwrap());
        stack.add_branch(StackBranch::try_new("feature-c", Some("feature-b")).unwrap());
        stack.add_branch(StackBranch::try_new("feature-d", Some("feature-c")).unwrap());

        // Plan should cascade through entire stack in one pass
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert_eq!(plan.branches.len(), 4);
        assert_eq!(plan.branches[0].branch, "feature-a");
        assert_eq!(plan.branches[1].branch, "feature-b");
        assert_eq!(plan.branches[2].branch, "feature-c");
        assert_eq!(plan.branches[3].branch, "feature-d");
    }

    #[test]
    fn test_remove_stale_branches() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create two branches
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();
        git_repo.branch("feature-b", &head, false).unwrap();

        // Create stack: main -> feature-a -> feature-b
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        stack.add_branch(StackBranch::try_new("feature-b", Some("feature-a")).unwrap());
        state.save_stack(&stack).unwrap();

        // Delete feature-a git (making stale)
        rung_repo.delete_branch("feature-a").unwrap();

        // Run stale branch removal
        let result = remove_stale_branches(&rung_repo, &state).unwrap();

        assert_eq!(result.removed.len(), 1);
        assert_eq!(result.removed[0], "feature-a");

        // Verify stack was updated: feature-b should now point to main

        let updated_stack = state.load_stack().unwrap();
        assert_eq!(updated_stack.len(), 1);
        let b = updated_stack.find_branch("feature-b").unwrap();
        assert_eq!(b.parent.as_ref().unwrap().as_str(), main_branch.as_str());
    }

    #[test]
    fn test_execute_sync_with_conflict() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let main_branch = rung_repo.current_branch().unwrap();

        // Setup a conflict: modify same line in the main feature-a
        fs::write(temp.path().join("conflict.txt"), "Original\n").unwrap();
        add_commit(&temp, &git_repo, "conflict.txt", "Initial");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Change on main
        {
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            fs::write(temp.path().join("conflict.txt"), "Main content\n").unwrap(); // UNIQUE
            let mut index = git_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = git_repo.find_tree(tree_id).unwrap();
            let parent = git_repo.head().unwrap().peel_to_commit().unwrap();
            git_repo
                .commit(Some("HEAD"), &sig, &sig, "Main change", &tree, &[&parent])
                .unwrap();
        }

        // Change on feature-a
        git_repo.set_head("refs/heads/feature-a").unwrap();

        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        {
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            fs::write(temp.path().join("conflict.txt"), "Feature content\n").unwrap(); // UNIQUE
            let mut index = git_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = git_repo.find_tree(tree_id).unwrap();
            let parent = git_repo.head().unwrap().peel_to_commit().unwrap();
            git_repo
                .commit(
                    Some("HEAD"),
                    &sig,
                    &sig,
                    "Feature-a change",
                    &tree,
                    &[&parent],
                )
                .unwrap();
        }

        // Create stack
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        state.save_stack(&stack).unwrap();

        // Plan sync
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();

        // Execute sync - should be paused by conflict
        let result = execute_sync(&rung_repo, &state, plan).unwrap();
        match result {
            SyncResult::Paused {
                at_branch,
                conflict_files,
                ..
            } => {
                assert_eq!(at_branch, "feature-a");
                assert!(conflict_files.contains(&"conflict.txt".to_string()));
            }
            _ => panic!("Expected sync to be paused by conflict, but got {result:?}"),
        }

        assert!(state.is_sync_in_progress());
    }

    #[test]
    fn test_reconcile_merged_empty() {
        let (temp, _rung_repo, _git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        // Empty merged list should return empty result
        let result = reconcile_merged(&state, &[]).unwrap();
        assert!(result.merged.is_empty());
        assert!(result.reparented.is_empty());
        assert!(result.repaired.is_empty());
    }

    #[test]
    fn test_reconcile_merged_with_children() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create feature-a at current HEAD
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Create stack: main -> feature-a -> feature-b
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.as_str())).unwrap());
        let mut branch_b = StackBranch::try_new("feature-b", Some("feature-a")).unwrap();
        branch_b.pr = Some(456);
        stack.add_branch(branch_b);
        state.save_stack(&stack).unwrap();

        // Simulate feature-a being merged into main
        let merged_prs = vec![ExternalMergeInfo {
            branch_name: "feature-a".to_string(),
            pr_number: 123,
            merged_into: main_branch.clone(),
        }];

        let result = reconcile_merged(&state, &merged_prs).unwrap();

        // feature-a should be in merged list
        assert_eq!(result.merged.len(), 1);
        assert_eq!(result.merged[0].name, "feature-a");
        assert_eq!(result.merged[0].pr_number, 123);

        // feature-b should be reparented to main
        assert_eq!(result.reparented.len(), 1);
        assert_eq!(result.reparented[0].name, "feature-b");
        assert_eq!(result.reparented[0].old_parent, "feature-a");
        assert_eq!(result.reparented[0].new_parent, main_branch.as_str());
        assert_eq!(result.reparented[0].pr_number, Some(456));

        // Verify stack was updated
        let updated_stack = state.load_stack().unwrap();
        assert!(updated_stack.find_branch("feature-a").is_none());
        let b = updated_stack.find_branch("feature-b").unwrap();
        assert_eq!(b.parent.as_ref().unwrap().as_str(), main_branch.as_str());
    }

    #[test]
    fn test_undo_sync() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create feature-a at current HEAD
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Get the original SHA of feature-a
        let _original_sha = head.id().to_string();

        // Checkout feature-a and add a commit
        git_repo.set_head("refs/heads/feature-a").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        add_commit(&temp, &git_repo, "feature-a.txt", "Feature A commit");

        // Get the new SHA
        let new_sha = git_repo
            .head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .id()
            .to_string();

        // Create a backup (simulating what sync does)
        let backup_refs = vec![("feature-a", new_sha.as_str())];
        let backup_id = state.create_backup(&backup_refs).unwrap();

        // Modify the backup to point to original SHA (simulating pre-sync state)
        // Actually, let's just test that undo_sync works with a valid backup
        // by creating a backup with current state and verifying it can be restored

        // Create stack
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch)).unwrap());
        state.save_stack(&stack).unwrap();

        // Now undo should restore from the backup
        let result = undo_sync(&rung_repo, &state).unwrap();

        assert_eq!(result.branches_restored, 1);
        assert_eq!(result.backup_id, backup_id);
    }

    #[test]
    fn test_sync_plan_base_branch_not_found() {
        let (_temp, rung_repo, git_repo) = init_test_repo();

        let _main_branch = rung_repo.current_branch().unwrap();

        // Create feature-a
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Create stack with feature-a pointing to non-existent base
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", None::<&str>).unwrap());

        // Plan with non-existent base branch should error
        let result = create_sync_plan(&rung_repo, &stack, "nonexistent-branch");
        assert!(result.is_err());
    }

    #[test]
    fn test_sync_plan_skips_stale_branches() {
        let (_temp, rung_repo, git_repo) = init_test_repo();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create only feature-a in git
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // But stack has both feature-a and feature-b (stale)
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        stack.add_branch(StackBranch::try_new("feature-b", Some("feature-a")).unwrap());

        // Plan should only include feature-a (feature-b is stale)
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        // feature-a is at same commit as main, so plan is empty
        // but importantly, it didn't error on the stale feature-b
        assert!(plan.is_empty());
    }

    #[test]
    fn test_sync_plan_skips_branch_with_stale_parent() {
        let (_temp, rung_repo, git_repo) = init_test_repo();

        let main_branch = rung_repo.current_branch().unwrap();

        // Create only feature-b in git (feature-a is stale/deleted)
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-b", &head, false).unwrap();

        // Stack has feature-a -> feature-b, but feature-a doesn't exist in git
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        stack.add_branch(StackBranch::try_new("feature-b", Some("feature-a")).unwrap());

        // Plan should skip feature-b because its parent (feature-a) doesn't exist
        // This hits line 52 in plan.rs: continue when parent is a stale stack branch
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert!(
            plan.is_empty(),
            "Plan should be empty - both branches are effectively stale"
        );
    }

    #[test]
    fn test_abort_sync_restores_branches() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let main_branch = rung_repo.current_branch().unwrap();

        // Setup a conflict scenario
        fs::write(temp.path().join("conflict.txt"), "Original\n").unwrap();
        add_commit(&temp, &git_repo, "conflict.txt", "Initial");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Record feature-a's original commit
        let feature_a_original = git_repo
            .find_branch("feature-a", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();

        // Change on main
        {
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            fs::write(temp.path().join("conflict.txt"), "Main content\n").unwrap();
            let mut index = git_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = git_repo.find_tree(tree_id).unwrap();
            let parent = git_repo.head().unwrap().peel_to_commit().unwrap();
            git_repo
                .commit(Some("HEAD"), &sig, &sig, "Main change", &tree, &[&parent])
                .unwrap();
        }

        // Change on feature-a
        git_repo.set_head("refs/heads/feature-a").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        {
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            fs::write(temp.path().join("conflict.txt"), "Feature content\n").unwrap();
            let mut index = git_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = git_repo.find_tree(tree_id).unwrap();
            let parent = git_repo.head().unwrap().peel_to_commit().unwrap();
            git_repo
                .commit(
                    Some("HEAD"),
                    &sig,
                    &sig,
                    "Feature-a change",
                    &tree,
                    &[&parent],
                )
                .unwrap();
        }

        // Record feature-a's commit before sync (with the new change)
        let feature_a_before_sync = git_repo
            .find_branch("feature-a", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();

        // Create stack
        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        state.save_stack(&stack).unwrap();

        // Execute sync - should be paused by conflict
        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        let result = execute_sync(&rung_repo, &state, plan).unwrap();
        assert!(matches!(result, SyncResult::Paused { .. }));
        assert!(state.is_sync_in_progress());

        // Now abort the sync
        abort_sync(&rung_repo, &state).unwrap();

        // Verify sync state is cleared
        assert!(!state.is_sync_in_progress());

        // Verify feature-a is restored to its pre-sync commit
        let feature_a_after_abort = git_repo
            .find_branch("feature-a", git2::BranchType::Local)
            .unwrap()
            .get()
            .peel_to_commit()
            .unwrap()
            .id();

        assert_eq!(
            feature_a_before_sync, feature_a_after_abort,
            "feature-a should be restored to its pre-sync state after abort"
        );
        assert_ne!(
            feature_a_original, feature_a_after_abort,
            "feature-a should have the new commit, not the original"
        );
    }

    // === execute_sync / continue_sync / abort_sync edge cases ===

    #[test]
    fn test_execute_sync_already_synced() {
        let (temp, rung_repo, _git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let plan = SyncPlan { branches: vec![] };
        let result = execute_sync(&rung_repo, &state, plan).unwrap();
        assert!(matches!(result, SyncResult::AlreadySynced));
    }

    #[test]
    fn test_execute_sync_invalid_new_base_errors() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        let plan = SyncPlan {
            branches: vec![SyncAction {
                branch: "feature-a".to_string(),
                old_base: head.id().to_string(),
                new_base: "not-a-valid-oid".to_string(),
                parent_branch: "main".to_string(),
            }],
        };
        // The bad base can't be parsed once the branch is checked out mid-sync.
        assert!(execute_sync(&rung_repo, &state, plan).is_err());
    }

    #[test]
    fn test_execute_sync_completes() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();
        let main_branch = rung_repo.current_branch().unwrap();

        // feature-a sits on the old main tip.
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Advance main with an unrelated file so a rebase is required but clean.
        add_commit(&temp, &git_repo, "main-only.txt", "main update");

        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.as_str())).unwrap());
        state.save_stack(&stack).unwrap();

        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        assert!(!plan.is_empty());
        let result = execute_sync(&rung_repo, &state, plan).unwrap();
        match result {
            SyncResult::Complete {
                branches_rebased, ..
            } => assert_eq!(branches_rebased, 1),
            other => panic!("expected Complete, got {other:?}"),
        }
        assert!(!state.is_sync_in_progress());
    }

    #[test]
    fn test_continue_sync_after_conflict_resolution() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();
        // The `git rebase --continue` subprocess needs a committer identity and a
        // non-interactive editor. `git --version` is a portable no-op editor that
        // exists on every platform (unlike `true`, which is absent on Windows).
        {
            let mut cfg = git_repo.config().unwrap();
            cfg.set_str("user.name", "Test").unwrap();
            cfg.set_str("user.email", "test@example.com").unwrap();
            cfg.set_str("core.editor", "git --version").unwrap();
        }

        let main_branch = rung_repo.current_branch().unwrap();

        // Commit `conflict.txt` with explicit content (the shared add_commit
        // helper always writes a fixed string, which wouldn't diverge).
        let commit_conflict = |content: &str, msg: &str| {
            fs::write(temp.path().join("conflict.txt"), content).unwrap();
            let mut index = git_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = git_repo.find_tree(tree_id).unwrap();
            let parent = git_repo.head().unwrap().peel_to_commit().unwrap();
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            git_repo
                .commit(Some("HEAD"), &sig, &sig, msg, &tree, &[&parent])
                .unwrap();
        };

        commit_conflict("Original\n", "Initial");

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Diverging change on main.
        commit_conflict("Main content\n", "Main change");

        // Diverging change on feature-a.
        git_repo.set_head("refs/heads/feature-a").unwrap();
        git_repo
            .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        commit_conflict("Feature content\n", "Feature change");

        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.clone())).unwrap());
        state.save_stack(&stack).unwrap();

        let plan = create_sync_plan(&rung_repo, &stack, &main_branch).unwrap();
        let paused = execute_sync(&rung_repo, &state, plan).unwrap();
        assert!(matches!(paused, SyncResult::Paused { .. }));
        assert!(state.is_sync_in_progress());

        // Resolve the conflict and stage it via the git CLI (so the
        // `git rebase --continue` subprocess sees the resolution the same way
        // a user would — git2 index writes aren't reliably picked up mid-rebase).
        fs::write(temp.path().join("conflict.txt"), "Resolved\n").unwrap();
        let add = std::process::Command::new("git")
            .args(["add", "conflict.txt"])
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(
            add.status.success(),
            "git add failed: {}",
            String::from_utf8_lossy(&add.stderr)
        );

        let result = continue_sync(&rung_repo, &state).unwrap();
        assert!(matches!(result, SyncResult::Complete { .. }));
        assert!(!state.is_sync_in_progress());
    }

    #[test]
    fn test_continue_sync_manual_completion() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();
        let main_branch = rung_repo.current_branch().unwrap();

        // feature-a already rests on main's tip (parent is an ancestor).
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        let mut stack = Stack::new();
        stack.add_branch(StackBranch::try_new("feature-a", Some(main_branch.as_str())).unwrap());
        state.save_stack(&stack).unwrap();

        // Simulate a paused sync whose rebase was finished manually: state is
        // saved but no rebase is in progress.
        let backup_id = state
            .create_backup(&[("feature-a", &head.id().to_string())])
            .unwrap();
        let sync_state = crate::state::SyncState::new(backup_id, vec!["feature-a".to_string()]);
        state.save_sync_state(&sync_state).unwrap();

        let result = continue_sync(&rung_repo, &state).unwrap();
        match result {
            SyncResult::Complete {
                branches_rebased, ..
            } => assert_eq!(branches_rebased, 1),
            other => panic!("expected Complete, got {other:?}"),
        }
        assert!(!state.is_sync_in_progress());
    }

    #[test]
    fn test_abort_sync_invalid_backup_sha_errors() {
        let (temp, rung_repo, git_repo) = init_test_repo();
        let state = State::new(temp.path()).unwrap();
        state.init().unwrap();

        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        git_repo.branch("feature-a", &head, false).unwrap();

        // Backup holds an unparseable commit sha.
        let backup_id = state
            .create_backup(&[("feature-a", "not-a-valid-sha")])
            .unwrap();
        let sync_state = crate::state::SyncState::new(backup_id, vec!["feature-a".to_string()]);
        state.save_sync_state(&sync_state).unwrap();

        assert!(abort_sync(&rung_repo, &state).is_err());
    }

    // === Cascading a rebase through the stack (#271) ===

    struct StackFixture {
        temp: TempDir,
        repo: rung_git::Repository,
        git: git2::Repository,
        state: State,
        stack: Stack,
        main: String,
    }

    impl StackFixture {
        /// Commit `shared.txt` to main, then stack one single-commit branch per
        /// `(branch, file)` pair, each writing its own name to its file.
        fn new(branches: &[(&str, &str)]) -> Self {
            let (temp, repo, git) = init_test_repo();
            // The rebase subprocess needs a committer identity, and `git --version`
            // is an editor that exists on every platform.
            {
                let mut cfg = git.config().unwrap();
                cfg.set_str("user.name", "Test").unwrap();
                cfg.set_str("user.email", "test@example.com").unwrap();
                cfg.set_str("core.editor", "git --version").unwrap();
            }
            let state = State::new(temp.path()).unwrap();
            state.init().unwrap();

            let main = repo.current_branch().unwrap();
            commit_file(&temp, &git, "shared.txt", "base\n", "Add shared");

            let mut stack = Stack::new();
            let mut parent = main.clone();
            for (branch, file) in branches {
                repo.create_branch(branch).unwrap();
                repo.checkout(branch).unwrap();
                commit_file(&temp, &git, file, &format!("{branch}\n"), branch);
                stack.add_branch(StackBranch::try_new(*branch, Some(parent)).unwrap());
                parent = (*branch).to_string();
            }
            state.save_stack(&stack).unwrap();

            Self {
                temp,
                repo,
                git,
                state,
                stack,
                main,
            }
        }

        fn commit_on(&self, branch: &str, file: &str, content: &str, message: &str) {
            self.git.set_head(&format!("refs/heads/{branch}")).unwrap();
            self.git
                .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
                .unwrap();
            commit_file(&self.temp, &self.git, file, content, message);
        }

        fn plan(&self) -> SyncPlan {
            create_sync_plan(&self.repo, &self.stack, &self.main).unwrap()
        }

        fn sync(&self) -> SyncResult {
            execute_sync(&self.repo, &self.state, self.plan()).unwrap()
        }

        /// Assert every branch contains its parent's tip, and that main..top is
        /// exactly `commits` long.
        fn assert_stacked(&self, commits: usize) {
            let mut top = self.main.as_str();
            for branch in &self.stack.branches {
                let parent = branch.parent.as_deref().unwrap();
                let parent_tip = self.repo.branch_commit(parent).unwrap();
                let tip = self.repo.branch_commit(&branch.name).unwrap();
                assert_eq!(
                    self.repo.merge_base(parent_tip, tip).unwrap(),
                    parent_tip,
                    "{} is not on the tip of {parent}",
                    branch.name
                );
                top = branch.name.as_str();
            }
            let main_tip = self.repo.branch_commit(&self.main).unwrap();
            let top_tip = self.repo.branch_commit(top).unwrap();
            let count = self.repo.count_commits_between(main_tip, top_tip).unwrap();
            assert_eq!(count, commits, "commits in {}..{top}", self.main);
        }
    }

    #[test]
    fn test_sync_moves_whole_stack_in_one_pass() {
        let fx = StackFixture::new(&[
            ("feature-a", "a.txt"),
            ("feature-b", "b.txt"),
            ("feature-c", "c.txt"),
        ]);
        fx.commit_on(&fx.main, "main.txt", "main\n", "Main moves");

        assert!(matches!(fx.sync(), SyncResult::Complete { .. }));

        fx.assert_stacked(3);
    }

    #[test]
    fn test_sync_moves_child_when_parent_gained_a_commit() {
        let fx = StackFixture::new(&[("feature-a", "a.txt"), ("feature-b", "b.txt")]);
        fx.commit_on("feature-a", "a2.txt", "a2\n", "Second commit on feature-a");
        fx.commit_on(&fx.main, "main.txt", "main\n", "Main moves");

        assert!(matches!(fx.sync(), SyncResult::Complete { .. }));

        fx.assert_stacked(3);
    }

    #[test]
    fn test_continue_sync_moves_children_after_parent_resolution() {
        let fx = StackFixture::new(&[
            ("feature-a", "shared.txt"),
            ("feature-b", "b.txt"),
            ("feature-c", "c.txt"),
        ]);
        fx.commit_on(&fx.main, "shared.txt", "main\n", "Main edits shared");

        match fx.sync() {
            SyncResult::Paused { at_branch, .. } => assert_eq!(at_branch, "feature-a"),
            other => panic!("expected Paused, got {other:?}"),
        }

        // Neither side's content, so feature-a's old commit no longer applies cleanly.
        fs::write(fx.temp.path().join("shared.txt"), "resolved\n").unwrap();
        let add = std::process::Command::new("git")
            .args(["add", "shared.txt"])
            .current_dir(fx.temp.path())
            .output()
            .unwrap();
        assert!(add.status.success());

        // `rung sync --continue` is a new process, so it opens the repository afresh.
        let repo = rung_git::Repository::open(fx.temp.path()).unwrap();
        let result = continue_sync(&repo, &fx.state).unwrap();
        assert!(
            matches!(result, SyncResult::Complete { .. }),
            "expected Complete, got {result:?}"
        );
        fx.assert_stacked(3);
    }

    #[test]
    fn test_continue_sync_keeps_child_rebased_by_hand() {
        let fx = StackFixture::new(&[("feature-a", "shared.txt"), ("feature-b", "b.txt")]);
        let old_a = fx.repo.branch_commit("feature-a").unwrap();
        fx.commit_on(&fx.main, "shared.txt", "main\n", "Main edits shared");
        fx.commit_on(
            &fx.main,
            "shared.txt",
            "main 2\n",
            "Main edits shared again",
        );
        assert!(matches!(fx.sync(), SyncResult::Paused { .. }));

        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(fx.temp.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed: {out:?}");
        };
        fs::write(fx.temp.path().join("shared.txt"), "resolved\n").unwrap();
        git(&["add", "shared.txt"]);
        git(&["rebase", "--continue"]);
        git(&["checkout", "feature-b"]);
        git(&["rebase", "--onto", "feature-a", &old_a.to_string()]);
        let by_hand = fx.repo.branch_commit("feature-b").unwrap();

        let repo = rung_git::Repository::open(fx.temp.path()).unwrap();
        let result = continue_sync(&repo, &fx.state).unwrap();
        assert!(
            matches!(result, SyncResult::Complete { .. }),
            "expected Complete, got {result:?}"
        );
        assert_eq!(repo.branch_commit("feature-b").unwrap(), by_hand);
        fx.assert_stacked(2);
    }

    /// Predicted conflicts as (branch, parent, commit summaries, files).
    fn predicted(fx: &StackFixture) -> Vec<(String, String, Vec<String>, Vec<String>)> {
        predict_sync_conflicts(&fx.repo, &fx.plan())
            .unwrap()
            .branches
            .iter()
            .map(|b| {
                (
                    b.branch.clone(),
                    b.onto.clone(),
                    b.conflicts
                        .iter()
                        .map(|c| c.commit_summary.clone())
                        .collect(),
                    b.conflicting_files()
                        .into_iter()
                        .map(String::from)
                        .collect(),
                )
            })
            .collect()
    }

    /// The only conflict is feature-b's own commit, on `shared.txt`.
    fn feature_b_conflict() -> Vec<(String, String, Vec<String>, Vec<String>)> {
        vec![(
            "feature-b".to_string(),
            "feature-a".to_string(),
            vec!["feature-b".to_string()],
            vec!["shared.txt".to_string()],
        )]
    }

    #[test]
    fn test_predict_conflict_two_levels_down() {
        let fx = StackFixture::new(&[("feature-a", "a.txt"), ("feature-b", "shared.txt")]);
        fx.commit_on(&fx.main, "shared.txt", "main\n", "Main edits shared");

        assert_eq!(predicted(&fx), feature_b_conflict());
    }

    #[test]
    fn test_predict_conflict_with_commit_parent_gained() {
        let fx = StackFixture::new(&[("feature-a", "a.txt"), ("feature-b", "shared.txt")]);
        fx.commit_on(
            "feature-a",
            "shared.txt",
            "a2\n",
            "Second commit on feature-a",
        );
        fx.commit_on(&fx.main, "main.txt", "main\n", "Main moves");

        assert_eq!(predicted(&fx), feature_b_conflict());
    }
}
