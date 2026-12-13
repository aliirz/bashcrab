//! Presentation state for the CLI's default plain frontend (not the Ledger).

use super::display::{self, DisplayCaps};
use super::hooks::ResponseMetadata;
use super::plain_markdown;
use super::plain_repo::RunRepo;
use super::plain_theme::THEME;
use std::path::Path;

pub(super) struct PlainTranscript {
    repo: RunRepo,
    pub started: bool,
    /// Cost of the returned response, not the cumulative cost before the call.
    pub reply_cost: Option<f64>,
    /// Display-only model/token metadata for the reply currently being shown.
    pub reply_metadata: Option<ResponseMetadata>,
}

impl PlainTranscript {
    pub fn new(cwd: Option<&Path>, output_path: Option<&Path>) -> Self {
        Self {
            repo: RunRepo::start(cwd, output_path),
            started: false,
            reply_cost: None,
            reply_metadata: None,
        }
    }

    pub fn begin(&mut self, model: &str, mode: &str, task: &str, caps: DisplayCaps) -> Vec<String> {
        self.started = true;
        let context = format!(
            "{} · {} · {}",
            single_line(model),
            mode.to_ascii_lowercase(),
            self.repo.label()
        );
        let mut lines = vec![display::paint(caps, THEME.muted, &context)];
        let task = display::sanitize_terminal_text(task);
        let mut task = task.lines();
        lines.push(format!(
            "{} {}",
            display::paint(caps, THEME.muted, "task:"),
            task.next().unwrap_or_default()
        ));
        lines.extend(task.map(|line| format!("      {line}")));
        lines
    }

    pub fn finish(
        &self,
        status: &str,
        steps: u64,
        total: f64,
        elapsed: u64,
        path: Option<&Path>,
        caps: DisplayCaps,
    ) -> Vec<String> {
        let mut out = vec![
            String::new(),
            display::summary_line(status, steps, total, elapsed, None, caps),
        ];
        out.extend(
            self.repo
                .finish()
                .into_iter()
                .map(|line| format!("  {}", display::paint(caps, THEME.muted, &line))),
        );
        if let Some(path) = path {
            out.push(format!(
                "  {}",
                display::paint(
                    caps,
                    THEME.muted,
                    &format!("trajectory: {}", single_line(&path.to_string_lossy()))
                )
            ));
            out.push(format!(
                "  {}",
                display::paint(
                    caps,
                    THEME.muted,
                    &format!("inspect: {}", inspect_command(path))
                )
            ));
        }
        out
    }
}

/// The verified `bashcrab-extra` syntax (`inspect` accepts a path, default `.`).
/// Keep this on its own line from the human-readable trajectory display.
fn inspect_command(path: &Path) -> String {
    let guard = if option_like_relative(path) {
        "-- "
    } else {
        ""
    };
    format!("bashcrab-extra inspect {guard}{}", shell_quote_path(path))
}

fn option_like_relative(path: &Path) -> bool {
    if path.is_absolute() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().first() == Some(&b'-')
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().starts_with('-')
    }
}

#[cfg(unix)]
fn shell_quote_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    shell_quote_bytes(path.as_os_str().as_bytes())
}

#[cfg(not(unix))]
fn shell_quote_path(path: &Path) -> String {
    shell_quote_bytes(path.to_string_lossy().as_bytes())
}

fn shell_quote_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "''".into();
    }
    if bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(byte))
    {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) if text.chars().any(shell_needs_ansi_c) => shell_quote_ansi_c(text),
        Ok(text) => format!("'{}'", text.replace('\'', "'\"'\"'")),
        Err(_) => shell_quote_ansi_c_bytes(bytes),
    }
}

fn shell_needs_ansi_c(c: char) -> bool {
    c.is_control() || is_bidi_control(c)
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn shell_quote_ansi_c(text: &str) -> String {
    let mut out = String::from("$'");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if shell_needs_ansi_c(c) => {
                // Older Bash releases (including macOS 3.2) do not expand
                // \uHHHH in ANSI-C quotes. Escape the UTF-8 bytes with \xHH,
                // which preserves the exact path bytes on every Bash.
                for byte in c.to_string().as_bytes() {
                    out.push_str(&format!("\\x{byte:02x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn shell_quote_ansi_c_bytes(bytes: &[u8]) -> String {
    let mut out = String::from("$'");
    for &byte in bytes {
        match byte {
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            b'\\' => out.push_str("\\\\"),
            b'\'' => out.push_str("\\'"),
            0x20..=0x7e => out.push(char::from(byte)),
            _ => out.push_str(&format!("\\x{byte:02x}")),
        }
    }
    out.push('\'');
    out
}

fn single_line(text: &str) -> String {
    display::sanitize_terminal_text(text).replace('\n', " ")
}

/// A dim metadata line followed by the assistant's visible prose. The metadata
/// is display-only: it never rewrites the response or estimates missing usage.
pub(super) fn step(
    step: u64,
    cost: Option<f64>,
    metadata: Option<&ResponseMetadata>,
    thought: &str,
    caps: DisplayCaps,
) -> Vec<String> {
    let meta = metadata_line(step, cost, metadata, caps);
    let mut out = vec![String::new(), meta];
    out.extend(plain_markdown::render(thought, caps));
    out
}

fn metadata_line(
    step: u64,
    cost: Option<f64>,
    metadata: Option<&ResponseMetadata>,
    caps: DisplayCaps,
) -> String {
    let model = metadata
        .and_then(|meta| meta.model.as_deref())
        .map(single_line)
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| "model unavailable".into());
    let tokens = token_summary(metadata);
    let cost = cost.map(price).unwrap_or_else(|| "cost unavailable".into());
    let glyph = if caps.unicode { "▸" } else { ">" };
    display::paint(
        caps,
        THEME.muted,
        &format!("{glyph} step {step} · {cost} · {model} · {tokens}"),
    )
}

fn token_summary(metadata: Option<&ResponseMetadata>) -> String {
    let Some(metadata) = metadata else {
        return "tokens unavailable".into();
    };
    match (metadata.input_tokens, metadata.output_tokens) {
        (Some(input), Some(output)) => format!("{input} in · {output} out tokens"),
        _ => match metadata.total_tokens {
            Some(total) => format!("{total} tokens"),
            None => match (metadata.input_tokens, metadata.output_tokens) {
                (Some(input), None) => format!("{input} input tokens"),
                (None, Some(output)) => format!("{output} output tokens"),
                (None, None) => "tokens unavailable".into(),
                (Some(_), Some(_)) => unreachable!(),
            },
        },
    }
}

pub(super) fn price(cost: f64) -> String {
    if cost != 0.0 && cost.abs() < 1e-8 {
        return format!("${cost:.3e}");
    }
    let mut text = format!("${cost:.8}");
    // Keep four decimals for round costs, more for small metered replies.
    for _ in 0..4 {
        if !text.ends_with('0') {
            break;
        }
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::display::DisplayCaps;
    use regex::Regex;
    use std::fs;
    use std::path::{Path, PathBuf};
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

    fn normalize(text: &str, root: &Path) -> String {
        let mut text = text.replace(&root.display().to_string(), "<REPO>");
        if let Ok(canonical) = root.canonicalize() {
            text = text.replace(&canonical.display().to_string(), "<REPO>");
        }
        text = Regex::new(r"\b[0-9a-f]{7,40}\b")
            .unwrap()
            .replace_all(&text, "<HASH>")
            .into_owned();
        format!("{}\n", text.trim_end())
    }

    fn finish_with_worktree(caps: DisplayCaps) -> String {
        let dir = repo();
        let transcript = PlainTranscript::new(Some(dir.path()), None);
        fs::write(dir.path().join("tracked.txt"), "two\n").unwrap();
        let path = PathBuf::from("/tmp/bashcrab fixture/it's a run.traj.json");
        let text = transcript
            .finish("Submitted", 1, 0.0003, 12, Some(&path), caps)
            .join("\n");
        normalize(&text, dir.path())
    }

    #[test]
    fn finish_color_snapshot() {
        insta::assert_snapshot!("finish_ansi", finish_with_worktree(DisplayCaps::ansi()));
    }

    #[test]
    fn finish_no_color_snapshot() {
        insta::assert_snapshot!(
            "finish_no_color",
            finish_with_worktree(DisplayCaps::plain())
        );
    }

    #[cfg(unix)]
    #[test]
    fn inspect_command_shell_quotes_a_single_quote_in_the_path() {
        let path = Path::new("/tmp/it's a repo/run.traj.json");
        let command = inspect_command(path);
        assert_eq!(
            command,
            "bashcrab-extra inspect '/tmp/it'\"'\"'s a repo/run.traj.json'"
        );
        let quoted = command
            .strip_prefix("bashcrab-extra inspect ")
            .expect("inspect command");
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {quoted}"))
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, path.to_string_lossy().as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn inspect_command_keeps_control_characters_on_one_line_and_usable() {
        let path = Path::new("/tmp/it's\ncontrol\x1b[31m/run.traj.json");
        let command = inspect_command(path);
        assert!(!command.contains('\n'), "{command:?}");
        assert!(!command.contains('\x1b'), "{command:?}");
        let quoted = command
            .strip_prefix("bashcrab-extra inspect ")
            .expect("inspect command");
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("printf %s {quoted}"))
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, path.to_string_lossy().as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn inspect_command_preserves_non_utf8_path_bytes() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let bytes = b"/tmp/non\x80utf8/run.traj.json";
        let path = PathBuf::from(OsString::from_vec(bytes.to_vec()));
        let command = inspect_command(&path);
        let quoted = command
            .strip_prefix("bashcrab-extra inspect ")
            .expect("inspect command");
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("printf %s {quoted}"))
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, bytes);
    }

    #[cfg(unix)]
    #[test]
    fn inspect_command_escapes_unicode_controls_and_bidi_for_bash() {
        let path = Path::new("/tmp/\u{85}\u{202e}run.traj.json");
        let command = inspect_command(path);
        assert!(!command.contains('\u{85}'), "{command:?}");
        assert!(!command.contains('\u{202e}'), "{command:?}");
        assert!(command.contains("\\xc2\\x85"), "{command:?}");
        assert!(command.contains("\\xe2\\x80\\xae"), "{command:?}");
        let quoted = command
            .strip_prefix("bashcrab-extra inspect ")
            .expect("inspect command");
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("printf %s {quoted}"))
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, path.to_string_lossy().as_bytes());
    }

    #[test]
    fn inspect_command_guards_option_like_relative_paths() {
        let command = inspect_command(Path::new("-leading-option.traj.json"));
        assert_eq!(
            command,
            "bashcrab-extra inspect -- -leading-option.traj.json"
        );
    }

    #[test]
    fn finish_keeps_the_plain_trajectory_path_distinct_from_inspect() {
        let transcript = PlainTranscript::new(None, None);
        let path = Path::new("/tmp/it's\ncontrol\x1b[31m/run.traj.json");
        let lines = transcript.finish("Submitted", 1, 0.0003, 12, Some(path), DisplayCaps::plain());
        let text = lines.join("\n");
        assert!(!text.contains('\x1b'), "{text:?}");
        assert_eq!(
            text.lines()
                .filter(|line| line.trim_start().starts_with("trajectory: "))
                .count(),
            1,
            "{text}"
        );
        assert_eq!(
            text.lines()
                .filter(|line| line
                    .trim_start()
                    .starts_with("inspect: bashcrab-extra inspect "))
                .count(),
            1,
            "{text}"
        );
    }
}

#[cfg(test)]
mod plain_step_tests {
    use super::*;
    use insta::assert_snapshot;

    fn metadata() -> ResponseMetadata {
        ResponseMetadata {
            model: Some("synthetic/plain".into()),
            input_tokens: Some(12),
            output_tokens: Some(34),
            total_tokens: Some(46),
        }
    }

    fn sample() -> &'static str {
        "**Reasoning:** use `cargo test` for the check.\n- keep this bullet\nUnclosed **markup stays literal."
    }

    #[test]
    fn begin_context_and_task_color_snapshot() {
        let mut transcript = PlainTranscript::new(None, None);
        let lines = transcript.begin(
            "synthetic/plain",
            "YOLO",
            "show the **task**\nand its second line",
            DisplayCaps::ansi(),
        );
        assert_snapshot!("plain_begin_ansi", lines.join("\n"));
    }

    #[test]
    fn begin_context_and_task_no_color_snapshot() {
        let mut transcript = PlainTranscript::new(None, None);
        let lines = transcript.begin(
            "synthetic/plain",
            "YOLO",
            "show the **task**\nand its second line",
            DisplayCaps::plain(),
        );
        assert_snapshot!("plain_begin_no_color", lines.join("\n"));
    }

    #[test]
    fn step_metadata_color_snapshot() {
        assert_snapshot!(
            "plain_step_metadata_ansi",
            step(
                2,
                Some(0.0003),
                Some(&metadata()),
                sample(),
                DisplayCaps::ansi()
            )
            .join("\n")
        );
    }

    #[test]
    fn step_metadata_no_color_snapshot() {
        assert_snapshot!(
            "plain_step_metadata_no_color",
            step(
                2,
                Some(0.0003),
                Some(&metadata()),
                sample(),
                DisplayCaps::plain()
            )
            .join("\n")
        );
    }

    #[test]
    fn missing_usage_is_unavailable_not_zero() {
        let metadata = ResponseMetadata {
            model: Some("synthetic".into()),
            ..ResponseMetadata::default()
        };
        let rendered = step(
            1,
            Some(1.0),
            Some(&metadata),
            "answer",
            DisplayCaps::plain(),
        )
        .join("\n");
        assert!(rendered.contains("synthetic"));
        assert!(rendered.contains("tokens unavailable"));
        assert!(!rendered.contains("0 tokens"));
    }

    #[test]
    fn reported_zero_tokens_and_total_only_are_preserved() {
        let zero = ResponseMetadata {
            model: Some("synthetic".into()),
            input_tokens: Some(0),
            output_tokens: Some(0),
            total_tokens: Some(0),
        };
        let rendered = step(1, Some(0.0), Some(&zero), "answer", DisplayCaps::plain()).join("\n");
        assert!(rendered.contains("0 in · 0 out tokens"));
        let total = ResponseMetadata {
            model: Some("synthetic".into()),
            total_tokens: Some(46),
            ..ResponseMetadata::default()
        };
        assert!(
            step(1, Some(0.0), Some(&total), "answer", DisplayCaps::plain())
                .join("\n")
                .contains("46 tokens")
        );
    }

    #[test]
    fn long_piped_answer_is_not_split_or_wrapped() {
        let long = "x".repeat(500);
        let rendered = step(1, Some(0.0), None, &long, DisplayCaps::plain()).join("\n");
        assert!(rendered.lines().any(|line| line == long));
    }

    #[test]
    fn price_keeps_sub_cent_costs_visible() {
        assert_eq!(price(0.0003), "$0.0003");
        assert_eq!(price(0.000125), "$0.000125");
        assert_eq!(price(0.1 + 0.2), "$0.3000");
        assert_ne!(price(0.00003), "$0.0000");
    }
}
