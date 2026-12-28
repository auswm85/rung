//! Git operations for the absorb command.
//!
//! Provides diff parsing, blame queries, and fixup commit creation.

use crate::Repository;
use crate::error::{Error, Result};
use crate::traits::AbsorbOps;
use git2::Oid;
use std::io::Write;

/// A hunk of changes from a staged diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Staged file path relative to repository root.
    pub file_path: String,
    /// Path at HEAD when the staged file was renamed.
    pub old_file_path: Option<String>,
    /// Starting line in the original file (1-indexed, before changes).
    pub old_start: u32,
    /// Number of lines in the original file.
    pub old_lines: u32,
    /// Starting line in the new file (1-indexed, after changes).
    pub new_start: u32,
    /// Number of lines in the new file.
    pub new_lines: u32,
    /// The actual diff content (context + changes).
    pub content: String,
    /// Whether this hunk is from a newly created file.
    pub is_new_file: bool,
}

/// Result of a blame query for a line range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameResult {
    /// The commit that last modified this line range.
    pub commit: Oid,
    /// Short commit message (first line).
    pub message: String,
    /// The commit is a shallow-clone boundary (listed in `.git/shallow`).
    ///
    /// Blame gives such a commit every line whose real owner was not fetched,
    /// so it may not be the commit that last changed these lines.
    pub shallow: bool,
}

impl Repository {
    /// Get the staged diff as a list of hunks.
    ///
    /// Parses `git diff --cached` output to extract individual hunks
    /// with file paths and line ranges.
    ///
    /// # Errors
    /// Returns error if git diff fails or output cannot be parsed.
    pub fn staged_diff_hunks(&self) -> Result<Vec<Hunk>> {
        Ok(parse_diff_hunks(&self.staged_patch()?))
    }

    fn staged_patch(&self) -> Result<String> {
        let workdir = self.workdir().ok_or(Error::NotARepository)?;

        let output = std::process::Command::new("git")
            .args([
                "-c",
                "core.quotePath=true",
                "diff",
                "--cached",
                "-U0",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
            ])
            .current_dir(workdir)
            .output()
            .map_err(|e| Error::Git2(git2::Error::from_str(&e.to_string())))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(Error::Git2(git2::Error::from_str(&stderr)));
        }

        // Never let two different byte sequences match via replacement characters.
        String::from_utf8(output.stdout)
            .map_err(|_| git2::Error::from_str("staged patch is not valid UTF-8").into())
    }

    /// Query git blame for a specific line range in a file at HEAD.
    ///
    /// Returns the commits that last modified lines in the given range.
    /// Staged diff old-side line numbers refer to this revision.
    ///
    /// # Errors
    /// Returns error if blame fails or commit cannot be found.
    pub fn blame_lines(&self, file_path: &str, start: u32, end: u32) -> Result<Vec<BlameResult>> {
        let workdir = self.workdir().ok_or(Error::NotARepository)?;

        // Porcelain output gives every line's full commit hash, boundary
        // (root) commits included, with the boundary marker on a line of its own.
        let line_range = format!("{start},{end}");
        let output = std::process::Command::new("git")
            .args([
                "blame",
                "--porcelain",
                "-L",
                &line_range,
                "HEAD",
                "--",
                file_path,
            ])
            .current_dir(workdir)
            .output()
            .map_err(|e| Error::Git2(git2::Error::from_str(&e.to_string())))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(Error::Git2(git2::Error::from_str(&stderr)));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        self.parse_blame_output(&stdout)
    }

    /// Create a fixup commit targeting the specified commit.
    ///
    /// Use a temporary index so unselected changes stay staged after HEAD advances.
    /// Staged changes must exist before calling this.
    ///
    /// # Errors
    /// Returns error if commit creation fails.
    pub fn create_fixup_commit(&self, target: Oid, hunks: &[&Hunk]) -> Result<Oid> {
        let workdir = self.workdir().ok_or(Error::NotARepository)?;

        if self.state() != git2::RepositoryState::Clean {
            return Err(git2::Error::from_str(
                "cannot absorb during a merge or other Git operation",
            )
            .into());
        }
        let base = self.inner().head()?.peel_to_commit()?.id().to_string();
        let temp = tempfile::tempdir()?;
        let index = temp.path().join("index");
        let patch = temp.path().join("mapped.patch");
        std::fs::write(&patch, selected_patch(&self.staged_patch()?, hunks)?)?;

        let run = |git: &mut std::process::Command| -> Result<()> {
            let output = git
                .current_dir(workdir)
                .env("GIT_INDEX_FILE", &index)
                .output()?;
            if !output.status.success() {
                return Err(git2::Error::from_str(&String::from_utf8_lossy(&output.stderr)).into());
            }
            Ok(())
        };

        let git = || std::process::Command::new("git");
        run(git().args(["read-tree", &base]))?;
        run(git().args([
            "apply",
            "--cached",
            "--unidiff-zero",
            "--whitespace=nowarn",
            patch
                .to_str()
                .ok_or_else(|| git2::Error::from_str("invalid temporary path"))?,
        ]))?;
        // A private detached HEAD lets git commit run hooks and signing
        // without using a concurrent branch update as the fixup's parent.
        let head = temp.path().join("HEAD");
        std::fs::write(&head, format!("{base}\n"))?;
        run(git()
            .env("GIT_DIR", temp.path())
            .env("GIT_COMMON_DIR", self.inner().commondir())
            .env("GIT_WORK_TREE", workdir)
            .args(["commit", "--fixup", &target.to_string()]))?;

        let commit = std::fs::read_to_string(head)?;
        let oid = Oid::from_str(commit.trim())?;
        // Publish only if the tip still matches the tree we started from.
        run(git().args([
            "update-ref",
            "-m",
            "rung absorb",
            "HEAD",
            commit.trim(),
            &base,
        ]))?;
        Ok(oid)
    }

    /// Parse `git blame --porcelain` output into `BlameResult` items, one per commit.
    ///
    /// Boundary commits (the repository's root commit, marked `^` in the default
    /// format) are kept, so the planner can see that they own a line and reject it.
    fn parse_blame_output(&self, output: &str) -> Result<Vec<BlameResult>> {
        let mut results = Vec::new();
        let mut seen_commits = std::collections::HashSet::new();
        let shallow = self.shallow_commits()?;

        for sha in output.lines().filter_map(porcelain_header_sha) {
            // Skip if we've already seen this commit
            if !seen_commits.insert(sha) {
                continue;
            }

            let oid = Oid::from_str(sha)
                .map_err(|e| Error::Git2(git2::Error::from_str(&e.to_string())))?;

            // Get commit message
            let commit = self.find_commit(oid)?;
            let message = commit
                .message()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .to_string();

            results.push(BlameResult {
                commit: oid,
                message,
                shallow: shallow.contains(&oid),
            });
        }

        Ok(results)
    }

    /// Commits listed in `.git/shallow`, the boundary of a shallow clone.
    ///
    /// Empty for a repository with complete history.
    fn shallow_commits(&self) -> Result<std::collections::HashSet<Oid>> {
        let path = self.inner().commondir().join("shallow");
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(std::collections::HashSet::new());
            }
            Err(e) => return Err(e.into()),
        };
        contents
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                Oid::from_str(line).map_err(|e| Error::Git2(git2::Error::from_str(&e.to_string())))
            })
            .collect()
    }

    /// Check if a commit is an ancestor of another commit.
    ///
    /// Returns true if `ancestor` is reachable from `descendant`.
    ///
    /// # Errors
    /// Returns error if the check fails.
    pub fn is_ancestor(&self, ancestor: Oid, descendant: Oid) -> Result<bool> {
        Ok(self.inner().graph_descendant_of(descendant, ancestor)?)
    }
}

impl AbsorbOps for Repository {
    fn staged_diff_hunks(&self) -> Result<Vec<Hunk>> {
        Self::staged_diff_hunks(self)
    }

    fn blame_lines(&self, file_path: &str, start: u32, end: u32) -> Result<Vec<BlameResult>> {
        Self::blame_lines(self, file_path, start, end)
    }

    fn is_ancestor(&self, ancestor: Oid, descendant: Oid) -> Result<bool> {
        Self::is_ancestor(self, ancestor, descendant)
    }

    fn create_fixup_commit(&self, target: Oid, hunks: &[&Hunk]) -> Result<Oid> {
        Self::create_fixup_commit(self, target, hunks)
    }
}

/// Keep the original content bytes (including rename headers and missing final
/// newlines). Emit a file header only when its first selected hunk is found.
fn selected_patch(diff: &str, selected: &[&Hunk]) -> Result<Vec<u8>> {
    let hunks = indexed_hunks(diff);
    let mut iter = hunks.iter().peekable();
    let mut patch = Vec::new();
    let mut header = Vec::new();
    let mut in_header = false;
    let mut include = false;
    let mut matched = 0;
    let mut skipped_lines = 0_i64;
    for (index, line) in diff
        .as_bytes()
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
    {
        if line.starts_with(b"diff --git ") {
            header.clear();
            skipped_lines = 0;
            in_header = true;
            include = false;
        } else if line.starts_with(b"@@ ") {
            in_header = false;
            let Some((_, hunk)) = iter.next_if(|(pos, _)| *pos == index) else {
                include = false;
                continue;
            };
            include = selected.contains(&hunk);
            if !include {
                skipped_lines += i64::from(hunk.new_lines) - i64::from(hunk.old_lines);
                continue;
            }

            patch.append(&mut header);
            matched += 1;
            // Pure insertions have no context to locate them. Their destination
            // must exclude the line count changes in earlier skipped hunks.
            let start = i64::from(hunk.new_start) - skipped_lines;
            writeln!(
                patch,
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_lines, start, hunk.new_lines
            )?;
            continue;
        }
        if in_header {
            if !line.starts_with(b"old mode ") && !line.starts_with(b"new mode ") {
                header.extend_from_slice(line);
            }
        } else if include {
            patch.extend_from_slice(line);
        }
    }
    if matched != selected.len() || iter.next().is_some() {
        return Err(git2::Error::from_str("staged hunks changed during absorb").into());
    }
    Ok(patch)
}

/// Parse unified diff output into hunks.
fn parse_diff_hunks(diff: &str) -> Vec<Hunk> {
    indexed_hunks(diff)
        .into_iter()
        .map(|(_, hunk)| hunk)
        .collect()
}

// Keep each hunk's header line number so a skipped path cannot shift the
// selection onto an unrelated file in the raw patch.
fn indexed_hunks(diff: &str) -> Vec<(usize, Hunk)> {
    let mut hunks = Vec::new();
    let mut current_file = None;
    let mut old_file_path = None;
    let mut is_new_file = false;
    let mut active: Option<&mut Hunk> = None;

    for (index, line) in diff.split_terminator('\n').enumerate() {
        if line.starts_with("diff --git ") {
            active = None;
            current_file = parse_diff_git_path(line);
            old_file_path = None;
            is_new_file = false;
        } else if let Some(path) = line.strip_prefix("rename from ") {
            old_file_path = decode_git_path(path);
        } else if let Some(path) = line.strip_prefix("rename to ") {
            current_file = decode_git_path(path);
        } else if line.starts_with("new file mode") {
            is_new_file = true;
        } else if line.starts_with("@@ ") {
            active = None;
            if let (Some(file), Some((old, new))) = (&current_file, parse_hunk_header(line)) {
                hunks.push((
                    index,
                    Hunk {
                        file_path: file.clone(),
                        old_file_path: old_file_path.clone(),
                        old_start: old.0,
                        old_lines: old.1,
                        new_start: new.0,
                        new_lines: new.1,
                        content: String::new(),
                        is_new_file,
                    },
                ));
                active = hunks.last_mut().map(|(_, hunk)| hunk);
            }
        } else if let Some(hunk) = &mut active {
            hunk.content.push_str(line);
            hunk.content.push('\n');
        }
    }
    hunks
}

// Git quotes paths as C strings, escaping non-ASCII bytes as octal by default.
fn decode_git_path(path: &str) -> Option<String> {
    let Some(quoted) = path.strip_prefix('"') else {
        return Some(path.to_owned());
    };
    let mut bytes = quoted.strip_suffix('"')?.bytes();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            decoded.push(byte);
            continue;
        }
        decoded.push(match bytes.next()? {
            c @ (b'\\' | b'"') => c,
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            first @ b'0'..=b'3' => {
                let digits = [first, bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 8).ok()?
            }
            _ => return None,
        });
    }
    String::from_utf8(decoded).ok()
}

/// Parse file path from a "diff --git a/path b/path" line.
///
/// Handles edge cases like paths containing " b/" by using the fact that
/// git's diff output format has symmetric a-path and b-path (except for renames).
fn parse_diff_git_path(line: &str) -> Option<String> {
    // Format: "diff --git a/<path> b/<path>"
    let line = line.strip_prefix("diff --git ")?;

    // Rename headers override these paths individually. For ordinary files
    // the two names have identical lengths, even with embedded " b/".
    if let Some(paths) = line.strip_prefix("\"a/") {
        let (_, dest) = paths.split_once("\" \"b/")?;
        return decode_git_path(&format!("\"{dest}"));
    }
    let paths = line.strip_prefix("a/")?;
    let midpoint = paths.len().checked_sub(3)? / 2;
    paths
        .get(midpoint..)?
        .strip_prefix(" b/")
        .map(str::to_owned)
}

/// The commit hash of a `git blame --porcelain` line-group header
/// (`<sha> <orig-line> <final-line> [<count>]`), or `None` for any other line.
///
/// Content lines start with a tab, and header fields (`author`, `summary`,
/// `boundary`, ...) start with a word, so only a header starts with a full hash.
fn porcelain_header_sha(line: &str) -> Option<&str> {
    let (sha, rest) = line.split_once(' ')?;
    let is_hash = matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    let is_header = rest
        .split(' ')
        .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (is_hash && is_header).then_some(sha)
}

/// Parse a hunk header line like "@@ -1,3 +1,4 @@" or "@@ -1 +1,2 @@"
fn parse_hunk_header(line: &str) -> Option<((u32, u32), (u32, u32))> {
    // Strip @@ markers
    let line = line.trim_start_matches("@@ ").trim_end_matches(" @@");
    let line = line.split(" @@").next()?; // Handle trailing context

    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }

    let old = parse_range(parts[0].trim_start_matches('-'))?;
    let new = parse_range(parts[1].trim_start_matches('+'))?;

    Some((old, new))
}

/// Parse a range like "1,3" or "1" into (start, count).
fn parse_range(s: &str) -> Option<(u32, u32)> {
    if let Some((start, count)) = s.split_once(',') {
        Some((start.parse().ok()?, count.parse().ok()?))
    } else {
        // Single line: "1" means start=1, count=1
        Some((s.parse().ok()?, 1))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hunk_header() {
        assert_eq!(parse_hunk_header("@@ -1,3 +1,4 @@"), Some(((1, 3), (1, 4))));
        assert_eq!(
            parse_hunk_header("@@ -10,5 +12,7 @@ fn foo()"),
            Some(((10, 5), (12, 7)))
        );
        assert_eq!(parse_hunk_header("@@ -1 +1,2 @@"), Some(((1, 1), (1, 2))));
        assert_eq!(parse_hunk_header("@@ -0,0 +1,5 @@"), Some(((0, 0), (1, 5))));
    }

    #[test]
    fn test_porcelain_header_sha() {
        let root = "858c9b2a4f0e5c2b1d3e4f5a6b7c8d9e0f1a2b3c";
        let stack = "df7c4c44aa11bb22cc33dd44ee55ff6677889900";
        let output = format!(
            "{root} 1 1 1\nauthor A\nsummary root\nboundary\nfilename f.txt\n\tl1\n\
             {stack} 2 2 1\nauthor A\nsummary a: change\nprevious {root} f.txt\n\
             filename f.txt\n\tA\n{stack} 3 3\n\t{stack} 9 9\n"
        );
        let shas: Vec<&str> = output.lines().filter_map(porcelain_header_sha).collect();
        // The boundary (root) commit is kept; a content line that looks like a
        // header (it starts with a tab) is not.
        assert_eq!(shas, [root, stack, stack]);
        assert_eq!(
            porcelain_header_sha(&format!("previous {root} f.txt")),
            None
        );
        assert_eq!(porcelain_header_sha(&format!("^{} 1 1", &root[..39])), None);
    }

    #[test]
    fn test_parse_range() {
        assert_eq!(parse_range("1,3"), Some((1, 3)));
        assert_eq!(parse_range("10"), Some((10, 1)));
        assert_eq!(parse_range("0,0"), Some((0, 0)));
    }

    #[test]
    fn test_parse_diff_git_path() {
        // Simple path
        assert_eq!(
            parse_diff_git_path("diff --git a/src/main.rs b/src/main.rs"),
            Some("src/main.rs".to_string())
        );

        // Path with spaces
        assert_eq!(
            parse_diff_git_path("diff --git a/path with spaces/file.rs b/path with spaces/file.rs"),
            Some("path with spaces/file.rs".to_string())
        );

        // Path containing " b/" substring (edge case)
        assert_eq!(
            parse_diff_git_path("diff --git a/a b/c/file.rs b/a b/c/file.rs"),
            Some("a b/c/file.rs".to_string())
        );

        // Nested directories
        assert_eq!(
            parse_diff_git_path("diff --git a/deep/nested/path/file.rs b/deep/nested/path/file.rs"),
            Some("deep/nested/path/file.rs".to_string())
        );
    }

    #[test]
    fn test_selected_patch_skips_unrepresentable_paths() {
        let skipped = r#"diff --git "a/\377.txt" "b/\377.txt"
--- "a/\377.txt"
+++ "b/\377.txt"
@@ -1 +1 @@
-old
+new
"#;
        let selected = r#"diff --git "a/caf\303\251.txt" "b/caf\303\251.txt"
--- "a/caf\303\251.txt"
+++ "b/caf\303\251.txt"
@@ -1,1 +1,1 @@
-old
+new
"#;
        let patch = format!("{skipped}{selected}");
        let hunks = parse_diff_hunks(&patch);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].file_path, "café.txt");
        assert_eq!(
            selected_patch(&patch, &[&hunks[0]]).unwrap(),
            selected.as_bytes()
        );
    }

    #[test]
    fn test_selected_patch_rejects_restaged_line_endings() {
        let diff = "diff --git a/f b/f\n@@ -1 +1 @@\n-old\n+new\n";
        let hunks = parse_diff_hunks(diff);
        let restaged = diff.replace("+new\n", "+new\r\n");
        assert!(selected_patch(&restaged, &[&hunks[0]]).is_err());
    }

    #[test]
    fn test_selected_patch_omits_independent_mode_change() {
        let diff = "diff --git a/f b/f\nold mode 100644\nnew mode 100755\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-old\n+new\n";
        let hunks = parse_diff_hunks(diff);
        assert_eq!(
            selected_patch(diff, &[&hunks[0]]).unwrap(),
            b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,1 +1,1 @@\n-old\n+new\n"
        );
    }

    #[test]
    fn test_parse_diff_hunks_single_file() {
        let diff = r#"diff --git a/src/main.rs b/src/main.rs
index abc123..def456 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -10,3 +10,4 @@ fn main() {
     println!("hello");
+    println!("world");
 }
"#;

        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].file_path, "src/main.rs");
        assert_eq!(hunks[0].old_start, 10);
        assert_eq!(hunks[0].old_lines, 3);
        assert_eq!(hunks[0].new_start, 10);
        assert_eq!(hunks[0].new_lines, 4);
        assert!(!hunks[0].is_new_file);
    }

    #[test]
    fn test_parse_diff_hunks_multiple_hunks() {
        let diff = r"diff --git a/file.txt b/file.txt
index abc..def 100644
--- a/file.txt
+++ b/file.txt
@@ -1,2 +1,3 @@
 line1
+added
 line2
@@ -10,1 +11,2 @@
 line10
+another
";

        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].old_start, 1);
        assert_eq!(hunks[1].old_start, 10);
        assert!(!hunks[0].is_new_file);
        assert!(!hunks[1].is_new_file);
    }

    #[test]
    fn test_parse_diff_hunks_new_file() {
        let diff = r"diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..abc123
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,3 @@
+line1
+line2
+line3
";

        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].file_path, "new.txt");
        assert_eq!(hunks[0].old_start, 0);
        assert_eq!(hunks[0].old_lines, 0);
        assert_eq!(hunks[0].new_start, 1);
        assert_eq!(hunks[0].new_lines, 3);
        assert!(hunks[0].is_new_file);
    }
}
