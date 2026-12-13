//! Read-only, bounded Git context for the plain terminal finish summary.
//!
//! Samples HEAD at start/finish and reports commit-to-commit evidence only. It
//! never reads, hashes or diffs the worktree/index, never changes branches, and
//! runs local plumbing with diff helpers, textconv, renames and lazy fetching
//! disabled. Worktree edits belong to the per-step diff collector.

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
}
#[derive(Debug)]
enum Head {
    Commit(String),
    Unborn,
    Unavailable,
}
impl RunRepo {
    pub(crate) fn start(cwd: Option<&Path>) -> Self {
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
        Self {
            base,
            repo: Some(RepoStart { root, branch, head }),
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
                return vec!["repository status unavailable after run".into()]
            }
            (Head::Commit(before), Head::Commit(after)) if before == after => out.push(format!(
                "{} {} (no new commits)",
                branch_display(&repo.branch, before),
                short_hash(before)
            )),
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
            (Head::Unborn, Head::Commit(after)) => out.push(format!(
                "{} (unborn) → {} {}",
                branch_display(&branch, after),
                branch_display(&branch, after),
                short_hash(after)
            )),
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
        out
    }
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
    #[test]
    fn snapshot_without_commits_keeps_clean_line() {
        let dir = repo();
        let cwd = std::env::current_dir().unwrap();
        let repo = RunRepo::start(Some(dir.path()));
        assert!(repo.label().contains("main"));
        assert!(text(&repo).contains(&format!(
            "main {} (no new commits)",
            short_hash(&head(dir.path()))
        )));
        assert_eq!(std::env::current_dir().unwrap(), cwd);
    }
    #[test]
    fn changed_head_reports_commit_count_and_commit_stat() {
        let dir = repo();
        let before = head(dir.path());
        let repo = RunRepo::start(Some(dir.path()));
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
        assert!(text.contains("1 file changed"), "{text}");
    }
    #[test]
    fn fallback_labels_are_explicit() {
        let empty = tempfile::tempdir().unwrap();
        let nonrepo = RunRepo::start(Some(empty.path()));
        assert!(nonrepo.label().ends_with("(no repository)"));
        assert!(nonrepo.finish().is_empty());
        assert_eq!(RunRepo::start(None).label(), "remote");
        let dir = repo();
        git(dir.path(), &["checkout", "-q", "--detach", "HEAD"]);
        assert!(RunRepo::start(Some(dir.path()))
            .label()
            .contains("detached"));
        let unborn = tempfile::tempdir().unwrap();
        git(unborn.path(), &["init", "-q", "-b", "main"]);
        let repo = RunRepo::start(Some(unborn.path()));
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
        let repo = RunRepo::start(Some(dir.path()));
        let _ = repo.finish();
        assert!(!sentinel.exists(), "configured clean filter was invoked");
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
