//! Agent skill installation.
//!
//! The rung skill teaches coding agents to drive rung non-interactively. Its
//! files are embedded in the binary so installs work offline and match the
//! installed rung version.

use std::fs;
use std::path::{Path, PathBuf};

use clap::ValueEnum;

/// Directory name of the installed skill.
pub const SKILL_NAME: &str = "rung";

/// Files that make up the skill, as (path relative to the skill directory, contents).
pub const SKILL_FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../skills/rung/SKILL.md")),
    (
        "references/commands.md",
        include_str!("../../skills/rung/references/commands.md"),
    ),
];

/// Coding agents with a known skills location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agent {
    /// Claude Code.
    Claude,
    /// Codex CLI.
    Codex,
    /// opencode.
    Opencode,
}

/// Where a skill is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The user's agent configuration, shared by every repository.
    User,
    /// The current repository, shared with everyone who clones it.
    Project,
}

/// Environment values that decide user-level skill locations.
#[derive(Debug, Clone, Default)]
pub struct SkillEnv {
    /// The user's home directory.
    pub home: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`, if set.
    pub xdg_config_home: Option<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`, if set.
    pub claude_config_dir: Option<PathBuf>,
}

impl SkillEnv {
    /// Read the values from the process environment.
    #[must_use]
    pub fn from_process() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            home: std::env::home_dir(),
            xdg_config_home: var("XDG_CONFIG_HOME"),
            claude_config_dir: var("CLAUDE_CONFIG_DIR"),
        }
    }
}

/// Errors from resolving, installing, or removing the skill.
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    /// The home directory could not be determined.
    #[error("could not determine the home directory; use --path <dir> instead")]
    NoHome,

    /// A project-level install was requested outside a repository.
    #[error("not inside a git repository; --project installs into the repository root")]
    NoRepository,

    /// The target directory exists but is not a rung skill.
    #[error("{0} exists and is not a rung skill; remove it or choose another --path")]
    NotRungSkill(PathBuf),

    /// A filesystem operation failed.
    #[error("{path}: {source}")]
    Io {
        /// The path being written or removed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
}

type Result<T> = std::result::Result<T, SkillError>;

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> SkillError + '_ {
    move |source| SkillError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Resolve the skills directory (the parent of the `rung/` skill directory) for
/// an agent and scope.
///
/// # Errors
/// Returns [`SkillError::NoHome`] for a user install without a home directory,
/// or [`SkillError::NoRepository`] for a project install without a repository root.
pub fn skills_dir(
    agent: Agent,
    scope: Scope,
    env: &SkillEnv,
    repo_root: Option<&Path>,
) -> Result<PathBuf> {
    match scope {
        Scope::Project => {
            let root = repo_root.ok_or(SkillError::NoRepository)?;
            let relative = match agent {
                Agent::Claude => ".claude/skills",
                Agent::Codex => ".agents/skills",
                Agent::Opencode => ".opencode/skills",
            };
            Ok(root.join(relative))
        }
        Scope::User => {
            let home = || env.home.clone().ok_or(SkillError::NoHome);
            Ok(match agent {
                Agent::Claude => env
                    .claude_config_dir
                    .clone()
                    .map_or_else(|| home().map(|h| h.join(".claude")), Ok)?
                    .join("skills"),
                // Codex documents ~/.agents/skills; CODEX_HOME only moves its
                // deprecated `$CODEX_HOME/skills` location.
                Agent::Codex => home()?.join(".agents").join("skills"),
                Agent::Opencode => env
                    .xdg_config_home
                    .clone()
                    .map_or_else(|| home().map(|h| h.join(".config")), Ok)?
                    .join("opencode")
                    .join("skills"),
            })
        }
    }
}

/// Whether `dir` holds a rung skill.
fn is_rung_skill(dir: &Path) -> bool {
    fs::read_to_string(dir.join("SKILL.md")).is_ok_and(|content| declares_rung(&content))
}

/// Whether `SKILL.md` has a closed frontmatter block whose first key is `name: rung`.
///
/// Only the first key is trusted: before it no YAML scalar can be open, so a
/// multi-line value elsewhere cannot pass for the name. Anything else is
/// treated as someone else's skill and left alone.
fn declares_rung(content: &str) -> bool {
    let mut lines = content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end);
    if lines.next() != Some("---") {
        return false;
    }
    let names_rung = lines
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .and_then(|line| line.strip_prefix("name:"))
        .is_some_and(|value| value.trim().trim_matches(['"', '\'']) == SKILL_NAME);
    names_rung && lines.any(|line| line == "---")
}

/// Write the skill into `<skills_dir>/rung/`, replacing an earlier rung install.
///
/// Returns the skill directory and the files written.
///
/// # Errors
/// Returns [`SkillError::NotRungSkill`] if the target exists but is not a rung
/// skill, or [`SkillError::Io`] if a write fails.
pub fn install(skills_dir: &Path) -> Result<(PathBuf, Vec<PathBuf>)> {
    let target = skills_dir.join(SKILL_NAME);
    if target.exists() && !is_rung_skill(&target) {
        return Err(SkillError::NotRungSkill(target));
    }

    // Write a complete copy beside the target first, so a failed write never
    // leaves a partial skill in place of a working one.
    let staging = skills_dir.join(format!(".{SKILL_NAME}.tmp-{}", std::process::id()));
    if let Err(err) = write_files(&staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }
    if target.exists() {
        fs::remove_dir_all(&target).map_err(io_err(&target))?;
    }
    fs::rename(&staging, &target).map_err(io_err(&target))?;

    let written = SKILL_FILES
        .iter()
        .map(|(relative, _)| target.join(relative))
        .collect();
    Ok((target, written))
}

fn write_files(dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(io_err(dir))?;
    }
    for (relative, contents) in SKILL_FILES {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        fs::write(&path, contents).map_err(io_err(&path))?;
    }
    Ok(())
}

/// Remove `<skills_dir>/rung/`.
///
/// Returns the removed directory, or `None` if nothing was installed there.
///
/// # Errors
/// Returns [`SkillError::NotRungSkill`] if the directory is not a rung skill,
/// or [`SkillError::Io`] if removal fails.
pub fn uninstall(skills_dir: &Path) -> Result<Option<PathBuf>> {
    let target = skills_dir.join(SKILL_NAME);
    if !target.exists() {
        return Ok(None);
    }
    if !is_rung_skill(&target) {
        return Err(SkillError::NotRungSkill(target));
    }
    fs::remove_dir_all(&target).map_err(io_err(&target))?;
    Ok(Some(target))
}

/// The whole skill as one document, for `rung skill show`.
#[must_use]
pub fn render() -> String {
    let mut out = String::new();
    for (i, (relative, contents)) in SKILL_FILES.iter().enumerate() {
        if i > 0 {
            out.push_str("\n<!-- ");
            out.push_str(relative);
            out.push_str(" -->\n\n");
        }
        out.push_str(contents);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use tempfile::TempDir;

    /// Read a top-level `key: value` from a `SKILL.md` YAML frontmatter block.
    fn frontmatter_value(content: &str, key: &str) -> Option<String> {
        let mut lines = content
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim_end);
        if lines.next()? != "---" {
            return None;
        }
        let mut value = None;
        for line in lines {
            if line == "---" {
                return value;
            }
            // Indented lines belong to a nested mapping, not the top level.
            if value.is_none()
                && let Some((k, v)) = line.split_once(':')
                && k.trim_end() == key
            {
                value = Some(v.trim().trim_matches(['"', '\'']).to_string());
            }
        }
        None
    }

    fn env_with_home(home: &str) -> SkillEnv {
        SkillEnv {
            home: Some(PathBuf::from(home)),
            ..SkillEnv::default()
        }
    }

    #[test]
    fn user_dirs_default_to_home() {
        let env = env_with_home("/h");
        let dir = |agent| skills_dir(agent, Scope::User, &env, None).unwrap();
        assert_eq!(dir(Agent::Claude), PathBuf::from("/h/.claude/skills"));
        assert_eq!(dir(Agent::Codex), PathBuf::from("/h/.agents/skills"));
        assert_eq!(
            dir(Agent::Opencode),
            PathBuf::from("/h/.config/opencode/skills")
        );
    }

    #[test]
    fn user_dirs_honor_env_overrides() {
        let env = SkillEnv {
            home: Some(PathBuf::from("/h")),
            xdg_config_home: Some(PathBuf::from("/xdg")),
            claude_config_dir: Some(PathBuf::from("/claude")),
        };
        let dir = |agent| skills_dir(agent, Scope::User, &env, None).unwrap();
        assert_eq!(dir(Agent::Claude), PathBuf::from("/claude/skills"));
        assert_eq!(dir(Agent::Codex), PathBuf::from("/h/.agents/skills"));
        assert_eq!(dir(Agent::Opencode), PathBuf::from("/xdg/opencode/skills"));
    }

    #[test]
    fn env_override_works_without_home() {
        let env = SkillEnv {
            xdg_config_home: Some(PathBuf::from("/xdg")),
            ..SkillEnv::default()
        };
        assert_eq!(
            skills_dir(Agent::Opencode, Scope::User, &env, None).unwrap(),
            PathBuf::from("/xdg/opencode/skills")
        );
        assert!(matches!(
            skills_dir(Agent::Codex, Scope::User, &env, None),
            Err(SkillError::NoHome)
        ));
    }

    #[test]
    fn project_dirs_are_relative_to_repo_root() {
        let env = SkillEnv::default();
        let root = Path::new("/repo");
        let dir = |agent| skills_dir(agent, Scope::Project, &env, Some(root)).unwrap();
        assert_eq!(dir(Agent::Claude), PathBuf::from("/repo/.claude/skills"));
        assert_eq!(dir(Agent::Codex), PathBuf::from("/repo/.agents/skills"));
        assert_eq!(
            dir(Agent::Opencode),
            PathBuf::from("/repo/.opencode/skills")
        );
    }

    #[test]
    fn project_scope_requires_repo() {
        assert!(matches!(
            skills_dir(Agent::Claude, Scope::Project, &SkillEnv::default(), None),
            Err(SkillError::NoRepository)
        ));
    }

    #[test]
    fn install_writes_every_file() {
        let temp = TempDir::new().unwrap();
        let (target, written) = install(temp.path()).unwrap();

        assert_eq!(target, temp.path().join("rung"));
        assert_eq!(written.len(), SKILL_FILES.len());
        for (relative, contents) in SKILL_FILES {
            assert_eq!(
                fs::read_to_string(target.join(relative)).unwrap(),
                *contents
            );
        }
    }

    #[test]
    fn declares_rung_needs_first_key_and_closed_block() {
        assert!(declares_rung("---\nname: rung\ndescription: x\n---\n"));
        assert!(declares_rung(
            "\u{feff}---\r\n# c\r\n\r\nname: \"rung\"\r\n---\r\n"
        ));
        assert!(!declares_rung("---\nname: other\n---\n"));
        assert!(!declares_rung(
            "---\nmetadata:\n  name: rung\nname: other\n---\n"
        ));
        assert!(!declares_rung(
            "---\ndescription: \"first\nname: rung\nlast\"\nname: other\n---\n"
        ));
        assert!(!declares_rung("name: rung\n"));
        assert!(!declares_rung("---\nname: rung\n"));
        assert!(!declares_rung("---\nname: rung\ndescription: x\n"));
    }

    #[test]
    fn install_leaves_no_staging_directory() {
        let dir = TempDir::new().unwrap();
        install(dir.path()).unwrap();
        install(dir.path()).unwrap();
        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [SKILL_NAME]);
    }

    #[test]
    fn install_replaces_previous_install() {
        let temp = TempDir::new().unwrap();
        let (target, _) = install(temp.path()).unwrap();
        let stale = target.join("references/old.md");
        fs::write(&stale, "stale").unwrap();

        install(temp.path()).unwrap();

        assert!(!stale.exists());
        assert!(target.join("SKILL.md").exists());
    }

    #[test]
    fn install_refuses_to_overwrite_other_directory() {
        let temp = TempDir::new().unwrap();
        let other = temp.path().join("rung");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("notes.txt"), "mine").unwrap();

        assert!(matches!(
            install(temp.path()),
            Err(SkillError::NotRungSkill(_))
        ));
        assert!(other.join("notes.txt").exists());
    }

    #[test]
    fn uninstall_removes_install() {
        let temp = TempDir::new().unwrap();
        let (target, _) = install(temp.path()).unwrap();

        assert_eq!(uninstall(temp.path()).unwrap(), Some(target.clone()));
        assert!(!target.exists());
        assert_eq!(uninstall(temp.path()).unwrap(), None);
    }

    #[test]
    fn uninstall_refuses_other_directory() {
        let temp = TempDir::new().unwrap();
        fs::create_dir_all(temp.path().join("rung")).unwrap();

        assert!(matches!(
            uninstall(temp.path()),
            Err(SkillError::NotRungSkill(_))
        ));
        assert!(temp.path().join("rung").exists());
    }

    #[test]
    fn frontmatter_is_valid() {
        let skill = SKILL_FILES[0].1;
        assert_eq!(
            frontmatter_value(skill, "name").as_deref(),
            Some(SKILL_NAME)
        );

        let description = frontmatter_value(skill, "description").unwrap();
        assert!(!description.is_empty());
        assert!(
            description.len() <= 1024,
            "description exceeds 1024 characters"
        );
    }

    #[test]
    fn frontmatter_value_handles_missing_block() {
        assert_eq!(frontmatter_value("# no frontmatter", "name"), None);
        assert_eq!(frontmatter_value("---\nname: x\n", "name"), None);
        assert_eq!(
            frontmatter_value("---\nname: \"quoted\"\n---\n", "name").as_deref(),
            Some("quoted")
        );
        assert_eq!(
            frontmatter_value("\u{feff}---\r\nname: crlf\r\n---\r\n", "name").as_deref(),
            Some("crlf")
        );
        assert_eq!(
            frontmatter_value("---\nmetadata:\n  name: rung\nname: other\n---\n", "name")
                .as_deref(),
            Some("other")
        );
        assert_eq!(
            frontmatter_value("---\nmetadata:\n  name: rung\n---\n", "name"),
            None
        );
    }

    #[test]
    fn render_includes_every_file() {
        let rendered = render();
        for (relative, contents) in SKILL_FILES {
            assert!(rendered.contains(contents.trim()), "missing {relative}");
        }
    }

    /// Every `rung <command> --flag` written in the skill must exist in the CLI.
    #[test]
    fn skill_only_references_real_commands_and_flags() {
        let cli = crate::commands::Cli::command();
        let mut problems = Vec::new();

        for (file, contents) in SKILL_FILES {
            for snippet in code_snippets(contents) {
                for (command, flags) in rung_invocations(&snippet) {
                    let Some(sub) = cli.find_subcommand(&command) else {
                        problems.push(format!("{file}: unknown command `rung {command}`"));
                        continue;
                    };
                    for flag in flags {
                        if !has_flag(&cli, sub, &flag) {
                            problems.push(format!("{file}: `rung {command}` has no flag `{flag}`"));
                        }
                    }
                }
            }
        }

        assert!(
            problems.is_empty(),
            "skill drifted from the CLI:\n{}",
            problems.join("\n")
        );
    }

    /// Inline code spans and fenced code-block lines from markdown.
    fn code_snippets(markdown: &str) -> Vec<String> {
        let mut snippets = Vec::new();
        let mut in_fence = false;
        for line in markdown.lines() {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            let spans = line.split('`').skip(1).step_by(2);
            if in_fence {
                snippets.push(line.split('#').next().unwrap_or_default().to_string());
            } else if line.trim_start().starts_with('|') {
                // A table row: its flag cells belong to the row's command.
                let (flags, words): (Vec<&str>, Vec<&str>) =
                    spans.partition(|span| span.starts_with('-'));
                let flags = flags.join(" ");
                snippets.extend(words.into_iter().map(|span| {
                    if span.starts_with("rung ") {
                        format!("{span} {flags}")
                    } else {
                        span.to_string()
                    }
                }));
            } else {
                snippets.extend(spans.map(str::to_string));
            }
        }
        snippets
    }

    /// `(subcommand, flags)` for every `rung <subcommand> ...` in a snippet.
    fn rung_invocations(snippet: &str) -> Vec<(String, Vec<String>)> {
        let mut found = Vec::new();
        let mut tokens = snippet.split_whitespace().peekable();
        while let Some(token) = tokens.next() {
            if token != "rung" {
                continue;
            }
            let Some(command) = tokens.peek() else {
                continue;
            };
            if command.starts_with('-') || !command.chars().all(|c| c.is_ascii_lowercase()) {
                continue;
            }
            let command = (*command).to_string();
            tokens.next();

            let mut flags = Vec::new();
            while let Some(next) = tokens.peek() {
                if matches!(*next, "&&" | "||" | "|" | ";" | "rung") {
                    break;
                }
                let next = tokens.next().unwrap_or_default();
                for part in next.split('/') {
                    let flag = part.split(['=', ',', ')']).next().unwrap_or_default();
                    if flag.starts_with('-') && flag.len() > 1 && flag != "--" {
                        flags.push(flag.to_string());
                    }
                }
            }
            found.push((command, flags));
        }
        found
    }

    fn has_flag(cli: &clap::Command, sub: &clap::Command, flag: &str) -> bool {
        let matches = |arg: &clap::Arg| {
            flag.strip_prefix("--").map_or_else(
                || {
                    flag.strip_prefix('-')
                        .and_then(|s| s.chars().next())
                        .is_some_and(|short| arg.get_short() == Some(short))
                },
                |long| arg.get_long() == Some(long),
            )
        };
        matches!(flag, "--help" | "-h" | "--version" | "-V")
            || sub.get_arguments().any(matches)
            || cli.get_arguments().any(|a| a.is_global_set() && matches(a))
    }
}
