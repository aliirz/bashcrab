//! Compact projections of Bash results. No command is executed for presentation.
use super::{
    conversation_glyph, conversation_preview_tail, format_duration, paint, paint_intent_label,
    sanitize_terminal_text, secondary, DisplayCaps, ERROR, WARNING,
};
use crate::agent::intent::{classify_command, parse_test_summary, IntentKind};
use unicode_width::UnicodeWidthStr;

struct ResultView {
    kind: IntentKind,
    label: String,
    summary: Option<String>,
    quiet: bool,
}

impl ResultView {
    fn new(command: &str, output: Option<&str>) -> Self {
        let intent = classify_command(command);
        let kind = intent.primary_kind();
        let mut view = Self {
            kind,
            label: sanitize_terminal_text(&intent.label()).replace('\n', " "),
            summary: None,
            quiet: false,
        };
        let Some(output) = output else { return view };
        // Mixed scripts may contain output from several unrelated commands.
        if intent.segments.len() > 1 && !intent.is_exploring() {
            view.kind = IntentKind::Run;
            return view;
        }
        let cmd = command.trim();
        view.summary = match kind {
            IntentKind::Test => parse_test_summary(output),
            IntentKind::Read | IntentKind::Search | IntentKind::List => {
                let n = output.lines().count();
                Some(format!("{n} line{}", if n == 1 { "" } else { "s" }))
            }
            IntentKind::Git
                if matches!(
                    cmd,
                    "git status --short" | "git status -s" | "git status --porcelain"
                ) =>
            {
                let n = output.lines().count();
                if n == 0 {
                    Some("clean".into())
                } else if output.lines().all(|s| s.as_bytes().get(2) == Some(&b' ')) {
                    Some(format!("{n} changed path{}", if n == 1 { "" } else { "s" }))
                } else {
                    None
                }
            }
            IntentKind::Git
                if cmd.starts_with("git diff")
                    && cmd
                        .split_whitespace()
                        .any(|s| s == "--stat" || s == "--shortstat") =>
            {
                output
                    .lines()
                    .last()
                    .map(str::trim)
                    .filter(|s| {
                        s.len() < 100
                            && s.starts_with(|c: char| c.is_ascii_digit())
                            && (s.contains(" file changed") || s.contains(" files changed"))
                    })
                    .map(str::to_owned)
            }
            IntentKind::Build
                if cmd.starts_with("cargo ")
                    && output
                        .lines()
                        .last()
                        .is_some_and(|s| s.trim().starts_with("Finished ")) =>
            {
                Some("finished".to_string())
            }
            _ => None,
        };
        view.quiet = view.summary.is_some()
            && !kind.is_exploring()
            && !output.lines().any(|s| {
                let s = s.trim_start();
                s.starts_with("warning") || s.starts_with("WARN") || diagnostic(s)
            });
        view
    }

    fn header(
        &self,
        code: Option<i32>,
        timed_out: bool,
        duration_ms: u64,
        caps: DisplayCaps,
    ) -> String {
        let glyph = conversation_glyph(code, timed_out, caps);
        let label = paint_intent_label(&self.label, caps);
        let mut head = format!("{glyph} {label}");
        let mut meta = Vec::new();
        if timed_out {
            meta.push(paint(caps, WARNING, "timeout"));
        } else if let Some(code) = code.filter(|c| *c != 0) {
            meta.push(paint(caps, ERROR, &format!("exit {code}")));
        }
        if let Some(summary) = &self.summary {
            meta.push(secondary(caps, summary));
        }
        if duration_ms >= 1000 {
            meta.push(secondary(caps, &format_duration(duration_ms)));
        }
        if !meta.is_empty() {
            let info = meta.join(&secondary(caps, " · "));
            let pad = if caps.interactive {
                let used =
                    sanitize_terminal_text(&head).width() + sanitize_terminal_text(&info).width();
                super::terminal_width()
                    .min(100)
                    .saturating_sub(used + 1)
                    .max(2)
            } else {
                2
            };
            head.push_str(&" ".repeat(pad));
            head.push_str(&info);
        }
        head
    }
}

pub fn conversation_intent_header(
    command: &str,
    returncode: Option<i32>,
    timed_out: bool,
    output: Option<&str>,
    caps: DisplayCaps,
) -> String {
    let output = output.map(sanitize_terminal_text);
    ResultView::new(command, output.as_deref()).header(returncode, timed_out, 0, caps)
}

fn diagnostic(line: &str) -> bool {
    let s = line.trim_start();
    s.starts_with("error:")
        || s.starts_with("error[")
        || s.starts_with("ERROR ")
        || s.starts_with("FAIL ")
        || s.starts_with("FAILED ")
        || s.starts_with("E   ")
        || s.starts_with("Traceback (")
        || s.contains(" panicked at ")
        || s.contains("AssertionError")
}

/// Show the first useful diagnostic when the final twelve lines are boilerplate.
/// Preserve the tail on unrecognized failures, timeouts and generic commands.
pub fn conversation_collapsed_output(
    command: &str,
    output: &str,
    returncode: i32,
    duration_ms: u64,
    timed_out: bool,
    caps: DisplayCaps,
) -> Vec<String> {
    let output = sanitize_terminal_text(output);
    let view = ResultView::new(command, Some(&output));
    let mut lines = vec![view.header(Some(returncode), timed_out, duration_ms, caps)];
    let failed = timed_out || returncode != 0;
    if !failed && view.quiet {
        return lines;
    }
    let limit = conversation_preview_tail(view.kind, returncode, timed_out);
    if limit == 0 {
        return lines;
    }
    let all: Vec<_> = output.lines().collect();
    let mut start = all.len().saturating_sub(limit);
    if failed && start > 0 {
        if let Some(index) = all[..start].iter().position(|s| diagnostic(s)) {
            start = index.saturating_sub(1);
        }
    }
    let end = (start + limit).min(all.len());
    if start > 0 {
        lines.push(secondary(
            caps,
            &format!(
                "  … {start} earlier line{} · ctrl+o to expand",
                if start == 1 { "" } else { "s" }
            ),
        ));
    }
    let width = super::terminal_width().saturating_sub(4);
    let mut clipped = false;
    for line in &all[start..end] {
        let mut line = *line;
        let short;
        if line.width() > width {
            let mut columns = 0;
            let end = line
                .char_indices()
                .find(|(_, c)| {
                    columns += unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
                    columns > width
                })
                .map_or(line.len(), |(idx, _)| idx);
            short = format!("{}…", &line[..end]);
            line = &short;
            clipped = true;
        }
        if failed && diagnostic(line) {
            lines.push(format!("  {}", paint(caps, ERROR, line)));
        } else {
            lines.push(format!("  {line}"));
        }
    }
    if clipped && start == 0 {
        lines.push(secondary(caps, "  … ctrl+o to expand"));
    }
    if end < all.len() {
        lines.push(secondary(
            caps,
            &format!("  … {} more lines", all.len() - end),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(cmd: &str, output: &str, code: i32) -> Vec<String> {
        conversation_collapsed_output(cmd, output, code, 4100, false, DisplayCaps::plain())
    }

    #[test]
    fn recognized_successes_are_one_line() {
        let cargo = "test result: ok. 7 passed; 0 failed; 2 ignored\ntest result: ok. 2 passed; 0 failed; 0 ignored\ntest result: ok. 0 passed; 0 failed; 0 ignored\n";
        for (cmd, output, want) in [
            ("cargo test", cargo, "9 passed · 0 failed · 2 ignored"),
            (
                "python3 -m pytest",
                "==== 4 passed, 2 skipped in 0.9s ====",
                "4 passed · 2 skipped",
            ),
            ("pnpm test", "Tests:  18 passed, 18 total\n", "18 passed"),
            ("pnpm vitest", "Tests  3 passed (3)\n", "3 passed"),
            ("git status --short", " M foo\n?? bar\n", "2 changed paths"),
            (
                "git diff --stat",
                " 1 file changed, 2 insertions(+)",
                "1 file changed",
            ),
            ("cargo check", "   Finished dev profile in 0.9s", "finished"),
            ("rg -n needle src", "foo:needle\nbar:needle", "2 lines"),
        ] {
            let lines = render(cmd, output, 0);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].contains(want), "{lines:?}");
            assert!(lines[0].contains("4.1 s"));
            assert!(!lines[0].contains("ctrl+o"));
        }
    }

    #[test]
    fn preserve_uncertain_results_and_diagnostics() {
        for (cmd, output) in [
            ("pnpm test", "custom test complete"),
            ("cargo check", "warning: xyz\nFinished dev profile"),
            ("cat a.rs && cargo test", "custom test complete"),
            ("git status --short", "bad output"),
        ] {
            let lines = render(cmd, output, 0);
            assert!(lines.len() > 1, "{lines:?}");
        }
        let output = format!(
            "compiling\nerror[E0100]: missing lifetime\n  --> lib.rs:2\n{}",
            "noise\n".repeat(50)
        );
        let lines = render("cargo test", &output, 101);
        assert!(lines[0].contains("exit 101"));
        assert!(lines[2].contains("error[E0100]"));
        assert!(lines[3].contains("lib.rs:2"));
        assert!(lines.last().unwrap().contains("more lines"));
        let timed = conversation_collapsed_output(
            "cat x",
            "before timeout",
            0,
            1,
            true,
            DisplayCaps::plain(),
        );
        assert!(timed[0].contains("timeout"));
        assert!(timed[1].contains("before timeout"));
    }

    #[test]
    fn hostile_command_and_result_never_inject_styles() {
        let lines = render("cat '\x1b[2Jx.rs'", "\x1b[31mbad\x1b[0m", 1);
        assert!(!lines.join("").contains('\x1b'));
        assert!(lines[1].contains("bad"));
    }

    #[test]
    fn grouped_failures_retain_command_and_error() {
        let mut items = vec![("cat a.rs".to_owned(), "hello".to_owned(), 0, false); 4];
        let lines = super::super::conversation_explored_block(&items, DisplayCaps::plain());
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("4 reads"));
        items.push(("cat bad.rs".to_owned(), "file missing".to_owned(), 1, false));
        let all =
            super::super::conversation_explored_block(&items, DisplayCaps::plain()).join("\n");
        assert!(all.contains("bad.rs"));
        assert!(all.contains("file missing"));
    }
}
