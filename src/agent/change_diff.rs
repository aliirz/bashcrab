//! File-change diff renderer and safe local snapshot acquisition (issue #30).
//!
//! # Coordinator contract
//!
//! This module deliberately knows nothing about the agent loop or a UI. Wire it in
//! around one command:
//!
//! ```ignore
//! let before = ChangeSnapshot::capture(&cwd, &SnapshotOptions::default());
//! // execute the command exactly as before (no index/worktree mutation here)
//! let after = ChangeSnapshot::capture(&cwd, &SnapshotOptions::default());
//! if let (Ok(before), Ok(after)) = (before, after) {
//!     let report = diff_snapshots(&before, &after, &DiffOptions::default());
//!     println!("{}", report.render_plain()); // or render_ansi() for a TTY
//! }
//! ```
//!
//! Snapshot errors are advisory: a UI should ignore them and render the command
//! output as usual. Snapshots are local-worktree only; remote/docker environments
//! need a separately acquired pre/post view and are outside this module.
//!
//! # Scope and safety
//!
//! * Only files returned by `git ls-files --cached --others --exclude-standard`
//!   are considered. Ignored files are never read. A conservative sensitive-name
//!   filter also refuses `.env`, key material, credential stores and `.ssh`-style
//!   directories even when they are tracked.
//! * Symlinks and non-regular files are skipped. On Unix every path component is
//!   opened directory-relatively with `openat` + `O_NOFOLLOW`, the final open is
//!   nonblocking, and the opened handle is `fstat`-checked as a regular file.
//!   Reads are capped by bytes, files and wall-clock time (defaults: 4 MiB,
//!   1000 files, 200 ms). A pass that hits a budget is marked incomplete and is
//!   never used to produce a diff, so partial views cannot create false changes.
//! * No git hook, textconv, filter, diff driver, pager or external diff command is
//!   invoked. The only git call is the read-only `git ls-files` listing with
//!   optional locks disabled. This module never writes to the index or worktree.
//! * Diff text is sanitized before it reaches the terminal: CSI/OSC/other escapes
//!   are removed, control characters are replaced, and tabs are expanded. Paths are
//!   sanitized too. Rendering sanitizes again as defence in depth.
//! * Only changes made between the two snapshots are shown. Pre-existing dirty or
//!   staged worktree changes are not part of the report unless the command changes
//!   them again.

use super::display::{self, DisplayCaps};
use super::plain_theme::THEME;
use similar::{Algorithm, ChangeTag, DiffOp, TextDiff};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(unix)]
use std::ffi::CString;
#[cfg(any(not(unix), test))]
use std::fs;
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GIT_LIST_MAX_BYTES: usize = 16 * 1024 * 1024;
const RESET: &str = "\x1b[0m";
const INVERSE: &str = "\x1b[7m";
const INVERSE_OFF: &str = "\x1b[27m";

/// Limits for one safe snapshot pass. Defaults are deliberately small: 1000
/// files, 4 MiB total, 128 KiB per file and 200 ms wall-clock time.
#[derive(Debug, Clone)]
pub struct SnapshotOptions {
    /// Maximum number of files whose contents are kept in the snapshot.
    pub max_files: usize,
    /// Maximum raw bytes read from one file.
    pub max_file_bytes: usize,
    /// Maximum raw bytes read across the whole snapshot.
    pub max_total_bytes: usize,
    /// Maximum wall-clock time for listing + reading.
    pub max_time: Duration,
    /// Include non-ignored untracked files (tracked files are always included).
    pub include_untracked: bool,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            max_files: 1000,
            max_file_bytes: 128 * 1024,
            max_total_bytes: 4 * 1024 * 1024,
            max_time: Duration::from_millis(200),
            include_untracked: true,
        }
    }
}

/// Errors from snapshot acquisition. The caller should normally treat these as
/// "diff unavailable" and continue showing command output.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("git is not available")]
    GitUnavailable,
    #[error("git ls-files failed")]
    GitFailed,
    #[error("git ls-files timed out")]
    TimedOut,
    #[error("repository file list is too large")]
    RepoTooLarge,
    #[error("cannot resolve repository root: {0}")]
    Io(#[from] io::Error),
}

/// Why a repository path was not captured. Paths are retained only for
/// diagnostics; their contents are never read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Sensitive,
    Symlink,
    NotRegular,
    Binary,
    TooLarge,
    BudgetExceeded,
    TooManyFiles,
    InvalidPath,
    Unreadable,
    TimedOut,
}

/// Bounded snapshot statistics.
#[derive(Debug, Clone, Default)]
pub struct SnapshotStats {
    pub listed_paths: usize,
    pub captured_files: usize,
    pub skipped_files: usize,
    pub bytes_read: usize,
    pub timed_out: bool,
    /// True when a file, byte, or time budget stopped the pass early. Incomplete
    /// snapshots are never diffed, because a missing entry could otherwise look
    /// like a real add/delete.
    pub incomplete: bool,
}

/// Captured text for one path. `existed == false` represents a tracked path that
/// was absent from the worktree (for example, already deleted before the command).
#[derive(Debug, Clone)]
pub struct SnapshotEntry {
    pub text: String,
    pub bytes: usize,
    pub existed: bool,
}

/// One bounded pre- or post-command view of the local worktree.
#[derive(Debug, Clone)]
pub struct ChangeSnapshot {
    pub root: PathBuf,
    pub entries: BTreeMap<PathBuf, SnapshotEntry>,
    pub skipped: BTreeMap<PathBuf, SkipReason>,
    pub stats: SnapshotStats,
}

impl ChangeSnapshot {
    /// Capture the current worktree. `root` must be inside a git worktree.
    pub fn capture(
        root: impl AsRef<Path>,
        options: &SnapshotOptions,
    ) -> Result<Self, SnapshotError> {
        Self::capture_excluding(root, options, None)
    }

    /// Capture the current worktree while omitting one known local output file.
    /// The path is resolved once, outside the per-entry loop, and filtered even
    /// when it did not exist at capture time. Only that exact relative path is
    /// excluded; neighboring files remain visible.
    pub(crate) fn capture_excluding(
        root: impl AsRef<Path>,
        options: &SnapshotOptions,
        excluded_output: Option<&Path>,
    ) -> Result<Self, SnapshotError> {
        let root = root.as_ref().canonicalize()?;
        let excluded = excluded_output.and_then(|path| canonical_relative_path(&root, path));
        let deadline = Instant::now() + options.max_time;
        let mut paths = list_git_paths(&root, deadline, options.include_untracked)?;
        if let Some(excluded) = excluded.as_deref() {
            paths.retain(|path| path.as_path() != excluded);
        }
        let root_handle = open_root_dir_no_follow(&root)?;

        let mut snapshot = Self {
            root,
            entries: BTreeMap::new(),
            skipped: BTreeMap::new(),
            stats: SnapshotStats {
                listed_paths: paths.len(),
                ..SnapshotStats::default()
            },
        };

        for relative in paths {
            if !is_safe_relative_path(&relative) {
                snapshot.skipped.insert(relative, SkipReason::InvalidPath);
                continue;
            }
            if is_sensitive_path(&relative) {
                snapshot.skipped.insert(relative, SkipReason::Sensitive);
                continue;
            }
            if snapshot.entries.len() >= options.max_files {
                snapshot.skipped.insert(relative, SkipReason::TooManyFiles);
                snapshot.stats.incomplete = true;
                break;
            }
            if Instant::now() >= deadline {
                snapshot.stats.timed_out = true;
                snapshot.stats.incomplete = true;
                snapshot.skipped.insert(relative, SkipReason::TimedOut);
                break;
            }

            let remaining_total = options
                .max_total_bytes
                .saturating_sub(snapshot.stats.bytes_read);
            if remaining_total == 0 {
                snapshot.stats.incomplete = true;
                snapshot
                    .skipped
                    .insert(relative, SkipReason::BudgetExceeded);
                break;
            }
            match read_snapshot_file(
                &snapshot.root,
                &root_handle,
                &relative,
                options.max_file_bytes,
                remaining_total,
                deadline,
            ) {
                Ok(ReadOutcome::Text(text, bytes)) => {
                    snapshot.stats.bytes_read += bytes;
                    snapshot.entries.insert(
                        relative,
                        SnapshotEntry {
                            text,
                            bytes,
                            existed: true,
                        },
                    );
                }
                Ok(ReadOutcome::Absent) => {
                    snapshot.entries.insert(
                        relative,
                        SnapshotEntry {
                            text: String::new(),
                            bytes: 0,
                            existed: false,
                        },
                    );
                }
                Ok(ReadOutcome::Skipped(reason, consumed)) => {
                    snapshot.stats.bytes_read = snapshot.stats.bytes_read.saturating_add(consumed);
                    snapshot.skipped.insert(relative, reason);
                    if reason == SkipReason::TimedOut {
                        snapshot.stats.timed_out = true;
                        snapshot.stats.incomplete = true;
                        break;
                    }
                    if reason == SkipReason::BudgetExceeded {
                        snapshot.stats.incomplete = true;
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    snapshot.entries.insert(
                        relative,
                        SnapshotEntry {
                            text: String::new(),
                            bytes: 0,
                            existed: false,
                        },
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    snapshot.skipped.insert(relative, SkipReason::Unreadable);
                }
                Err(error) => return Err(SnapshotError::Io(error)),
            }
        }

        snapshot.stats.captured_files = snapshot.entries.len();
        snapshot.stats.skipped_files = snapshot.skipped.len();
        Ok(snapshot)
    }

    /// Compare this (earlier) snapshot with a later snapshot.
    pub fn diff(&self, after: &ChangeSnapshot, options: &DiffOptions) -> DiffReport {
        diff_snapshots(self, after, options)
    }

    /// Re-capture the same root and compare it with this snapshot.
    pub fn diff_from_current(
        &self,
        snapshot_options: &SnapshotOptions,
        diff_options: &DiffOptions,
    ) -> Result<DiffReport, SnapshotError> {
        let after = Self::capture(&self.root, snapshot_options)?;
        Ok(self.diff(&after, diff_options))
    }
}

/// Resolve a configured output path to the exact relative path used by the
/// repository listing. Canonicalization happens once per snapshot (here), not
/// for each listed entry. Missing files are resolved through their nearest
/// existing ancestor so an output created after the start snapshot is still
/// excluded.
fn canonical_relative_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let resolved = canonicalize_allow_missing(&absolute)?;
    let relative = resolved.strip_prefix(root).ok()?;
    is_safe_relative_path(relative).then(|| relative.to_path_buf())
}

fn canonicalize_allow_missing(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Some(canonical);
    }
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = current.canonicalize() {
            let mut resolved = canonical;
            for component in missing.iter().rev() {
                resolved.push(component);
            }
            return Some(resolved);
        }
        missing.push(current.file_name()?.to_os_string());
        current = current.parent()?;
    }
}

/// Limits for computing diffs from captured snapshots.
#[derive(Debug, Clone)]
pub struct DiffOptions {
    /// Context lines around each hunk (unified-diff style).
    pub context_lines: usize,
    /// Maximum time spent building the report.
    pub max_time: Duration,
    /// Maximum number of files included in one report.
    pub max_files: usize,
    /// Pair modified lines and highlight changed words/tokens.
    pub intra_line: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            context_lines: 3,
            max_time: Duration::from_secs(1),
            max_files: 100,
            intra_line: true,
        }
    }
}

/// Rendering controls. Capping is per file; the default 40 matches pi/Claude-style
/// collapsed diffs. Use `max_lines_per_file = 0` for an uncapped report.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub color: bool,
    /// Use ASCII-only separators and omission markers (`TERM=dumb` fallback).
    pub ascii: bool,
    pub max_lines_per_file: usize,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            color: false,
            ascii: false,
            max_lines_per_file: 40,
        }
    }
}

impl RenderOptions {
    pub fn plain() -> Self {
        Self::default()
    }

    pub fn ansi() -> Self {
        Self {
            color: true,
            ..Self::default()
        }
    }

    /// Colour only when stdout is a terminal and `NO_COLOR` is absent; use ASCII
    /// glyphs when `TERM=dumb`. UI layers that draw into their own buffer can
    /// just use [`RenderOptions::ansi`] or [`RenderOptions::plain`].
    pub fn for_stdout() -> Self {
        let term = std::env::var("TERM").ok();
        Self {
            color: ansi_is_safe(),
            ascii: term.as_deref() == Some("dumb"),
            ..Self::default()
        }
    }
}

/// Whether ANSI is appropriate for the current stdout. A non-TTY, `NO_COLOR`,
/// or `TERM=dumb` all disable colour.
pub fn ansi_is_safe() -> bool {
    std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").ok().as_deref() != Some("dumb")
        && io::stdout().is_terminal()
}

/// A bounded, UI-agnostic report of changes made between two snapshots.
#[derive(Debug, Clone, Default)]
pub struct DiffReport {
    pub files: Vec<FileDiff>,
    pub added_lines: usize,
    pub removed_lines: usize,
    /// True when the snapshot or report hit a file/byte/time/file-count bound.
    pub truncated: bool,
    /// True when the two snapshots came from different roots; no diff is shown.
    pub root_mismatch: bool,
}

/// Alias used by some call sites that prefer a change-oriented name.
pub type ChangeDiff = DiffReport;

impl DiffReport {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// One-line summary, e.g. `2 files changed, +8 -2`.
    pub fn summary(&self) -> String {
        if self.files.is_empty() {
            return String::new();
        }
        let suffix = if self.truncated {
            " (truncated)"
        } else if self.root_mismatch {
            " (snapshot roots differ)"
        } else {
            ""
        };
        format!(
            "{} file{} changed, +{} -{}{}",
            self.files.len(),
            if self.files.len() == 1 { "" } else { "s" },
            self.added_lines,
            self.removed_lines,
            suffix
        )
    }

    /// Render all file diffs. A final summary is available separately via
    /// [`DiffReport::summary`] or [`DiffReport::render_with_summary`].
    pub fn render(&self, options: &RenderOptions) -> String {
        let mut out = String::new();
        for (index, file) in self.files.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            file.render_into(&mut out, options);
        }
        out
    }

    pub fn render_plain(&self) -> String {
        self.render(&RenderOptions::plain())
    }

    pub fn render_ansi(&self) -> String {
        self.render(&RenderOptions::ansi())
    }

    /// File diffs followed by the one-line summary.
    pub fn render_with_summary(&self, options: &RenderOptions) -> String {
        let body = self.render(options);
        let summary = self.summary();
        match (body.is_empty(), summary.is_empty()) {
            (true, _) => summary,
            (false, true) => body,
            (false, false) => format!("{body}\n{summary}"),
        }
    }
}

/// One changed file.
#[derive(Debug, Clone)]
pub struct FileDiff {
    /// Sanitized display path (relative to the snapshot root).
    pub path: String,
    pub kind: ChangeKind,
    pub added_lines: usize,
    pub removed_lines: usize,
    /// Unified-diff body, including hunk headers. Line numbers are 1-based.
    pub lines: Vec<DiffLine>,
    /// True when the diff deadline or body cap left this file incomplete.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

/// One rendered diff line. Segments split a line at changed-token boundaries so
/// TUI renderers can apply their own inverse style without reparsing text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_lineno: Option<usize>,
    pub new_lineno: Option<usize>,
    pub segments: Vec<DiffSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSegment {
    pub text: String,
    /// True for the changed part of an otherwise deleted/added line.
    pub changed: bool,
}

impl DiffLine {
    fn text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect()
    }

    fn context(old_lineno: usize, new_lineno: usize, text: &str) -> Self {
        Self {
            kind: DiffLineKind::Context,
            old_lineno: Some(old_lineno),
            new_lineno: Some(new_lineno),
            segments: vec![DiffSegment {
                text: text.to_string(),
                changed: false,
            }],
        }
    }

    fn removed(old_lineno: usize, segments: Vec<DiffSegment>) -> Self {
        Self {
            kind: DiffLineKind::Removed,
            old_lineno: Some(old_lineno),
            new_lineno: None,
            segments,
        }
    }

    fn added(new_lineno: usize, segments: Vec<DiffSegment>) -> Self {
        Self {
            kind: DiffLineKind::Added,
            old_lineno: None,
            new_lineno: Some(new_lineno),
            segments,
        }
    }

    fn hunk(header: String) -> Self {
        Self {
            kind: DiffLineKind::Hunk,
            old_lineno: None,
            new_lineno: None,
            segments: vec![DiffSegment {
                text: header,
                changed: false,
            }],
        }
    }
}

/// Compare two snapshots. Paths skipped by either snapshot (sensitive, binary,
/// budget, timeout, ...) are intentionally ignored so a partial snapshot cannot
/// create false add/delete reports.
pub fn diff_snapshots(
    before: &ChangeSnapshot,
    after: &ChangeSnapshot,
    options: &DiffOptions,
) -> DiffReport {
    let incomplete = before.stats.incomplete || after.stats.incomplete;
    let mut report = DiffReport {
        root_mismatch: before.root != after.root,
        truncated: before.stats.timed_out || after.stats.timed_out || incomplete,
        ..DiffReport::default()
    };
    if report.root_mismatch || incomplete {
        return report;
    }

    let mut paths = BTreeSet::new();
    paths.extend(before.entries.keys().cloned());
    paths.extend(after.entries.keys().cloned());

    let started = Instant::now();
    let deadline = started + options.max_time;
    for path in paths {
        if report.files.len() >= options.max_files {
            report.truncated = true;
            break;
        }
        if Instant::now() >= deadline {
            report.truncated = true;
            break;
        }
        if before.skipped.contains_key(&path) || after.skipped.contains_key(&path) {
            continue;
        }

        let old_entry = before.entries.get(&path);
        let new_entry = after.entries.get(&path);
        let old_present = old_entry.map(|entry| entry.existed).unwrap_or(false);
        let new_present = new_entry.map(|entry| entry.existed).unwrap_or(false);
        let old_text = old_entry.map(|entry| entry.text.as_str()).unwrap_or("");
        let new_text = new_entry.map(|entry| entry.text.as_str()).unwrap_or("");

        if old_present == new_present && old_text == new_text {
            continue;
        }

        let kind = match (old_present, new_present) {
            (false, true) => ChangeKind::Added,
            (true, false) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        let file = build_file_diff(&path, old_text, new_text, kind, options, deadline);
        report.added_lines += file.added_lines;
        report.removed_lines += file.removed_lines;
        report.truncated |= file.truncated;
        report.files.push(file);
    }

    report
}

/// Safe, reproducible text sanitization for terminal output. Keeps newlines,
/// expands tabs, drops carriage returns, strips ESC sequences, and replaces all
/// other control/bidi characters with `?`.
pub fn sanitize_terminal_text(input: &str) -> String {
    sanitize_terminal_text_impl(input, false)
}

/// Like [`sanitize_terminal_text`], but keeps tabs and line breaks exactly.
/// Used for fenced code where whitespace is part of the answer; all other
/// terminal controls and bidi overrides are still removed.
pub fn sanitize_terminal_text_preserving_tabs(input: &str) -> String {
    sanitize_terminal_text_impl(input, true)
}

fn sanitize_terminal_text_impl(input: &str, preserve_tabs: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\x1b' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\n' => out.push('\n'),
            '\t' if preserve_tabs => out.push('\t'),
            '\t' => out.push_str("    "),
            '\r' => {}
            character if character.is_control() || is_bidi_control(character) => out.push('?'),
            character => out.push(character),
        }
    }
    out
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn sanitize_one_line(input: &str) -> String {
    sanitize_terminal_text(input).replace('\n', "?")
}

fn build_file_diff(
    path: &Path,
    old_text: &str,
    new_text: &str,
    kind: ChangeKind,
    options: &DiffOptions,
    deadline: Instant,
) -> FileDiff {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(remaining)
        .diff_lines(old_text, new_text);

    let mut lines = Vec::new();
    let mut added_lines = 0;
    let mut removed_lines = 0;
    let mut truncated = false;

    'groups: for group in diff.grouped_ops(options.context_lines) {
        if group.is_empty() {
            continue;
        }
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        lines.push(DiffLine::hunk(
            similar::udiff::UnifiedHunkHeader::new(&group).to_string(),
        ));

        for operation in &group {
            match *operation {
                DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for offset in 0..len {
                        if Instant::now() >= deadline {
                            truncated = true;
                            break 'groups;
                        }
                        lines.push(DiffLine::context(
                            old_index + offset + 1,
                            new_index + offset + 1,
                            line_body(diff.old_slices()[old_index + offset]),
                        ));
                    }
                }
                DiffOp::Delete {
                    old_index, old_len, ..
                } => {
                    for offset in 0..old_len {
                        if Instant::now() >= deadline {
                            truncated = true;
                            break 'groups;
                        }
                        let text = line_body(diff.old_slices()[old_index + offset]);
                        lines.push(DiffLine::removed(
                            old_index + offset + 1,
                            vec![DiffSegment {
                                text: text.to_string(),
                                changed: false,
                            }],
                        ));
                    }
                    removed_lines += old_len;
                }
                DiffOp::Insert {
                    new_index, new_len, ..
                } => {
                    for offset in 0..new_len {
                        if Instant::now() >= deadline {
                            truncated = true;
                            break 'groups;
                        }
                        let text = line_body(diff.new_slices()[new_index + offset]);
                        lines.push(DiffLine::added(
                            new_index + offset + 1,
                            vec![DiffSegment {
                                text: text.to_string(),
                                changed: false,
                            }],
                        ));
                    }
                    added_lines += new_len;
                }
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    let paired = old_len.min(new_len);
                    for offset in 0..paired {
                        if Instant::now() >= deadline {
                            truncated = true;
                            break 'groups;
                        }
                        let old_line = line_body(diff.old_slices()[old_index + offset]);
                        let new_line = line_body(diff.new_slices()[new_index + offset]);
                        let (old_segments, new_segments) = if options.intra_line {
                            inline_segments(old_line, new_line, deadline)
                        } else {
                            (
                                vec![DiffSegment {
                                    text: old_line.to_string(),
                                    changed: false,
                                }],
                                vec![DiffSegment {
                                    text: new_line.to_string(),
                                    changed: false,
                                }],
                            )
                        };
                        lines.push(DiffLine::removed(old_index + offset + 1, old_segments));
                        lines.push(DiffLine::added(new_index + offset + 1, new_segments));
                    }
                    for offset in paired..old_len {
                        let text = line_body(diff.old_slices()[old_index + offset]);
                        lines.push(DiffLine::removed(
                            old_index + offset + 1,
                            vec![DiffSegment {
                                text: text.to_string(),
                                changed: false,
                            }],
                        ));
                    }
                    for offset in paired..new_len {
                        let text = line_body(diff.new_slices()[new_index + offset]);
                        lines.push(DiffLine::added(
                            new_index + offset + 1,
                            vec![DiffSegment {
                                text: text.to_string(),
                                changed: false,
                            }],
                        ));
                    }
                    removed_lines += old_len;
                    added_lines += new_len;
                }
            }
        }
    }

    FileDiff {
        path: sanitize_one_line(&relative_display_path(path)),
        kind,
        added_lines,
        removed_lines,
        lines,
        truncated,
    }
}

fn line_body(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn inline_segments(
    old_line: &str,
    new_line: &str,
    deadline: Instant,
) -> (Vec<DiffSegment>, Vec<DiffSegment>) {
    if old_line == new_line || Instant::now() >= deadline {
        return (
            vec![DiffSegment {
                text: old_line.to_string(),
                changed: false,
            }],
            vec![DiffSegment {
                text: new_line.to_string(),
                changed: false,
            }],
        );
    }

    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_millis(10));
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(remaining)
        .diff_words(old_line, new_line);
    let mut old_segments = Vec::new();
    let mut new_segments = Vec::new();
    for change in diff.iter_all_changes() {
        let text = sanitize_terminal_text(change.value());
        let changed = change.tag() != ChangeTag::Equal;
        match change.tag() {
            ChangeTag::Equal => {
                push_segment(&mut old_segments, &text, false);
                push_segment(&mut new_segments, &text, false);
            }
            ChangeTag::Delete => push_segment(&mut old_segments, &text, changed),
            ChangeTag::Insert => push_segment(&mut new_segments, &text, changed),
        }
    }
    if old_segments.is_empty() {
        old_segments.push(DiffSegment {
            text: old_line.to_string(),
            changed: false,
        });
    }
    if new_segments.is_empty() {
        new_segments.push(DiffSegment {
            text: new_line.to_string(),
            changed: false,
        });
    }
    (old_segments, new_segments)
}

fn push_segment(segments: &mut Vec<DiffSegment>, text: &str, changed: bool) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = segments.last_mut() {
        if last.changed == changed {
            last.text.push_str(text);
            return;
        }
    }
    segments.push(DiffSegment {
        text: text.to_string(),
        changed,
    });
}

fn caps(options: &RenderOptions) -> DisplayCaps {
    DisplayCaps {
        color: options.color,
        unicode: !options.ascii,
        interactive: false,
    }
}

impl FileDiff {
    fn render_into(&self, out: &mut String, options: &RenderOptions) {
        let max_old = self
            .lines
            .iter()
            .filter_map(|line| line.old_lineno)
            .max()
            .unwrap_or(0);
        let max_new = self
            .lines
            .iter()
            .filter_map(|line| line.new_lineno)
            .max()
            .unwrap_or(0);
        let old_width = max_old.to_string().len().max(3);
        let new_width = max_new.to_string().len().max(3);

        let mut header = sanitize_one_line(&self.path);
        match self.kind {
            ChangeKind::Added => header.push_str(" (new)"),
            ChangeKind::Deleted => header.push_str(" (deleted)"),
            ChangeKind::Modified => {}
        }
        header.push_str(&format!("  +{} -{}", self.added_lines, self.removed_lines));
        out.push_str(&display::paint(caps(options), THEME.bold, &header));
        out.push('\n');

        let total = self.lines.len();
        if total == 0 {
            return;
        }
        let max_lines = options.max_lines_per_file;
        let (head, tail, omitted) = if max_lines == 0 || total <= max_lines {
            (total, 0, 0)
        } else {
            let head = max_lines.div_ceil(2);
            let tail = max_lines.saturating_sub(head);
            (head, tail, total - head - tail)
        };

        for line in &self.lines[..head] {
            render_line(out, line, options, old_width, new_width);
        }
        if omitted > 0 {
            let omission = if options.ascii {
                format!("... {omitted} more diff lines\n")
            } else {
                format!("… {omitted} more diff lines\n")
            };
            out.push_str(&display::paint(caps(options), THEME.muted, &omission));
            for line in &self.lines[total - tail..] {
                render_line(out, line, options, old_width, new_width);
            }
        }
    }
}

fn render_line(
    out: &mut String,
    line: &DiffLine,
    options: &RenderOptions,
    old_width: usize,
    new_width: usize,
) {
    match line.kind {
        DiffLineKind::Hunk => {
            out.push_str(&display::paint(
                caps(options),
                THEME.muted,
                &sanitize_one_line(&line.text()),
            ));
            out.push('\n');
        }
        DiffLineKind::Context => {
            render_numbered_line(out, line, options, old_width, new_width, ' ', THEME.muted);
        }
        DiffLineKind::Removed => {
            render_numbered_line(out, line, options, old_width, new_width, '-', THEME.red);
        }
        DiffLineKind::Added => {
            render_numbered_line(out, line, options, old_width, new_width, '+', THEME.green);
        }
    }
}

fn render_numbered_line(
    out: &mut String,
    line: &DiffLine,
    options: &RenderOptions,
    old_width: usize,
    new_width: usize,
    marker: char,
    base_style: &str,
) {
    let old_number = line
        .old_lineno
        .map(|number| number.to_string())
        .unwrap_or_default();
    let new_number = line
        .new_lineno
        .map(|number| number.to_string())
        .unwrap_or_default();
    if options.color {
        out.push_str(&format!("\x1b[{base_style}m"));
    }
    let separator = if options.ascii { "|" } else { "│" };
    out.push_str(&format!(
        "{old_number:>old_width$} {new_number:>new_width$} {separator} {marker}",
    ));
    for segment in &line.segments {
        let text = sanitize_terminal_text(&segment.text);
        if options.color && segment.changed {
            out.push_str(INVERSE);
        }
        out.push_str(&text);
        if options.color && segment.changed {
            out.push_str(INVERSE_OFF);
        }
    }
    if options.color {
        out.push_str(RESET);
    }
    out.push('\n');
}

fn relative_display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn is_safe_relative_path(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return false;
    }
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
}

fn is_sensitive_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    let components: Vec<&str> = lower.split(['/', '\\']).collect();
    if components
        .iter()
        .any(|component| matches!(*component, ".ssh" | ".aws" | ".gnupg" | ".kube" | ".docker"))
    {
        return true;
    }
    let Some(file_name) = components.last().copied() else {
        return false;
    };
    if file_name == ".env"
        || file_name.starts_with(".env.")
        || file_name == ".netrc"
        || file_name == "_netrc"
        || file_name == ".pypirc"
        || file_name == ".npmrc"
        || file_name == ".git-credentials"
        || file_name == "credentials"
        || file_name == "credential"
        || file_name == "secrets"
        || file_name == "secret"
        || file_name == "id_rsa"
        || file_name == "id_dsa"
        || file_name == "id_ecdsa"
        || file_name == "id_ed25519"
    {
        return true;
    }
    let extension = Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    matches!(
        extension,
        "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "kdbx"
    )
}

fn list_git_paths(
    root: &Path,
    deadline: Instant,
    include_untracked: bool,
) -> Result<Vec<PathBuf>, SnapshotError> {
    let mut command = Command::new("git");
    command
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("core.untrackedCache=false")
        .arg("ls-files")
        .arg("-z")
        .arg("--cached");
    if include_untracked {
        command.arg("--others").arg("--exclude-standard");
    }
    command
        .arg("--")
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            SnapshotError::GitUnavailable
        } else {
            SnapshotError::Io(error)
        }
    })?;
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || read_bounded_listing(stdout));

    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(SnapshotError::Io(error));
            }
        }
    };
    let (bytes, overflow) = reader.join().unwrap_or_else(|_| (Vec::new(), true));

    if timed_out {
        return Err(SnapshotError::TimedOut);
    }
    if overflow || bytes.len() > GIT_LIST_MAX_BYTES {
        return Err(SnapshotError::RepoTooLarge);
    }
    if !status.is_some_and(|status| status.success()) {
        return Err(SnapshotError::GitFailed);
    }

    let mut paths = BTreeSet::new();
    for raw in bytes.split(|byte| *byte == 0) {
        if raw.is_empty() {
            continue;
        }
        paths.insert(path_from_git_bytes(raw));
    }
    Ok(paths.into_iter().collect())
}

fn read_bounded_listing(stdout: Option<std::process::ChildStdout>) -> (Vec<u8>, bool) {
    let cap = GIT_LIST_MAX_BYTES;
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut chunk = [0_u8; 8192];
    if let Some(mut stdout) = stdout {
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if kept.len() < cap {
                        let take = read.min(cap - kept.len());
                        kept.extend_from_slice(&chunk[..take]);
                        if take < read {
                            overflow = true;
                        }
                    } else {
                        overflow = true;
                    }
                }
                Err(_) => break,
            }
        }
    }
    (kept, overflow)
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

enum ReadOutcome {
    Text(String, usize),
    Absent,
    /// Skipped and the number of raw bytes consumed (binary and budget-bound
    /// skips still count against the snapshot byte budget).
    Skipped(SkipReason, usize),
}

fn read_snapshot_file(
    root: &Path,
    root_handle: &File,
    relative: &Path,
    max_file_bytes: usize,
    remaining_total: usize,
    deadline: Instant,
) -> io::Result<ReadOutcome> {
    let mut file = match open_file_beneath(root, root_handle, relative) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ReadOutcome::Absent),
        Err(error) if is_symlink_open_error(&error) => {
            return Ok(ReadOutcome::Skipped(SkipReason::Symlink, 0));
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Ok(ReadOutcome::Skipped(SkipReason::Unreadable, 0));
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
            return Ok(ReadOutcome::Skipped(SkipReason::InvalidPath, 0));
        }
        Err(error) => return Err(error),
    };

    // The handle, not a path lookup, is authoritative. O_NOFOLLOW prevented a
    // final symlink and O_NONBLOCK prevented special-file opens from hanging.
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(ReadOutcome::Skipped(SkipReason::NotRegular, 0));
    }
    if metadata.len() > max_file_bytes as u64 {
        return Ok(ReadOutcome::Skipped(SkipReason::TooLarge, 0));
    }
    if metadata.len() > remaining_total as u64 {
        return Ok(ReadOutcome::Skipped(SkipReason::BudgetExceeded, 0));
    }

    let cap = max_file_bytes.min(remaining_total);
    let mut bytes = Vec::with_capacity(metadata.len().min(cap as u64) as usize);
    let mut chunk = [0_u8; 8192];
    loop {
        if Instant::now() >= deadline {
            return Ok(ReadOutcome::Skipped(SkipReason::TimedOut, bytes.len()));
        }
        if bytes.len() >= cap {
            // Probe exactly one extra byte so a file that grows after fstat is
            // classified from the actual read, not the stale size.
            let mut probe = [0_u8; 1];
            match file.read(&mut probe) {
                Ok(0) => break,
                Ok(read) => {
                    let reason = if cap == max_file_bytes {
                        SkipReason::TooLarge
                    } else {
                        SkipReason::BudgetExceeded
                    };
                    let consumed = bytes.len().saturating_add(read).min(remaining_total);
                    return Ok(ReadOutcome::Skipped(reason, consumed));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(ReadOutcome::Skipped(SkipReason::NotRegular, bytes.len()));
                }
                Err(error) => return Err(error),
            }
        }
        let want = (cap - bytes.len()).min(chunk.len());
        match file.read(&mut chunk[..want]) {
            Ok(0) => break,
            Ok(read) => {
                bytes.extend_from_slice(&chunk[..read]);
                if bytes.len() > max_file_bytes {
                    return Ok(ReadOutcome::Skipped(SkipReason::TooLarge, bytes.len()));
                }
                if bytes.len() > remaining_total {
                    return Ok(ReadOutcome::Skipped(
                        SkipReason::BudgetExceeded,
                        remaining_total,
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return Ok(ReadOutcome::Skipped(SkipReason::NotRegular, bytes.len()));
            }
            Err(error) => return Err(error),
        }
    }

    if bytes.len() > max_file_bytes {
        return Ok(ReadOutcome::Skipped(SkipReason::TooLarge, bytes.len()));
    }
    if bytes.contains(&0) {
        return Ok(ReadOutcome::Skipped(SkipReason::Binary, bytes.len()));
    }
    let raw_len = bytes.len();
    match String::from_utf8(bytes) {
        Ok(text) => Ok(ReadOutcome::Text(sanitize_terminal_text(&text), raw_len)),
        Err(_) => Ok(ReadOutcome::Skipped(SkipReason::Binary, raw_len)),
    }
}

fn is_symlink_open_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(code) if code == nix::libc::ELOOP || code == nix::libc::ENOTDIR
        )
    }
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

#[cfg(unix)]
fn open_root_dir_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(
            nix::libc::O_DIRECTORY
                | nix::libc::O_NOFOLLOW
                | nix::libc::O_CLOEXEC
                | nix::libc::O_NONBLOCK,
        )
        .open(path)
}

#[cfg(not(unix))]
fn open_root_dir_no_follow(path: &Path) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    File::open(path)
}

#[cfg(unix)]
fn open_file_beneath(root: &Path, root_handle: &File, relative: &Path) -> io::Result<File> {
    let _ = root;
    let components: Vec<_> = relative.components().collect();
    let Some((last, parents)) = components.split_last() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let mut directory = root_handle.try_clone()?;
    for component in parents {
        let Component::Normal(name) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let name = CString::new(name.as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let fd = unsafe {
            nix::libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                nix::libc::O_RDONLY
                    | nix::libc::O_CLOEXEC
                    | nix::libc::O_NOFOLLOW
                    | nix::libc::O_DIRECTORY,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
    let Component::Normal(name) = last else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let name =
        CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let fd = unsafe {
        nix::libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            nix::libc::O_RDONLY
                | nix::libc::O_CLOEXEC
                | nix::libc::O_NOFOLLOW
                | nix::libc::O_NONBLOCK
                | nix::libc::O_NOCTTY,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
fn open_file_beneath(root: &Path, _root_handle: &File, relative: &Path) -> io::Result<File> {
    let components: Vec<_> = relative.components().collect();
    let Some((last, parents)) = components.split_last() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let mut current = root.to_path_buf();
    for component in parents {
        let Component::Normal(name) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        current.push(name);
        let metadata = fs::symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
    }
    let Component::Normal(name) = last else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    current.push(name);
    let metadata = fs::symlink_metadata(&current)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    File::open(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use insta::assert_snapshot;
    use std::process::Command;
    use tempfile::TempDir;

    fn git(dir: &Path, args: &[&str]) -> std::process::Output {
        let output = Command::new("git")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("git should run in offline tests");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn repo() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(
            dir.path(),
            &["config", "user.email", "test@example.invalid"],
        );
        git(dir.path(), &["config", "user.name", "Change Diff Test"]);
        fs::write(
            dir.path().join("app.txt"),
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
        )
        .unwrap();
        fs::write(dir.path().join("delete_me.txt"), "bye\n").unwrap();
        fs::write(dir.path().join("dirty.txt"), "clean\n").unwrap();
        fs::write(dir.path().join("staged.txt"), "clean\n").unwrap();
        fs::write(dir.path().join(".gitignore"), ".env\nignored.txt\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-qm", "initial"]);
        dir
    }

    fn snapshot(dir: &TempDir, options: &SnapshotOptions) -> ChangeSnapshot {
        snapshot_excluding(dir, options, None)
    }

    fn snapshot_excluding(
        dir: &TempDir,
        options: &SnapshotOptions,
        output: Option<&Path>,
    ) -> ChangeSnapshot {
        // Keep focused tests reliable on slow CI while production defaults stay
        // at the deliberately tight 200 ms snapshot budget.
        let mut options = options.clone();
        if options.max_time == SnapshotOptions::default().max_time {
            options.max_time = Duration::from_secs(10);
        }
        ChangeSnapshot::capture_excluding(dir.path(), &options, output).unwrap()
    }

    fn commit_all(dir: &Path) {
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", "snapshot"]);
    }

    fn snapshot_ansi(report: &DiffReport) -> String {
        report.render(&RenderOptions::ansi())
    }

    #[test]
    fn diff_add_snapshot() {
        let dir = repo();
        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::write(dir.path().join("new.txt"), "one\ntwo\n").unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert_snapshot!("diff_add_ansi", snapshot_ansi(&report));
    }

    #[test]
    fn diff_modify_snapshot() {
        let dir = repo();
        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::write(
            dir.path().join("app.txt"),
            "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
        )
        .unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert_snapshot!("diff_modify_ansi", snapshot_ansi(&report));
    }

    #[test]
    fn capture_excluding_skips_a_new_output_but_not_its_neighbor() {
        let dir = repo();
        let output = dir.path().join("run.traj.json");
        let neighbor = dir.path().join("run.traj.json.bak");
        let options = SnapshotOptions::default();
        let before = snapshot_excluding(&dir, &options, Some(&output));

        fs::write(&output, "{\"messages\":[]}\n").unwrap();
        fs::write(&neighbor, "neighbor\n").unwrap();
        let after = snapshot_excluding(&dir, &options, Some(&output));

        assert!(!before.entries.contains_key(Path::new("run.traj.json")));
        assert!(!after.entries.contains_key(Path::new("run.traj.json")));
        assert!(after.entries.contains_key(Path::new("run.traj.json.bak")));
        assert_eq!(after.stats.listed_paths, before.stats.listed_paths + 1);

        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert_eq!(report.files.len(), 1);
        assert_eq!(report.files[0].path, "run.traj.json.bak");

        // The public API still exposes all files for per-step/TUI snapshots.
        let visible = snapshot(&dir, &options);
        assert!(visible.entries.contains_key(Path::new("run.traj.json")));
    }

    #[test]
    fn capture_excluding_skips_a_preexisting_output_file() {
        let dir = repo();
        let output = dir.path().join("run.traj.json");
        fs::write(&output, "before\n").unwrap();
        let options = SnapshotOptions::default();
        let before = snapshot_excluding(&dir, &options, Some(&output));
        let listed_before = before.stats.listed_paths;

        fs::write(&output, "after\n").unwrap();
        let after = snapshot_excluding(&dir, &options, Some(&output));

        assert!(!before.entries.contains_key(Path::new("run.traj.json")));
        assert!(!after.entries.contains_key(Path::new("run.traj.json")));
        assert_eq!(after.stats.listed_paths, listed_before);
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert!(report.is_empty(), "{:?}", report.files);
    }

    #[test]
    fn diff_delete_snapshot() {
        let dir = repo();
        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::remove_file(dir.path().join("delete_me.txt")).unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert_snapshot!("diff_delete_ansi", snapshot_ansi(&report));
    }

    #[test]
    fn focused_modified_diff_has_colour_and_line_numbers() {
        let dir = repo();
        let app = dir.path().join("app.txt");
        let dirty = dir.path().join("dirty.txt");
        let staged = dir.path().join("staged.txt");

        // These are pre-existing dirty/staged changes and must not leak into the diff.
        fs::write(&dirty, "pre-existing dirty\n").unwrap();
        fs::write(&staged, "staged version\n").unwrap();
        git(dir.path(), &["add", "staged.txt"]);

        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::write(
            &app,
            "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
        )
        .unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());

        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert_eq!(
            report.files.len(),
            1,
            "only app.txt changed during the command"
        );
        assert_eq!(report.files[0].path, "app.txt");
        assert_eq!(report.files[0].kind, ChangeKind::Modified);
        assert_eq!(report.files[0].added_lines, 1);
        assert_eq!(report.files[0].removed_lines, 1);
        assert_eq!(report.summary(), "1 file changed, +1 -1");

        let plain = report.render_plain();
        assert!(!plain.contains('\x1b'));
        assert!(plain.contains("app.txt  +1 -1"));
        assert!(plain.contains("-two"));
        assert!(plain.contains("+TWO"));
        assert!(!plain.contains("dirty.txt"));
        assert!(!plain.contains("staged.txt"));

        let ansi = report.render_ansi();
        assert!(
            ansi.contains(&format!("\x1b[{}m", THEME.red)),
            "removed line is red"
        );
        assert!(
            ansi.contains(&format!("\x1b[{}m", THEME.green)),
            "added line is green"
        );
        assert!(
            ansi.contains(&format!("\x1b[{}m", THEME.muted)),
            "context and hunk header are dim"
        );
        assert!(
            ansi.contains(INVERSE),
            "changed token is inverse-highlighted"
        );
    }

    #[test]
    fn added_and_deleted_files_are_reported() {
        let dir = repo();
        let before = snapshot(&dir, &SnapshotOptions::default());

        fs::remove_file(dir.path().join("delete_me.txt")).unwrap();
        fs::write(dir.path().join("new.txt"), "hello\nworld\n").unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());

        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        let added = report
            .files
            .iter()
            .find(|file| file.path == "new.txt")
            .expect("new untracked file is shown");
        assert_eq!(added.kind, ChangeKind::Added);
        assert_eq!(added.added_lines, 2);
        let deleted = report
            .files
            .iter()
            .find(|file| file.path == "delete_me.txt")
            .expect("deleted tracked file is shown");
        assert_eq!(deleted.kind, ChangeKind::Deleted);
        assert_eq!(deleted.removed_lines, 1);

        let plain = report.render_plain();
        assert!(plain.contains("new.txt (new)  +2 -0"));
        assert!(plain.contains("delete_me.txt (deleted)  +0 -1"));
    }

    #[test]
    fn ignored_binary_symlink_and_sensitive_files_are_not_read() {
        let dir = repo();
        fs::write(dir.path().join(".env"), "SECRET=1\n").unwrap();
        fs::write(dir.path().join("ignored.txt"), "ignored\n").unwrap();
        fs::write(dir.path().join("binary.bin"), [0_u8, 1, 2, 3]).unwrap();
        fs::write(dir.path().join("private.pem"), "not really a key\n").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        fs::write(&outside_file, "outside\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_file, dir.path().join("link.txt")).unwrap();
        git(
            dir.path(),
            &["add", "-f", "binary.bin", "private.pem", "link.txt"],
        );

        let before = snapshot(&dir, &SnapshotOptions::default());
        assert!(!before.entries.contains_key(Path::new(".env")));
        assert!(!before.entries.contains_key(Path::new("ignored.txt")));
        assert_eq!(
            before.skipped.get(Path::new("binary.bin")),
            Some(&SkipReason::Binary)
        );
        assert_eq!(
            before.skipped.get(Path::new("private.pem")),
            Some(&SkipReason::Sensitive)
        );
        #[cfg(unix)]
        assert_eq!(
            before.skipped.get(Path::new("link.txt")),
            Some(&SkipReason::Symlink)
        );

        fs::write(dir.path().join(".env"), "SECRET=2\n").unwrap();
        fs::write(dir.path().join("ignored.txt"), "changed ignored\n").unwrap();
        fs::write(dir.path().join("binary.bin"), [9_u8, 8, 7]).unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert!(
            report.is_empty(),
            "ignored/binary/sensitive files never produce diffs"
        );
    }

    #[test]
    fn terminal_escapes_in_content_and_paths_are_sanitized() {
        let dir = repo();
        let before = snapshot(&dir, &SnapshotOptions::default());
        let evil = dir.path().join("evil\x1b[31m.txt");
        fs::write(&evil, "safe \x1b]0;pwned\x07red\x1b[31m\tend\r\n").unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());

        let plain = report.render_plain();
        assert!(plain.contains("evil.txt"), "path escape bytes stripped");
        assert!(plain.contains("safe red    end"));
        assert!(!plain.contains('\x1b'));
        assert!(!plain.contains('\x07'));
        let ansi = report.render_ansi();
        assert!(!ansi.contains("\x1b]0;pwned"));
        assert!(!ansi.contains("\x1b[31m\t"));
    }

    #[test]
    fn long_diffs_collapse_to_the_configured_cap() {
        let dir = repo();
        let old: String = (1..=100).map(|n| format!("old {n}\n")).collect();
        let new: String = (1..=100).map(|n| format!("new {n}\n")).collect();
        fs::write(dir.path().join("long.txt"), old).unwrap();
        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::write(dir.path().join("long.txt"), new).unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());

        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        let options = RenderOptions {
            color: false,
            ascii: false,
            max_lines_per_file: 10,
        };
        let rendered = report.render(&options);
        assert!(rendered.contains("more diff lines"));
        assert!(
            rendered.lines().count() <= 13,
            "header + 10 body + omission"
        );
        assert!(report.render_plain().contains("more diff lines"));
    }

    #[test]
    fn snapshot_budgets_are_enforced() {
        let dir = repo();
        let options = SnapshotOptions {
            max_files: 1,
            ..SnapshotOptions::default()
        };
        let first = snapshot(&dir, &options);
        assert_eq!(first.stats.captured_files, 1);
        assert!(first.stats.skipped_files >= 1);
        assert!(first
            .skipped
            .values()
            .any(|reason| *reason == SkipReason::TooManyFiles));

        let options = SnapshotOptions {
            max_file_bytes: 4,
            ..SnapshotOptions::default()
        };
        let second = snapshot(&dir, &options);
        assert!(second
            .skipped
            .values()
            .any(|reason| *reason == SkipReason::TooLarge));
    }

    #[test]
    fn deletion_of_an_empty_file_is_still_a_change() {
        let dir = repo();
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        git(dir.path(), &["add", "empty.txt"]);
        git(dir.path(), &["commit", "-qm", "empty"]);
        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::remove_file(dir.path().join("empty.txt")).unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        let deleted = report
            .files
            .iter()
            .find(|file| file.path == "empty.txt")
            .expect("empty deleted file still has a file header");
        assert_eq!(deleted.kind, ChangeKind::Deleted);
        assert_eq!(deleted.added_lines, 0);
        assert_eq!(deleted.removed_lines, 0);
    }

    #[test]
    fn default_snapshot_budgets_are_tight() {
        let options = SnapshotOptions::default();
        assert_eq!(options.max_files, 1000);
        assert_eq!(options.max_total_bytes, 4 * 1024 * 1024);
        assert_eq!(options.max_time, Duration::from_millis(200));
    }

    #[cfg(unix)]
    #[test]
    fn parent_symlinks_are_never_traversed() {
        let dir = repo();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/inside.txt"), "inside\n").unwrap();
        commit_all(dir.path());

        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(outside.path().join("sub")).unwrap();
        fs::write(outside.path().join("sub/inside.txt"), "OUTSIDE\n").unwrap();

        let before = snapshot(&dir, &SnapshotOptions::default());
        fs::remove_dir_all(dir.path().join("sub")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("sub"), dir.path().join("sub")).unwrap();
        let after = snapshot(&dir, &SnapshotOptions::default());

        assert_eq!(
            after.skipped.get(Path::new("sub/inside.txt")),
            Some(&SkipReason::Symlink)
        );
        assert!(!after.entries.contains_key(Path::new("sub/inside.txt")));
        assert!(!after.stats.incomplete);
        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert!(
            report.is_empty(),
            "skipped parent-symlink descendants do not become false deletions"
        );
    }

    #[test]
    fn binary_bytes_count_against_the_snapshot_budget() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        let binary = [0_u8, 1, 2, 3, 4, 5, 6, 7];
        fs::write(dir.path().join("blob.bin"), binary).unwrap();
        commit_all(dir.path());

        let options = SnapshotOptions {
            max_total_bytes: 64,
            ..SnapshotOptions::default()
        };
        let captured = snapshot(&dir, &options);
        assert_eq!(
            captured.skipped.get(Path::new("blob.bin")),
            Some(&SkipReason::Binary)
        );
        assert_eq!(captured.stats.bytes_read, binary.len());
    }

    #[test]
    fn incomplete_snapshots_do_not_report_false_deletions() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        fs::write(dir.path().join("z.txt"), "ok\n").unwrap();
        commit_all(dir.path());

        let options = SnapshotOptions {
            max_total_bytes: 10,
            ..SnapshotOptions::default()
        };
        let before = snapshot(&dir, &options);
        assert_eq!(before.entries.get(Path::new("z.txt")).unwrap().text, "ok\n");
        assert!(!before.stats.incomplete);

        fs::write(dir.path().join("a.bin"), [0_u8; 10]).unwrap();
        let after = snapshot(&dir, &options);
        assert!(after.stats.incomplete, "binary bytes exhausted the budget");
        assert_eq!(after.stats.bytes_read, 10);
        assert!(!after.entries.contains_key(Path::new("z.txt")));

        let report = diff_snapshots(&before, &after, &DiffOptions::default());
        assert!(
            report.is_empty(),
            "an incomplete after snapshot must not make z.txt look deleted"
        );
        assert!(report.truncated);
    }
}
