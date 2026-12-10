//! `rung skill`: install the rung agent skill for coding agents.

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Args, Subcommand};
use rung_git::Repository;
use serde::Serialize;

use crate::output;
use crate::services::skill::{self, Agent, Scope, SkillEnv};

/// `rung skill` subcommands.
#[derive(Subcommand)]
pub enum SkillCommand {
    /// Install the skill for a coding agent.
    ///
    /// Re-running replaces the installed copy, so run it again after
    /// `rung update` to refresh the skill.
    Install(Target),

    /// Remove an installed skill.
    Uninstall(Target),

    /// Print the skill to stdout, for agents without a known install location.
    Show,
}

/// Where to install or remove the skill.
#[derive(Args)]
#[command(group(
    clap::ArgGroup::new("destination")
        .required(true)
        .args(["agent", "path"])
))]
pub struct Target {
    /// Agent to install for.
    #[arg(long, value_enum)]
    agent: Option<Agent>,

    /// Use the current repository instead of the user's agent config,
    /// so everyone who clones the repository gets the skill.
    #[arg(long, requires = "agent")]
    project: bool,

    /// Skills directory for any other agent; the skill goes in `<path>/rung/`.
    #[arg(long, conflicts_with_all = ["agent", "project"])]
    path: Option<PathBuf>,
}

#[derive(Serialize)]
struct InstallOutput<'a> {
    path: &'a Path,
    files: &'a [PathBuf],
}

#[derive(Serialize)]
struct UninstallOutput<'a> {
    path: &'a Path,
    removed: bool,
}

/// Run a `rung skill` subcommand.
pub fn run(command: &SkillCommand, json: bool) -> Result<()> {
    match command {
        SkillCommand::Install(target) => install(target, json),
        SkillCommand::Uninstall(target) => uninstall(target, json),
        SkillCommand::Show => {
            print!("{}", skill::render());
            Ok(())
        }
    }
}

fn install(target: &Target, json: bool) -> Result<()> {
    let dir = resolve(target)?;
    let (path, files) = skill::install(&dir)?;

    if json {
        let out = InstallOutput {
            path: &path,
            files: &files,
        };
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        output::success(&format!("Installed rung skill to {}", path.display()));
    }
    Ok(())
}

fn uninstall(target: &Target, json: bool) -> Result<()> {
    let dir = resolve(target)?;
    let skill_dir = dir.join(skill::SKILL_NAME);
    let removed = skill::uninstall(&dir)?.is_some();

    if json {
        let out = UninstallOutput {
            path: &skill_dir,
            removed,
        };
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if removed {
        output::success(&format!("Removed rung skill from {}", skill_dir.display()));
    } else {
        output::info(&format!(
            "No rung skill installed at {}",
            skill_dir.display()
        ));
    }
    Ok(())
}

/// The skills directory selected by `--agent`/`--project` or `--path`.
fn resolve(target: &Target) -> Result<PathBuf> {
    if let Some(path) = &target.path {
        return Ok(path.clone());
    }
    // clap's ArgGroup guarantees one of --agent or --path.
    let agent = target
        .agent
        .ok_or_else(|| anyhow::anyhow!("--agent or --path is required"))?;

    let (scope, repo_root) = if target.project {
        let root = Repository::open_current()
            .ok()
            .and_then(|repo| repo.workdir().map(Path::to_path_buf));
        (Scope::Project, root)
    } else {
        (Scope::User, None)
    };

    Ok(skill::skills_dir(
        agent,
        scope,
        &SkillEnv::from_process(),
        repo_root.as_deref(),
    )?)
}
