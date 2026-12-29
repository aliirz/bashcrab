//! Compact projections of Bash results. No command is executed for presentation.
use super::{
    conversation_glyph, format_duration, paint, paint_intent_label, sanitize_terminal_text,
    secondary, DisplayCaps, ERROR, WARNING,
};
use crate::agent::intent::{classify_command, has_check_segment, parse_test_summary, IntentKind};
use unicode_width::UnicodeWidthStr;

/// Warning lines shown under a successful test, build or lint.
const WARNING_LINES: usize = 3;
/// Lines shown from the first diagnostic of a failed test, build or lint.
const DIAGNOSTIC_LINES: usize = 6;
/// Trailing non-empty lines shown under any other failure.
const FAILURE_TAIL: usize = 3;

struct ResultView {
    label: String,
    summary: Option<String>,
    /// A test, build or lint runs somewhere in the script.
    check: bool,
}

fn line_count(n: usize) -> String {
    format!("{n} line{}", if n == 1 { "" } else { "s" })
}

impl ResultView {
    fn new(command: &str, output: Option<&str>) -> Self {
        let intent = classify_command(command);
        let kind = intent.primary_kind();
        let mut view = Self {
            label: sanitize_terminal_text(&intent.label()).replace('\n', " "),
            summary: None,
            check: intent
                .segments
                .iter()
                .any(|s| matches!(s.kind, IntentKind::Test | IntentKind::Build))
                || has_check_segment(command),
        };
        let Some(output) = output else { return view };
        // Mixed scripts may contain output from several unrelated commands.
        if intent.segments.len() > 1 && !intent.is_exploring() {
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
        || s.starts_with(['✗', '×', '⨯'])
        || s.contains(" panicked at ")
        || s.contains("AssertionError")
        || s.contains("Failed to compile")
        || s.contains("Type error")
        || s.contains("error TS")
}

fn warning(line: &str) -> bool {
    let s = line.trim_start();
    let lower = s.to_ascii_lowercase();
    let word = |prefix: &str| {
        lower
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    word("warning")
        || s.starts_with("WARN")
        || s.starts_with('⚠')
        || lower.starts_with("[warn")
        || lower.starts_with("npm warn")
        || lower.contains(": warning:")
        || lower.contains(": warning ")
        || lower.contains("warning ts")
        // ESLint: `12:5  warning  'x' is never used`.
        || (s.starts_with(|c: char| c.is_ascii_digit())
            && s.split_whitespace().nth(1) == Some("warning"))
}

/// A successful step shows its header only, plus a few warnings from a check.
/// A failed check starts at its first diagnostic. Other failures show a short tail.
pub fn conversation_collapsed_output(
    command: &str,
    output: &str,
    returncode: i32,
    duration_ms: u64,
    timed_out: bool,
    caps: DisplayCaps,
) -> Vec<String> {
    let output = sanitize_terminal_text(output);
    let mut view = ResultView::new(command, Some(&output));
    let failed = timed_out || returncode != 0;
    let all: Vec<_> = output.lines().collect();
    if !failed && view.summary.is_none() && !all.is_empty() {
        view.summary = Some(line_count(all.len()));
    }
    let mut lines = vec![view.header(Some(returncode), timed_out, duration_ms, caps)];
    let filled: Vec<&str> = all
        .iter()
        .copied()
        .filter(|s| !s.trim().is_empty())
        .collect();

    let (shown, mut hidden): (Vec<&str>, bool) = if !failed {
        if !view.check {
            return lines;
        }
        let warnings: Vec<&str> = filled.iter().copied().filter(|s| warning(s)).collect();
        let more = warnings.len() > WARNING_LINES;
        (warnings.into_iter().take(WARNING_LINES).collect(), more)
    } else if let Some(start) = all
        .iter()
        .position(|s| diagnostic(s))
        .filter(|_| view.check)
    {
        let end = (start + DIAGNOSTIC_LINES).min(all.len());
        let mut shown = all[start..end].to_vec();
        while shown.last().is_some_and(|s| s.trim().is_empty()) {
            shown.pop();
        }
        let hidden = all[..start]
            .iter()
            .chain(&all[end..])
            .any(|s| !s.trim().is_empty());
        (shown, hidden)
    } else {
        let start = filled.len().saturating_sub(FAILURE_TAIL);
        (filled[start..].to_vec(), start > 0)
    };

    let width = super::terminal_width().saturating_sub(4);
    for line in shown {
        let mut line = line;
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
            hidden = true;
        }
        if failed && diagnostic(line) {
            lines.push(format!("  {}", paint(caps, ERROR, line)));
        } else {
            lines.push(format!("  {line}"));
        }
    }
    if hidden {
        lines.push(secondary(caps, "  … ctrl+o to expand"));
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
        for cmd in ["pnpm test", "cat a.rs && cargo test", "git status --short"] {
            let lines = render(cmd, "custom test complete", 0);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].ends_with("  1 line · 4.1 s"), "{lines:?}");
        }
        let lines = render("cargo check", "warning: xyz\nFinished dev profile", 0);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("finished"));
        assert_eq!(lines[1], "  warning: xyz");

        let output = format!(
            "compiling\nerror[E0100]: missing lifetime\n  --> lib.rs:2\n{}",
            "noise\n".repeat(50)
        );
        let lines = render("cargo test", &output, 101);
        assert!(lines[0].contains("exit 101"));
        assert_eq!(lines[1], "  error[E0100]: missing lifetime");
        assert!(lines[2].contains("lib.rs:2"));
        assert_eq!(lines.len(), 8, "{lines:?}");
        assert_eq!(lines.last().unwrap(), "  … ctrl+o to expand");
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

    fn padded(total: usize, tail: &str) -> String {
        let head: String = (1..=total - tail.lines().count())
            .map(|n| format!("const row{n} = {n};\n"))
            .collect();
        head + tail
    }

    #[test]
    fn noisy_mixed_scripts_are_one_line_on_success() {
        let cases = [
            (
                "pnpm --filter @tra/agent-tools build && cat auth.ts && cat flow-list.tsx && cat app/layout.tsx",
                padded(316, "        {process.env.MEMBER_CHAT_ENABLED === 'true' &&\n          <MemberAssistant key={memberNo} />}\n\n\n        <div className=\"mt-6\">{children}</div>\n      </div>\n    );\n  }\n"),
                "Build  pnpm --filter @tra/agent-tools build · Read  auth.ts · Read  flow-list.tsx · …",
                "316 lines",
            ),
            (
                "cat > components/nav/app-nav.tsx <<'EOF'\n'use client'\nimport Link from 'next/link'\nexport function AppNav() {}\nEOF\nrg -n 'export' lib/api/flows.ts",
                padded(130, "export async function getFlowStats(token: string, flowId: string): Promise<FlowStats> {\nexport async function listDispatches(\nimport { notFound } from 'next/navigation';\n"),
                "Edit  components/nav/app-nav.tsx · Edit  \"export\" in lib/api/flows.ts",
                "130 lines",
            ),
            (
                "cat components/member/search-page.tsx; rg -A22 'interface (DeliverySummary|FlowDefinition)' lib/api/flows.ts; cat components/flows/flow-editor.tsx; git status --short",
                padded(408, " M ../../../services/central-api/src/index.ts\n M ../../../services/central-api/src/suppressions/store.ts\n?? lib/product.ts\n?? ../test-results/\n"),
                "Read  components/member/search-page.tsx · Search  -A22",
                "408 lines",
            ),
        ];
        for (cmd, output, label, count) in cases {
            let lines = render(cmd, &output, 0);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].contains(label), "{lines:?}");
            assert!(
                lines[0].ends_with(&format!("  {count} · 4.1 s")),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn every_kind_is_one_line_on_success() {
        for cmd in [
            "node x.js",
            "pnpm build",
            "git log",
            "mkdir out",
            "cat a.rs",
        ] {
            let lines = render(cmd, "a\nb\nc\n", 0);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].ends_with("  3 lines · 4.1 s"), "{lines:?}");
        }
        let lines =
            conversation_collapsed_output("mkdir out", "", 0, 5, false, DisplayCaps::plain());
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains("line"), "{lines:?}");
    }

    #[test]
    fn successful_checks_show_up_to_three_warnings() {
        let output = "start\nwarning: one\n  12:5  warning  two\n⚠ three\nWARN four\n✖ 4 problems (0 errors, 4 warnings)\n";
        for cmd in ["cargo test", "pnpm build", "pnpm lint", "npx eslint src"] {
            let lines = render(cmd, output, 0);
            assert_eq!(
                lines[1..],
                [
                    "  warning: one",
                    "    12:5  warning  two",
                    "  ⚠ three",
                    "  … ctrl+o to expand"
                ],
                "{cmd}"
            );
        }
        assert_eq!(render("node x.js", output, 0).len(), 1);
        assert_eq!(
            render("pnpm lint", "warnings_total = 0\n0 warnings\n", 0).len(),
            1
        );
    }

    #[test]
    fn failed_build_shows_its_diagnostics() {
        let output = format!(
            "{}Failed to compile.\n\n./app/page.tsx:3:7\nType error: Type 'string' is not assignable to type 'number'.\n{}",
            "Creating an optimized production build ...\n".repeat(20),
            "ELIFECYCLE Command failed.\n".repeat(20)
        );
        let lines = render("pnpm build", &output, 1);
        assert!(lines[0].contains("exit 1"));
        assert_eq!(lines.len(), 8, "{lines:?}");
        assert_eq!(lines[1], "  Failed to compile.");
        assert_eq!(lines[3], "  ./app/page.tsx:3:7");
        assert!(lines[4].contains("Type error:"));
        assert_eq!(lines[7], "  … ctrl+o to expand");
        for first in [
            "Type error: x",
            "a.ts(1,2): error TS2322: x",
            "✗ adds",
            "× adds",
        ] {
            let output = format!("{first}\n{}", "noise\n".repeat(10));
            assert_eq!(render("pnpm lint", &output, 1)[1], format!("  {first}"));
        }
    }

    #[test]
    fn other_failures_show_the_last_three_lines() {
        let output = "error: early\none\n\ntwo\n\nthree\n\n";
        let lines = render("node x.js", output, 2);
        assert!(lines[0].ends_with("  exit 2 · 4.1 s"), "{lines:?}");
        assert_eq!(
            lines[1..],
            ["  one", "  two", "  three", "  … ctrl+o to expand"]
        );
        let lines = render("cargo build", "one\n\ntwo\n", 1);
        assert_eq!(lines[1..], ["  one", "  two"]);
        let timed =
            conversation_collapsed_output("node x.js", output, 0, 1, true, DisplayCaps::plain());
        assert_eq!(
            timed[1..],
            ["  one", "  two", "  three", "  … ctrl+o to expand"]
        );
    }

    #[test]
    fn preview_body_uses_default_foreground_and_grey_hint() {
        let output = "one\ntwo\nthree\nfour\n";
        let lines =
            conversation_collapsed_output("node x.js", output, 1, 1, false, DisplayCaps::ansi());
        assert_eq!(lines[1], "  two");
        assert_eq!(lines[4], "\x1b[38;5;243m  … ctrl+o to expand\x1b[0m");
        assert!(!lines.join("").contains("\x1b[2m"));
        assert!(!render("node x.js", output, 1).join("").contains('\x1b'));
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
