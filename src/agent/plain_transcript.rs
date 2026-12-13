//! Presentation state for the CLI's default plain frontend (not the Ledger).

use super::display::{self, DisplayCaps};
use super::plain_repo::RunRepo;
use std::path::Path;
use unicode_width::UnicodeWidthChar;

pub(super) struct PlainTranscript {
    repo: RunRepo,
    pub started: bool,
    /// Cost of the returned response, not the cumulative cost before the call.
    pub reply_cost: Option<f64>,
}

impl PlainTranscript {
    pub fn new(cwd: Option<&Path>) -> Self {
        Self {
            repo: RunRepo::start(cwd),
            started: false,
            reply_cost: None,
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
        let mut lines = vec![display::paint(caps, "1", &context)];
        let task = display::sanitize_terminal_text(task);
        let mut task = task.lines();
        lines.push(format!(
            "{} {}",
            display::paint(caps, "2", "task:"),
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
                .map(|line| format!("  {}", display::paint(caps, "2", &line))),
        );
        if let Some(path) = path {
            out.push(format!(
                "  {}",
                display::paint(
                    caps,
                    "2",
                    &format!("trajectory: {}", single_line(&path.to_string_lossy()))
                )
            ));
        }
        out
    }
}

fn single_line(text: &str) -> String {
    display::sanitize_terminal_text(text).replace('\n', " ")
}

/// Retain the rest of the response below its headline: it can contain the user's
/// final answer, a code example, or an explanation needed to judge the command.
pub(super) fn step(
    step: u64,
    cost: Option<f64>,
    thought: &str,
    width: usize,
    caps: DisplayCaps,
) -> Vec<String> {
    let thought = display::sanitize_terminal_text(thought);
    let mut lines = thought.trim_end().lines();
    let first = lines.next().unwrap_or_default();
    let cost = cost.map(price).unwrap_or_else(|| "cost unavailable".into());
    let prefix = format!(
        "{} step {step} · {cost}",
        if caps.unicode { "▸" } else { ">" }
    );
    // Pipes have no terminal margin. Keep answers contiguous for log readers.
    let room = if caps.interactive {
        width.saturating_sub(prefix.chars().count() + 3).max(1)
    } else {
        usize::MAX
    };
    let mut used = 0;
    let split = first.char_indices().find_map(|(i, c)| {
        used += c.width().unwrap_or(0);
        (used > room).then_some(i)
    });
    let (headline, rest) = split
        .map(|i| first.split_at(first[..i].rfind(' ').filter(|&j| j > 0).unwrap_or(i)))
        .unwrap_or((first, ""));
    let mut out = vec![
        String::new(),
        display::paint(caps, "1", format!("{prefix}  {headline}").trim_end()),
    ];
    if !rest.trim_start().is_empty() {
        out.push(format!("  {}", rest.trim_start()));
    }
    out.extend(lines.map(|line| format!("  {line}")));
    out
}

fn price(cost: f64) -> String {
    if cost != 0.0 && cost.abs() < 0.0001 {
        format!("${cost:.3e}")
    } else {
        format!("${cost:.4}")
    }
}
