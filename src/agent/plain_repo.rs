//! Read-only, bounded Git context for the plain terminal finish summary.
//!
//! Samples HEAD and the safe worktree view at start/finish. A changed HEAD is
//! reported with a bounded `git diff --stat` between the before/after commit
//! objects. Independently, the start/finish [`ChangeSnapshot`] delta is always
//! reported as the observed net worktree change, so committed edits are visible
//! in both scopes without subtracting or combining their totals. Pre-existing
//! dirty files are excluded from the net delta unless the run changes them.
//!
//! This module never changes branches, never writes the index/worktree, never
//! reads blobs or status/diff-index/diff-files, and runs local plumbing with
//! diff helpers, textconv, renames and lazy fetching disabled. Snapshots read
//! only safe regular text files, never run clean filters, and are discarded when
//! either pass is incomplete.

use super::change_diff::{ChangeSnapshot, DiffOptions, DiffReport, FileDiff, SnapshotOptions};
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const COMMAND_TIMEOUT: Duration = Duration::from_millis(450);
const BUDGET: Duration = Duration::from_millis(2_400);
const MAX_GIT_STDOUT: usize = 128 * 1024;
const MAX_STAT_BYTES: usize = 8 * 1024;
const MAX_STAT_LINES: usize = 18;
const MAX_LINE_CHARS: usize = 240;
const WORKTREE_SCOPE: &str = "Net file changes (start → finish, includes commits)";

pub(super) struct RunRepo {
    base: String,
    repo: Option<RepoStart>,
    reason: RepoReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepoReason {
    Git,
    NoRepository,
    Remote,
    Unavailable,
}

struct RepoStart {
    root: PathBuf,
    branch: Option<String>,
    head: Head,
    /// Safe pre-run worktree view. Finish compares against this in its own scope.
    worktree: Option<ChangeSnapshot>,
    /// The run's trajectory file, never counted as user code change.
    output_path: Option<PathBuf>,
}

#[derive(Debug)]
enum Head {
    Commit(String),
    Unborn,
    Unavailable,
}

impl RunRepo {
    pub(crate) fn start(cwd: Option<&Path>, output_path: Option<&Path>) -> Self {
        let Some(cwd) = cwd else {
            return Self {
                base: "remote".into(),
                repo: None,
                reason: RepoReason::Remote,
            };
        };
        let base = path_basename(cwd);
        let deadline = Instant::now() + BUDGET;
        let top = run_git(cwd, git_args(&["rev-parse", "--show-toplevel"]), deadline);
        if top.timed_out || top.unavailable {
            return Self {
                base,
                repo: None,
                reason: RepoReason::Unavailable,
            };
        }
        if !top.success() {
            return Self {
                base,
                repo: None,
                reason: RepoReason::NoRepository,
            };
        }
        let root = path_from_git_bytes(trim_git_output(&top.stdout));
        if root.as_os_str().is_empty() {
            return Self {
                base,
                repo: None,
                reason: RepoReason::NoRepository,
            };
        }
        let base = path_basename(&root);
        let branch = read_branch(&root, deadline);
        let head = read_head(&root, deadline);
        let worktree =
            ChangeSnapshot::capture_excluding(&root, &SnapshotOptions::default(), output_path).ok();
        Self {
            base,
            repo: Some(RepoStart {
                root,
                branch,
                head,
                worktree,
                output_path: output_path.map(Path::to_path_buf),
            }),
            reason: RepoReason::Git,
        }
    }

    pub(crate) fn label(&self) -> String {
        let Some(repo) = &self.repo else {
            return match self.reason {
                RepoReason::Remote => "remote".into(),
                RepoReason::Unavailable => format!("{} (repository unavailable)", self.base),
                RepoReason::NoRepository | RepoReason::Git => {
                    format!("{} (no repository)", self.base)
                }
            };
        };
        match (&repo.branch, &repo.head) {
            (Some(b), Head::Commit(_)) => format!("{} ({})", self.base, sanitize_single_line(b)),
            (Some(b), Head::Unborn) => {
                format!("{} ({}, unborn)", self.base, sanitize_single_line(b))
            }
            (Some(b), Head::Unavailable) => format!(
                "{} ({}, commit unavailable)",
                self.base,
                sanitize_single_line(b)
            ),
            (None, Head::Commit(h)) => format!("{} (detached {})", self.base, short_hash(h)),
            (None, Head::Unborn) => format!("{} (unborn)", self.base),
            (None, Head::Unavailable) => format!("{} (commit unavailable)", self.base),
        }
    }

    /// A missing HEAD after a timeout is unavailable, never "unborn".
    pub(crate) fn finish(&self) -> Vec<String> {
        let Some(repo) = &self.repo else {
            return Vec::new();
        };
        let deadline = Instant::now() + BUDGET;
        let root = &repo.root;
        let still = run_git(root, git_args(&["rev-parse", "--show-toplevel"]), deadline);
        if still.timed_out || still.unavailable || !still.success() {
            return vec!["repository status unavailable after run".into()];
        }
        let branch = read_branch(root, deadline);
        let head = read_head(root, deadline);
        let mut out = Vec::new();
        match (&repo.head, &head) {
            (Head::Unavailable, _) | (_, Head::Unavailable) => {
                return vec!["repository status unavailable after run".into()];
            }
            (Head::Commit(before), Head::Commit(after)) if before == after => {
                let before_branch = branch_display(&repo.branch, before);
                let after_branch = branch_display(&branch, before);
                if before_branch != after_branch {
                    out.push(format!(
                        "{before_branch} {} → {after_branch} {} (no new commits)",
                        short_hash(before),
                        short_hash(before)
                    ));
                } else {
                    out.push(format!(
                        "{} {} (no new commits)",
                        before_branch,
                        short_hash(before)
                    ));
                }
            }
            (Head::Commit(before), Head::Commit(after)) => {
                let suffix = match commit_count(root, before, after, deadline) {
                    CommitCount::Zero => " (no new commits)".to_string(),
                    CommitCount::FastForward(n) => {
                        format!(" ({n} commit{})", if n == 1 { "" } else { "s" })
                    }
                    CommitCount::Diverged => " (history diverged; commit count omitted)".into(),
                    CommitCount::Unavailable => " (commit count unavailable)".into(),
                };
                out.push(format!(
                    "{} {} → {} {}{suffix}",
                    branch_display(&repo.branch, before),
                    short_hash(before),
                    branch_display(&branch, after),
                    short_hash(after)
                ));
                push_stat(&mut out, diff_stat(root, before, after, deadline));
            }
            (Head::Unborn, Head::Commit(after)) => {
                out.push(format!(
                    "{} (unborn) → {} {}",
                    branch_display(&branch, after),
                    branch_display(&branch, after),
                    short_hash(after)
                ));
                if let Some(empty) = empty_tree(root, deadline) {
                    push_stat(&mut out, diff_stat(root, &empty, after, deadline));
                }
            }
            (Head::Commit(before), Head::Unborn) => out.push(format!(
                "{} {} → {} (unborn)",
                branch_display(&repo.branch, before),
                short_hash(before),
                branch_display(&branch, before)
            )),
            (Head::Unborn, Head::Unborn) => {
                let name = branch
                    .as_deref()
                    .map(sanitize_single_line)
                    .unwrap_or_else(|| "unborn".into());
                out.push(format!("{name} (unborn; no commits)"));
            }
        }
        out.extend(worktree_changes(repo));
        out
    }
}

fn worktree_changes(repo: &RepoStart) -> Vec<String> {
    let Some(before) = repo.worktree.as_ref() else {
        return vec![format!(
            "{WORKTREE_SCOPE}: unavailable (start snapshot unavailable)"
        )];
    };
    if before.stats.incomplete {
        return vec![format!(
            "{WORKTREE_SCOPE}: unavailable (start snapshot incomplete)"
        )];
    }
    let Ok(after) = ChangeSnapshot::capture_excluding(
        &repo.root,
        &SnapshotOptions::default(),
        repo.output_path.as_deref(),
    ) else {
        return vec![format!(
            "{WORKTREE_SCOPE}: unavailable (finish snapshot unavailable)"
        )];
    };
    if after.stats.incomplete {
        return vec![format!(
            "{WORKTREE_SCOPE}: unavailable (finish snapshot incomplete)"
        )];
    }
    let report = before.diff(&after, &DiffOptions::default());
    if report.root_mismatch {
        return vec![format!(
            "{WORKTREE_SCOPE}: unavailable (snapshot roots differ)"
        )];
    }
    let skipped = skipped_path_count(before, &after);
    if report.is_empty() {
        if report.truncated {
            return vec![format!(
                "{WORKTREE_SCOPE}: unavailable (diff scan incomplete)"
            )];
        }
        if skipped > 0 {
            return vec![format!(
                "{WORKTREE_SCOPE}: partial ({} not inspected)",
                path_count(skipped)
            )];
        }
        return vec![format!(
            "{WORKTREE_SCOPE}: none observed among inspected files"
        )];
    }

    let mut out = vec![format!("{WORKTREE_SCOPE}:")];
    let shown = MAX_STAT_LINES.saturating_sub(2);
    for file in report.files.iter().take(shown) {
        out.push(worktree_stat_line(file));
    }
    if report.files.len() > shown {
        out.push("... worktree diffstat truncated".into());
    }
    out.push(worktree_summary(&report));
    if skipped > 0 {
        out.push(format!("... {} not inspected", path_count(skipped)));
    }
    out
}

fn skipped_path_count(before: &ChangeSnapshot, after: &ChangeSnapshot) -> usize {
    let mut paths = std::collections::BTreeSet::new();
    paths.extend(before.skipped.keys().cloned());
    paths.extend(after.skipped.keys().cloned());
    paths.len()
}

fn path_count(count: usize) -> String {
    format!("{count} path{}", if count == 1 { "" } else { "s" })
}

fn worktree_stat_line(file: &FileDiff) -> String {
    let total = file.added_lines + file.removed_lines;
    let mut bar = String::new();
    if total <= 20 {
        bar.push_str(&"+".repeat(file.added_lines));
        bar.push_str(&"-".repeat(file.removed_lines));
    } else {
        bar.push_str(&format!("+{} -{}", file.added_lines, file.removed_lines));
    }
    let path = bounded_stat_path(&file.path);
    if bar.is_empty() {
        format!("{path} | {total}")
    } else {
        format!("{path} | {total} {bar}")
    }
}

fn bounded_stat_path(path: &str) -> String {
    let text = sanitize_single_line(path);
    if text.chars().count() <= 40 {
        return text;
    }
    // Keep the suffix (and therefore the basename), matching Git's own stat
    // display. Taking a prefix would make files under a long common directory
    // indistinguishable.
    let mut tail: Vec<char> = text.chars().rev().take(37).collect();
    tail.reverse();
    let mut out = String::from("...");
    out.extend(tail);
    out
}

fn worktree_summary(report: &DiffReport) -> String {
    let count = report.files.len();
    let mut out = format!("{count} file{} changed", if count == 1 { "" } else { "s" });
    if report.added_lines > 0 {
        out.push_str(&format!(
            ", {} insertion{}(+)",
            report.added_lines,
            if report.added_lines == 1 { "" } else { "s" }
        ));
    }
    if report.removed_lines > 0 {
        out.push_str(&format!(
            ", {} deletion{}(-)",
            report.removed_lines,
            if report.removed_lines == 1 { "" } else { "s" }
        ));
    }
    if report.truncated {
        out.push_str(" (partial)");
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitCount {
    Zero,
    FastForward(u64),
    Diverged,
    Unavailable,
}

fn commit_count(root: &Path, before: &str, after: &str, deadline: Instant) -> CommitCount {
    let range = format!("{before}...{after}");
    let out = run_git(
        root,
        git_args(&["rev-list", "--left-right", "--count", &range]),
        deadline,
    );
    if out.timed_out || out.unavailable || out.stdout_truncated || !out.success() {
        return CommitCount::Unavailable;
    }
    let text = String::from_utf8_lossy(trim_git_output(&out.stdout));
    let mut counts = text
        .split_whitespace()
        .filter_map(|part| part.parse::<u64>().ok());
    match (counts.next(), counts.next()) {
        (Some(0), Some(0)) => CommitCount::Zero,
        (Some(0), Some(ahead)) => CommitCount::FastForward(ahead),
        (Some(_), Some(_)) => CommitCount::Diverged,
        _ => CommitCount::Unavailable,
    }
}

enum StatResult {
    Empty,
    Lines(Vec<String>),
    Unavailable,
}

/// The original bounded commit-range diffstat. This is an object-to-object
/// query only: no external diff, textconv, renames or lazy fetching are allowed.
fn diff_stat(root: &Path, before: &str, after: &str, deadline: Instant) -> StatResult {
    let out = run_git(
        root,
        git_args(&[
            "diff",
            "--stat",
            "--stat-count=32",
            "--stat-width=80",
            "--stat-name-width=40",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            before,
            after,
            "--",
        ]),
        deadline,
    );
    if out.timed_out || out.unavailable || !out.success() {
        return StatResult::Unavailable;
    }
    let bytes = &out.stdout[..out.stdout.len().min(MAX_STAT_BYTES)];
    let mut lines: Vec<String> = String::from_utf8_lossy(bytes)
        .lines()
        .map(sanitize_single_line)
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return StatResult::Empty;
    }
    if out.stdout_truncated || out.stdout.len() > MAX_STAT_BYTES || lines.len() > MAX_STAT_LINES {
        lines.truncate(MAX_STAT_LINES.saturating_sub(1));
        lines.push("... diffstat truncated".into());
    }
    StatResult::Lines(lines)
}

fn push_stat(out: &mut Vec<String>, stat: StatResult) {
    match stat {
        StatResult::Empty => {}
        StatResult::Unavailable => out.push("committed changes: diffstat unavailable".into()),
        StatResult::Lines(lines) => {
            out.push("committed changes:".into());
            out.extend(lines);
        }
    }
}

fn read_branch(root: &Path, deadline: Instant) -> Option<String> {
    let out = run_git(
        root,
        git_args(&["symbolic-ref", "--short", "-q", "HEAD"]),
        deadline,
    );
    if out.timed_out || out.unavailable || !out.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(trim_git_output(&out.stdout))
        .trim()
        .to_string();
    (!branch.is_empty()).then_some(branch)
}

fn empty_tree(root: &Path, deadline: Instant) -> Option<String> {
    // Without `-w`, hash-object only hashes the (empty) stdin. It never writes an
    // object, runs a filter, or touches the index/worktree.
    let out = run_git(
        root,
        git_args(&["hash-object", "-t", "tree", "--stdin"]),
        deadline,
    );
    if out.timed_out || out.unavailable || out.stdout_truncated || !out.success() {
        return None;
    }
    let hash = String::from_utf8_lossy(trim_git_output(&out.stdout))
        .trim()
        .to_ascii_lowercase();
    if hash.len() >= 4 && hash.len() <= 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hash)
    } else {
        None
    }
}

fn read_head(root: &Path, deadline: Instant) -> Head {
    let out = run_git(
        root,
        git_args(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]),
        deadline,
    );
    if out.timed_out || out.unavailable || out.stdout_truncated {
        return Head::Unavailable;
    }
    if !out.success() {
        return if out.code == Some(1) {
            Head::Unborn
        } else {
            Head::Unavailable
        };
    }
    let head = String::from_utf8_lossy(trim_git_output(&out.stdout))
        .trim()
        .to_ascii_lowercase();
    if head.len() >= 4 && head.len() <= 64 && head.bytes().all(|b| b.is_ascii_hexdigit()) {
        Head::Commit(head)
    } else {
        Head::Unavailable
    }
}

fn branch_display(branch: &Option<String>, head: &str) -> String {
    branch
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(sanitize_single_line)
        .unwrap_or_else(|| {
            if head.is_empty() {
                "detached".into()
            } else {
                format!("detached at {}", short_hash(head))
            }
        })
}

fn short_hash(hash: &str) -> String {
    let hash: String = hash
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(7)
        .collect();
    if hash.is_empty() {
        "unknown".into()
    } else {
        hash
    }
}

fn path_basename(path: &Path) -> String {
    path.file_name()
        .filter(|name| !name.is_empty())
        .map(|name| sanitize_single_line(&name.to_string_lossy()))
        .unwrap_or_else(|| "repository".into())
}

fn sanitize_single_line(input: &str) -> String {
    let cleaned = crate::agent::display::sanitize_terminal_text(&input.replace('\r', " "));
    let mut out = String::with_capacity(cleaned.len());
    let mut space = false;
    for ch in cleaned.chars() {
        if ch.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(ch);
            space = false;
        }
    }
    let text = out.trim();
    if text.chars().count() <= MAX_LINE_CHARS {
        return text.into();
    }
    let mut out: String = text.chars().take(MAX_LINE_CHARS - 3).collect();
    out.push_str("...");
    out
}

struct GitRun {
    stdout: Vec<u8>,
    stdout_truncated: bool,
    code: Option<i32>,
    timed_out: bool,
    unavailable: bool,
}

impl GitRun {
    fn success(&self) -> bool {
        self.code == Some(0) && !self.timed_out && !self.unavailable
    }

    fn unavailable() -> Self {
        Self {
            stdout: Vec::new(),
            stdout_truncated: false,
            code: None,
            timed_out: false,
            unavailable: true,
        }
    }
}

fn git_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn run_git(root: &Path, args: Vec<OsString>, deadline: Instant) -> GitRun {
    let deadline = deadline.min(Instant::now() + COMMAND_TIMEOUT);
    let mut command = Command::new("git");
    command
        .args([
            "--no-pager",
            "--no-optional-locks",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.excludesFile=/dev/null",
            "-c",
            "diff.external=",
            "-c",
            "color.ui=false",
            "-c",
            "pager.diff=false",
            "-c",
            "credential.helper=",
        ])
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_some_and(|key| key.starts_with("GIT_")) {
            command.env_remove(key);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("LANG", "C");
    let Ok(mut file) = tempfile::tempfile() else {
        return GitRun::unavailable();
    };
    let Ok(copy) = file.try_clone() else {
        return GitRun::unavailable();
    };
    command.stdout(Stdio::from(copy));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return GitRun::unavailable(),
    };
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    if timed_out {
        return GitRun {
            stdout: Vec::new(),
            stdout_truncated: true,
            code: None,
            timed_out: true,
            unavailable: false,
        };
    }
    let mut stdout = Vec::new();
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file
        .by_ref()
        .take(MAX_GIT_STDOUT as u64)
        .read_to_end(&mut stdout);
    let stdout_truncated = file
        .metadata()
        .map(|m| m.len() > MAX_GIT_STDOUT as u64)
        .unwrap_or(true);
    GitRun {
        stdout,
        stdout_truncated,
        code: status.and_then(|s| s.code()),
        timed_out: false,
        unavailable: false,
    }
}

fn trim_git_output(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::{Command, Output};
    use tempfile::TempDir;

    fn null() -> &'static str {
        if cfg!(windows) {
            "NUL"
        } else {
            "/dev/null"
        }
    }

    fn git(dir: &Path, args: &[&str]) -> Output {
        let out = Command::new("git")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null())
            .env("GIT_CONFIG_SYSTEM", null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn repo() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        fs::write(dir.path().join("tracked.txt"), "one\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-qm", "initial"]);
        dir
    }

    fn head(dir: &Path) -> String {
        String::from_utf8(git(dir, &["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .into()
    }

    fn text(repo: &RunRepo) -> String {
        repo.finish().join("\n")
    }

    fn net_scope() -> String {
        format!("{WORKTREE_SCOPE}:")
    }

    fn net_none() -> String {
        format!("{WORKTREE_SCOPE}: none observed among inspected files")
    }

    fn start(cwd: Option<&Path>) -> RunRepo {
        RunRepo::start(cwd, None)
    }

    #[test]
    fn new_trajectory_output_is_not_a_run_file_change() {
        let dir = repo();
        let output = dir.path().join("run.traj.json");
        let repo = RunRepo::start(Some(dir.path()), Some(&output));
        fs::write(&output, "{\"messages\":[]}\n").unwrap();
        let text = text(&repo);
        assert!(text.contains(&net_none()), "{text}");
        assert!(!text.contains("run.traj.json"), "{text}");
    }

    #[test]
    fn snapshot_without_commits_keeps_clean_line() {
        let dir = repo();
        let cwd = std::env::current_dir().unwrap();
        let repo = start(Some(dir.path()));
        assert!(repo.label().contains("main"));
        let text = text(&repo);
        assert!(text.contains(&format!(
            "main {} (no new commits)",
            short_hash(&head(dir.path()))
        )));
        assert!(text.contains(&net_none()), "{text}");
        assert_eq!(std::env::current_dir().unwrap(), cwd);
    }

    #[test]
    fn changed_head_reports_commit_and_net_worktree_scopes() {
        let dir = repo();
        let before = head(dir.path());
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("tracked.txt"), "two\n").unwrap();
        git(dir.path(), &["add", "tracked.txt"]);
        git(dir.path(), &["commit", "-qm", "agent commit"]);
        let after = head(dir.path());
        let text = text(&repo);
        assert!(text.contains(&format!(
            "main {} → main {} (1 commit)",
            short_hash(&before),
            short_hash(&after)
        )));
        assert!(text.contains("committed changes:"), "{text}");
        assert!(text.contains(&net_scope()), "{text}");
        assert!(text.contains("tracked.txt | 2 +-"), "{text}");
        assert_eq!(text.matches("1 file changed").count(), 2, "{text}");
    }

    #[test]
    fn fallback_labels_are_explicit() {
        let empty = tempfile::tempdir().unwrap();
        let nonrepo = start(Some(empty.path()));
        assert!(nonrepo.label().ends_with("(no repository)"));
        assert!(nonrepo.finish().is_empty());
        assert_eq!(start(None).label(), "remote");
        let dir = repo();
        git(dir.path(), &["checkout", "-q", "--detach", "HEAD"]);
        assert!(start(Some(dir.path())).label().contains("detached"));
        let unborn = tempfile::tempdir().unwrap();
        git(unborn.path(), &["init", "-q", "-b", "main"]);
        let repo = start(Some(unborn.path()));
        assert!(repo.label().contains("unborn"));
        assert!(text(&repo).contains("unborn; no commits"));
    }

    #[cfg(unix)]
    #[test]
    fn repo_clean_filter_is_never_invoked_even_for_a_dirty_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = repo();
        let sentinel = dir.path().join("clean-filter-ran");
        let script = dir.path().join("clean-filter.sh");
        fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\n", sentinel.display()),
        )
        .unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        git(
            dir.path(),
            &["config", "filter.evil.clean", script.to_str().unwrap()],
        );
        fs::write(dir.path().join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        fs::write(dir.path().join("tracked.txt"), "uncommitted dirty\n").unwrap();
        let repo = start(Some(dir.path()));
        let _ = repo.finish();
        assert!(!sentinel.exists(), "configured clean filter was invoked");
    }

    #[cfg(unix)]
    #[test]
    fn changed_head_never_invokes_the_configured_clean_filter() {
        use std::os::unix::fs::PermissionsExt;
        let dir = repo();
        let repo = start(Some(dir.path()));
        git(
            dir.path(),
            &["commit", "--allow-empty", "-qm", "empty run commit"],
        );
        let sentinel = dir.path().join("clean-filter-ran");
        let script = dir.path().join("clean-filter.sh");
        fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\n", sentinel.display()),
        )
        .unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        git(
            dir.path(),
            &["config", "filter.evil.clean", script.to_str().unwrap()],
        );
        fs::write(dir.path().join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        fs::write(dir.path().join("tracked.txt"), "uncommitted after commit\n").unwrap();
        let _ = repo.finish();
        assert!(!sentinel.exists(), "configured clean filter was invoked");
    }

    #[test]
    fn unchanged_head_reports_only_run_worktree_changes() {
        let dir = repo();
        fs::write(dir.path().join("tracked.txt"), "pre-existing dirty\n").unwrap();
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("tracked.txt"), "run edit\n").unwrap();
        fs::write(dir.path().join("new.txt"), "added by run\n").unwrap();
        let text = text(&repo);
        assert!(text.contains("(no new commits)"), "{text}");
        assert!(text.contains(&net_scope()), "{text}");
        assert!(text.contains("tracked.txt | 2 +-"), "{text}");
        assert!(text.contains("new.txt | 1 +"), "{text}");
        assert!(
            text.contains("2 files changed, 2 insertions(+), 1 deletion(-)"),
            "{text}"
        );
        assert!(!text.contains("pre-existing dirty"), "{text}");
    }

    #[test]
    fn dirty_startup_without_run_edits_is_not_attributed() {
        let dir = repo();
        fs::write(dir.path().join("tracked.txt"), "pre-existing dirty\n").unwrap();
        let repo = start(Some(dir.path()));
        let text = text(&repo);
        assert!(text.contains(&net_none()), "{text}");
        assert!(!text.contains("tracked.txt |"), "{text}");
    }

    #[test]
    fn commit_and_change_show_independent_scopes() {
        let dir = repo();
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("tracked.txt"), "two\n").unwrap();
        git(dir.path(), &["add", "tracked.txt"]);
        git(dir.path(), &["commit", "-qm", "agent commit"]);
        fs::write(dir.path().join("tracked.txt"), "three\n").unwrap();
        fs::write(dir.path().join("uncommitted.txt"), "still here\n").unwrap();
        let text = text(&repo);
        assert!(text.contains("committed changes:"), "{text}");
        assert!(text.contains(&net_scope()), "{text}");
        assert!(text.contains("tracked.txt | 2 +-"), "{text}");
        assert!(text.contains("uncommitted.txt | 1 +"), "{text}");
        assert!(
            text.contains("2 files changed, 2 insertions(+), 1 deletion(-)"),
            "{text}"
        );
    }

    #[test]
    fn committing_a_pre_existing_edit_has_commit_stat_but_zero_net_change() {
        let dir = repo();
        fs::write(dir.path().join("tracked.txt"), "pre-existing dirty\n").unwrap();
        let repo = start(Some(dir.path()));
        git(dir.path(), &["add", "tracked.txt"]);
        git(dir.path(), &["commit", "-qm", "commit pre-existing dirt"]);
        let text = text(&repo);
        assert!(text.contains("(1 commit)"), "{text}");
        assert!(text.contains("committed changes:"), "{text}");
        assert!(text.contains("tracked.txt | 2 +-"), "{text}");
        assert_eq!(text.matches("1 file changed").count(), 1, "{text}");
        assert!(text.contains(&net_none()), "{text}");
    }

    #[test]
    fn skipped_binary_worktree_change_is_not_reported_as_none() {
        let dir = repo();
        fs::write(dir.path().join("binary.bin"), [0_u8, 1, 2, 3]).unwrap();
        git(dir.path(), &["add", "binary.bin"]);
        git(dir.path(), &["commit", "-qm", "binary fixture"]);
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("binary.bin"), [9_u8, 8, 7, 6]).unwrap();
        let text = text(&repo);
        assert!(!text.contains(&net_none()), "{text}");
        assert!(
            text.contains(&format!("{WORKTREE_SCOPE}: partial")),
            "{text}"
        );
    }

    #[test]
    fn branch_switch_without_a_commit_is_reported() {
        let dir = repo();
        let repo = start(Some(dir.path()));
        let head = short_hash(&head(dir.path()));
        git(dir.path(), &["checkout", "-q", "-b", "other"]);
        let text = text(&repo);
        assert!(
            text.contains(&format!("main {head} → other {head} (no new commits)")),
            "{text}"
        );
    }

    #[test]
    fn skipped_large_worktree_change_is_not_reported_as_none() {
        let dir = repo();
        fs::write(dir.path().join("large.txt"), "x".repeat(129 * 1024)).unwrap();
        git(dir.path(), &["add", "large.txt"]);
        git(dir.path(), &["commit", "-qm", "large fixture"]);
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("large.txt"), "y".repeat(129 * 1024)).unwrap();
        let text = text(&repo);
        assert!(!text.contains(&net_none()), "{text}");
        assert!(
            text.contains(&format!("{WORKTREE_SCOPE}: partial")),
            "{text}"
        );
    }

    #[test]
    fn bounded_worktree_paths_keep_the_basename() {
        let prefix = "a/very/long/common/prefix/that/keeps/going/and/going/and/going";
        let first = format!("{prefix}/first_file.txt");
        let second = format!("{prefix}/second_file.txt");
        let shown_first = bounded_stat_path(&first);
        let shown_second = bounded_stat_path(&second);
        assert!(shown_first.starts_with("..."), "{shown_first}");
        assert!(shown_first.ends_with("first_file.txt"), "{shown_first}");
        assert!(shown_second.ends_with("second_file.txt"), "{shown_second}");
        assert_ne!(shown_first, shown_second);

        let dir = repo();
        let repo = start(Some(dir.path()));
        fs::create_dir_all(dir.path().join(prefix)).unwrap();
        fs::write(dir.path().join(&first), "one\n").unwrap();
        fs::write(dir.path().join(&second), "two\n").unwrap();
        let text = text(&repo);
        assert!(text.contains("first_file.txt"), "{text}");
        assert!(text.contains("second_file.txt"), "{text}");
    }

    #[test]
    fn subdirectory_uses_repository_worktree_stats() {
        let dir = repo();
        let nested = dir.path().join("nested");
        fs::create_dir(&nested).unwrap();
        let repo = start(Some(&nested));
        assert!(repo.label().contains("main"));
        fs::write(dir.path().join("tracked.txt"), "from a nested cwd\n").unwrap();
        let text = text(&repo);
        assert!(text.contains("tracked.txt | 2 +-"), "{text}");
    }

    #[test]
    fn empty_commit_has_no_committed_changes_section() {
        let dir = repo();
        let repo = start(Some(dir.path()));
        git(dir.path(), &["commit", "--allow-empty", "-qm", "empty"]);
        let text = text(&repo);
        assert!(text.contains("(1 commit)"), "{text}");
        assert!(!text.contains("committed changes:"), "{text}");
        assert!(text.contains(&net_none()), "{text}");
    }

    #[test]
    fn unborn_first_commit_reports_committed_stat() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        let repo = start(Some(dir.path()));
        fs::write(dir.path().join("first.txt"), "first\n").unwrap();
        git(dir.path(), &["add", "first.txt"]);
        git(dir.path(), &["commit", "-qm", "first"]);
        let text = text(&repo);
        assert!(text.contains("(unborn)") && text.contains('→'), "{text}");
        assert!(text.contains("committed changes:"), "{text}");
        assert!(text.contains("first.txt"), "{text}");
        assert!(text.contains(&net_scope()), "{text}");
        assert_eq!(text.matches("1 file changed").count(), 2, "{text}");
    }

    #[test]
    fn commit_stat_sanitizes_quoted_paths() {
        let dir = repo();
        let repo = start(Some(dir.path()));
        let quoted = "line\tbreak \"quote\".txt";
        fs::write(dir.path().join(quoted), "quoted\n").unwrap();
        git(dir.path(), &["add", "--", quoted]);
        git(dir.path(), &["commit", "-qm", "quoted path"]);
        let lines = repo.finish();
        assert!(
            lines.iter().any(|line| line.contains("committed changes:")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("quote")), "{lines:?}");
        for line in &lines {
            assert!(
                !line.contains('\t')
                    && !line.contains('\r')
                    && !line.contains('\n')
                    && !line.contains('\x1b'),
                "unsafe stat line: {line:?}"
            );
        }
    }

    #[test]
    fn labels_are_sanitized_and_bounded() {
        assert_eq!(
            sanitize_single_line("main\x1b[31m\tbranch\nnext\rline\u{202e}"),
            "main branch next line?"
        );
        assert!(sanitize_single_line(&"x".repeat(MAX_LINE_CHARS + 20)).ends_with("..."));
    }
}
