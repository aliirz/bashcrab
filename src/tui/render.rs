//! Ledger view rendering.

use crate::tui::app::{LedgerState, Phase};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

const ORANGE: Color = Color::Rgb(255, 107, 43);
const AMBER: Color = Color::Rgb(245, 158, 11);
const BLUE: Color = Color::Rgb(59, 130, 246);
const RED: Color = Color::Rgb(239, 68, 68);
const GREEN: Color = Color::Rgb(34, 197, 94);
const MUTED: Color = Color::Rgb(140, 140, 150);
const BG: Color = Color::Rgb(18, 18, 20);

pub fn draw_ledger(frame: &mut Frame<'_>, state: &LedgerState) {
    let area = frame.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(5),    // transcript
            Constraint::Length(8), // confirm card (pinned)
            Constraint::Length(3), // input / note
            Constraint::Length(1), // status bar
        ])
        .split(area);

    draw_transcript(frame, chunks[0], state);
    draw_confirm_card(frame, chunks[1], state);
    draw_input_line(frame, chunks[2], state);
    draw_status_bar(frame, chunks[3], state);

    if state.help_visible {
        draw_help_overlay(frame, area);
    } else if let Some(help) = state
        .status_flash
        .as_deref()
        .filter(|s| s.starts_with("Current mode:"))
    {
        // Slash help spans several lines; the two-line input field would hide the commands.
        let popup = centered(area, 90, 10);
        frame.render_widget(ratatui::widgets::Clear, popup);
        frame.render_widget(
            Paragraph::new(help).block(Block::default().borders(Borders::ALL).title(" /h ")),
            popup,
        );
    }

    if matches!(state.phase, Phase::Summary { .. }) {
        draw_summary_overlay(frame, area, state);
    }
}

fn draw_transcript(frame: &mut Frame<'_>, area: Rect, state: &LedgerState) {
    let mut lines: Vec<Line<'_>> = Vec::new();

    if state.steps_log.is_empty() {
        lines.push(Line::from(Span::styled(
            " waiting for the model…",
            Style::default().fg(MUTED),
        )));
    }

    for (i, step) in state.steps_log.iter().enumerate() {
        let selected = i == state.selected;
        let thought = if step.thought.is_empty() {
            "…".to_string()
        } else {
            crate::agent::display::sanitize_terminal_text(&step.thought)
        };

        let badge = match (step.timed_out, step.returncode) {
            (true, _) => Span::styled(" ⏱ timeout", Style::default().fg(AMBER)),
            (_, Some(0)) => Span::styled(" ✓", Style::default().fg(GREEN)),
            (_, Some(code)) => Span::styled(format!(" ✗ {code}"), Style::default().fg(RED)),
            (_, None) => Span::styled(" …", Style::default().fg(MUTED)),
        };

        let dur = if step.duration_ms > 0 {
            Span::styled(
                format!(" {}ms", step.duration_ms),
                Style::default().fg(MUTED),
            )
        } else {
            Span::raw("")
        };

        let marker = if selected { "› " } else { "  " };
        let style = if selected {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };

        lines.push(Line::from(vec![
            Span::styled(marker.to_string(), Style::default().fg(ORANGE)),
            Span::styled(thought, style),
        ]));

        let command = truncate(
            &crate::agent::display::sanitize_command_text(&step.command),
            (area.width as usize).saturating_sub(20),
        );
        let mut cmd_spans = vec![
            Span::raw("  "),
            Span::styled("$ ", Style::default().fg(ORANGE)),
        ];
        cmd_spans.extend(shell_spans(&command, style));
        cmd_spans.push(badge);
        cmd_spans.push(dur);
        if step.edited {
            cmd_spans.push(Span::styled(
                " edited by you",
                Style::default().fg(AMBER).add_modifier(Modifier::ITALIC),
            ));
        }
        lines.push(Line::from(cmd_spans));

        if !step.output.is_empty() {
            let out_lines: Vec<&str> = step.output.lines().collect();
            let limit = if step.output_expanded {
                out_lines.len()
            } else {
                out_lines.len().min(3)
            };
            for line in out_lines.iter().take(limit) {
                lines.push(Line::from(Span::styled(
                    format!("    {line}"),
                    Style::default().fg(MUTED),
                )));
            }
            if !step.output_expanded && out_lines.len() > 3 {
                lines.push(Line::from(Span::styled(
                    format!("    … {} more lines  (o to expand)", out_lines.len() - 3),
                    Style::default().fg(MUTED),
                )));
            }
        }
        if let Some(diff) = &step.diff {
            if !diff.is_empty() {
                let rendered = diff.render(&crate::agent::DiffRenderOptions {
                    color: false,
                    ascii: true,
                    max_lines_per_file: 40,
                });
                for line in rendered.lines() {
                    lines.push(Line::from(Span::styled(
                        format!("    {line}"),
                        Style::default().fg(MUTED),
                    )));
                }
            }
        }
        lines.push(Line::from(""));
    }

    let block = Block::default()
        .borders(Borders::NONE)
        .title(Span::styled(" bashcrab ", Style::default().fg(ORANGE)));
    let para = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: false });
    frame.render_widget(para, area);
}

fn draw_confirm_card(frame: &mut Frame<'_>, area: Rect, state: &LedgerState) {
    let (title, border_color, body) = match &state.phase {
        Phase::Confirm => {
            if let Some(p) = &state.pending {
                let border = if p.risk.requires_typed_confirm {
                    RED
                } else {
                    ORANGE
                };
                let risk_line = if p.risk.kinds.is_empty() {
                    "risk: looks safe".to_string()
                } else {
                    format!("risk: {}", p.risk.summary)
                };
                let actions = if state.shortcut_mode {
                    "shortcut mode · [Enter] run · [e] edit · [r] reject · [i] instruct · [m] mode · Tab text"
                } else if p.awaiting_typed_y {
                    "type y then Enter to confirm destructive · type feedback to reject · Tab shortcuts"
                } else {
                    "[Enter] run · type feedback to reject · Tab shortcuts"
                };
                let mut body = vec![Line::from(Span::styled(
                    crate::agent::display::sanitize_terminal_text(&p.thought),
                    Style::default().fg(Color::White),
                ))];
                let command = crate::agent::display::sanitize_command_text(&p.command);
                for (index, line) in command.lines().enumerate() {
                    let mut spans = Vec::new();
                    if index == 0 {
                        spans.push(Span::styled("$ ", Style::default().fg(ORANGE)));
                    } else {
                        spans.push(Span::raw("  "));
                    }
                    spans.extend(shell_spans(line, Style::default().fg(Color::White)));
                    body.push(Line::from(spans));
                }
                if command.is_empty() {
                    body.push(Line::from(vec![
                        Span::styled("$ ", Style::default().fg(ORANGE)),
                        Span::raw(""),
                    ]));
                }
                body.push(Line::from(Span::styled(
                    crate::agent::display::sanitize_terminal_text(&risk_line),
                    Style::default().fg(AMBER),
                )));
                body.push(Line::from(Span::styled(
                    actions,
                    Style::default().fg(MUTED),
                )));
                (" pending command ", border, body)
            } else {
                (
                    " pending ",
                    MUTED,
                    vec![Line::from(Span::styled("—", Style::default().fg(MUTED)))],
                )
            }
        }
        Phase::Limits => {
            let (steps, step_limit, cost, cost_limit) =
                state.limits_snapshot.unwrap_or((0, 0, 0.0, 0.0));
            (
                " limits exceeded ",
                RED,
                vec![
                    Line::from(format!(
                        "steps {steps}/{step_limit}   cost ${cost:.2}/${cost_limit:.2}"
                    )),
                    Line::from(Span::styled(
                        "[r] raise limits   [q] stop",
                        Style::default().fg(MUTED),
                    )),
                ],
            )
        }
        Phase::Finish => (
            " agent wants to finish ",
            GREEN,
            vec![
                Line::from(truncate(
                    &crate::agent::display::sanitize_terminal_text(&state.last_submission),
                    200,
                )),
                Line::from(Span::styled(
                    "[Enter] quit   [i] new instruction",
                    Style::default().fg(MUTED),
                )),
            ],
        ),
        Phase::EditCommand => (
            " edit command ",
            BLUE,
            vec![
                Line::from(format!("$ {}", state.input_buf)),
                Line::from(Span::styled(
                    "[Enter] save & run   [Esc] cancel   Ctrl-E $EDITOR",
                    Style::default().fg(MUTED),
                )),
            ],
        ),
        Phase::ConfirmMultiline => (
            " multiline reject note ",
            BLUE,
            vec![
                Line::from(state.input_buf.clone()),
                Line::from(Span::styled(
                    "type lines · [Esc] then [Enter] submit · [Esc] toggles arming",
                    Style::default().fg(MUTED),
                )),
            ],
        ),
        Phase::HumanCommand => (
            " human mode ",
            BLUE,
            vec![
                Line::from(format!("$ {}", state.input_buf)),
                Line::from(Span::styled(
                    "[Enter] run   /y yolo   /c confirm   q quit",
                    Style::default().fg(MUTED),
                )),
            ],
        ),
        _ => (
            " command card ",
            MUTED,
            vec![Line::from(Span::styled(
                "waiting…",
                Style::default().fg(MUTED),
            ))],
        ),
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .title(Span::styled(title, Style::default().fg(border_color)));
    let para = Paragraph::new(body).block(block).wrap(Wrap { trim: false });
    frame.render_widget(para, area);
}

fn draw_input_line(frame: &mut Frame<'_>, area: Rect, state: &LedgerState) {
    let (prefix, text) = match &state.phase {
        Phase::InputNote { kind } => {
            let label = match kind {
                crate::tui::app::NoteKind::Reject => "reject note",
                crate::tui::app::NoteKind::Instruct => "instruction",
                crate::tui::app::NoteKind::LimitsRaise => "raise",
            };
            (format!("{label}> "), state.input_buf.clone())
        }
        Phase::EditCommand => ("edit> ".into(), state.input_buf.clone()),
        Phase::ConfirmMultiline => (
            "multiline> ".into(),
            if state.input_buf.is_empty() {
                state.status_flash.clone().unwrap_or_default()
            } else {
                state.input_buf.clone()
            },
        ),
        Phase::Confirm => (
            "confirm> ".into(),
            if state.input_buf.is_empty() {
                state.status_flash.clone().unwrap_or_else(|| {
                    "type text to reject · Enter on empty runs · Tab shortcuts".into()
                })
            } else {
                state.input_buf.clone()
            },
        ),
        Phase::HumanCommand => ("human> ".into(), state.input_buf.clone()),
        _ => {
            // Key hints live in `?` help, never in the always-on footer/input.
            let flash = state.status_flash.clone().unwrap_or_default();
            ("> ".into(), flash)
        }
    };

    let mut lines = Vec::new();
    for (i, part) in text.split('\n').enumerate() {
        let p = if i == 0 {
            prefix.clone()
        } else {
            " ".repeat(prefix.chars().count())
        };
        lines.push(Line::from(vec![
            Span::styled(p, Style::default().fg(ORANGE)),
            Span::raw(part.to_string()),
        ]));
    }
    let para = Paragraph::new(lines).block(Block::default().borders(Borders::TOP));
    frame.render_widget(para, area);
}

fn shell_spans(line: &str, base: Style) -> Vec<Span<'static>> {
    use crate::agent::display::ShellStyle;
    crate::agent::display::shell_spans(line)
        .into_iter()
        .map(|span| {
            let style = match span.style {
                ShellStyle::Plain => base,
                ShellStyle::Command => base.fg(ORANGE).add_modifier(Modifier::BOLD),
                ShellStyle::Flag => base.fg(BLUE),
                ShellStyle::String => base.fg(GREEN),
                ShellStyle::Variable => base.fg(AMBER),
                ShellStyle::Operator => base.fg(AMBER).add_modifier(Modifier::BOLD),
                ShellStyle::Comment => base.fg(MUTED).add_modifier(Modifier::ITALIC),
            };
            Span::styled(span.text.to_string(), style)
        })
        .collect()
}

fn draw_status_bar(frame: &mut Frame<'_>, area: Rect, state: &LedgerState) {
    let step_ratio = if state.step_limit == 0 {
        0.0
    } else {
        state.steps as f64 / state.step_limit as f64
    };
    let cost_ratio = if state.cost_limit <= 0.0 {
        0.0
    } else {
        state.cost / state.cost_limit
    };

    let step_color = gauge_color(step_ratio);
    let cost_color = gauge_color(cost_ratio);

    let step_bar = mini_bar(step_ratio, 8);
    let step_label = if state.step_limit == 0 {
        format!("step {}", state.steps)
    } else {
        format!("step {}/{} {step_bar}", state.steps, state.step_limit)
    };

    let cost_label = if state.cost_limit <= 0.0 {
        format!("${:.3}", state.cost)
    } else {
        format!("${:.3}/${:.2}", state.cost, state.cost_limit)
    };

    let (mode_label, mode_color) = match state.mode {
        crate::agent::InteractiveMode::Confirm => (" CONFIRM ", AMBER),
        crate::agent::InteractiveMode::Step => (" STEP ", BLUE),
        crate::agent::InteractiveMode::Yolo => (" YOLO ", RED),
        crate::agent::InteractiveMode::Human => (" HUMAN ", GREEN),
    };

    let elapsed = format_elapsed(state.elapsed_secs);
    let model = truncate(&state.model_name, 24);

    // Left: mode + model. Right: step/cost + elapsed. Key hints live only in
    // `?` help, so the footer stays scannable during real work.
    let mut left = vec![
        Span::styled(
            mode_label.to_string(),
            Style::default().fg(Color::Black).bg(mode_color),
        ),
        Span::raw(" "),
        Span::styled(format!(" {model}"), Style::default().fg(ORANGE)),
    ];
    let mut right = vec![
        Span::styled(step_label, Style::default().fg(step_color)),
        Span::raw(" │ "),
        Span::styled(cost_label, Style::default().fg(cost_color)),
        Span::raw(" │ "),
        Span::styled(elapsed, Style::default().fg(MUTED)),
    ];
    let left_width = mode_label.chars().count() + 1 + model.chars().count() + 1;
    let right_width = right
        .iter()
        .map(|s| s.content.chars().count())
        .sum::<usize>();
    let gap = (area.width as usize).saturating_sub(left_width + right_width + 2);
    left.push(Span::raw(" ".repeat(gap)));
    left.append(&mut right);

    let para = Paragraph::new(Line::from(left)).style(Style::default().bg(BG));
    frame.render_widget(para, area);
}

fn draw_help_overlay(frame: &mut Frame<'_>, area: Rect) {
    let help = "\
 keys
 Approval is text entry: Enter on empty runs, typed text rejects, Tab shortcuts.
 Enter run · e edit · Ctrl-E $EDITOR · r reject · i instruct (shortcut mode)
 Shift-Y run + YOLO · m cycle mode · Space pause · o fold output
 j/k or ↑↓ select step · y copy command · ? help · Ctrl-C×2 quit
 /y yolo · /c confirm · /u human · /h help · /m multiline reject note
 Ledger only (no visual/-v UI) · j on summary exports trajectory path
 Esc/q/? closes this help
";
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" help ")
        .border_style(Style::default().fg(ORANGE));
    let para = Paragraph::new(help).block(block);
    let rect = centered(area, 70, 12);
    frame.render_widget(para, rect);
}

fn draw_summary_overlay(frame: &mut Frame<'_>, area: Rect, state: &LedgerState) {
    let path = match &state.phase {
        Phase::Summary { traj_path } => traj_path.as_ref().map(|p| p.display().to_string()),
        _ => None,
    };
    let summary = crate::agent::summary_line(
        &state.last_exit_status,
        state.steps,
        state.cost,
        state.elapsed_secs,
        path.as_deref(),
        crate::agent::DisplayCaps::plain(),
    );
    let body = format!("\n  {summary}\n\n  [Enter/q] quit   [j] trajectory path\n");
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" summary ")
        .border_style(Style::default().fg(GREEN));
    let para = Paragraph::new(body).block(block);
    frame.render_widget(para, centered(area, 60, 10));
}

fn gauge_color(ratio: f64) -> Color {
    if ratio >= 0.95 {
        RED
    } else if ratio >= 0.80 {
        AMBER
    } else {
        Color::White
    }
}

fn mini_bar(ratio: f64, width: usize) -> String {
    let filled = ((ratio.clamp(0.0, 1.0)) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

fn format_elapsed(secs: u64) -> String {
    let m = secs / 60;
    let s = secs % 60;
    format!("{m:02}:{s:02}")
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let t: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

fn centered(area: Rect, percent_x: u16, height: u16) -> Rect {
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - 50) / 2),
            Constraint::Length(height),
            Constraint::Percentage((100 - 50) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::InteractiveMode;
    use crate::tui::app::LedgerUi;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    fn render_ledger_text() -> String {
        let mut ui = LedgerUi::new(
            "anthropic/claude-sonnet-4.5".into(),
            PathBuf::from("/tmp/proj"),
            50,
            3.0,
            InteractiveMode::Confirm,
            true,
        );
        ui.state.steps = 3;
        ui.state.cost = 0.12;
        ui.state.elapsed_secs = 95;
        ui.state.git_branch = Some("main".into());
        ui.state.steps_log.push(crate::tui::app::TranscriptStep {
            thought: "List the repo root".into(),
            command: "ls -la".into(),
            returncode: Some(0),
            output: "README.md\nsrc\nCargo.toml\n".into(),
            duration_ms: 42,
            timed_out: false,
            output_expanded: false,
            edited: false,
            diff: None,
        });
        ui.state.begin_confirm(
            "Read the README".into(),
            "cat README.md".into(),
            crate::agent::assess_risk("cat README.md"),
        );

        render_state(&ui.state)
    }

    fn render_state(state: &LedgerState) -> String {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw_ledger(f, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let area = buffer.area();
        let mut lines = Vec::new();
        for y in 0..area.height {
            let mut line = String::new();
            for x in 0..area.width {
                line.push_str(buffer[(x, y)].symbol());
            }
            lines.push(line.trim_end().to_string());
        }
        lines.join("\n")
    }

    #[test]
    fn ledger_footer_is_split_and_expand_folds_output() {
        let mut ui = LedgerUi::new(
            "anthropic/claude-sonnet-4.5".into(),
            PathBuf::from("/tmp/proj"),
            50,
            3.0,
            InteractiveMode::Yolo,
            true,
        );
        ui.state.steps = 3;
        ui.state.cost = 0.12;
        ui.state.elapsed_secs = 95;
        ui.state.steps_log.push(crate::tui::app::TranscriptStep {
            thought: "Show lines".into(),
            command: "seq 8".into(),
            returncode: Some(0),
            output: (1..=8).map(|n| format!("line {n}\n")).collect(),
            duration_ms: 12,
            timed_out: false,
            output_expanded: false,
            edited: false,
            diff: None,
        });

        let collapsed = render_state(&ui.state);
        assert!(collapsed.contains("CONFIRM") || collapsed.contains("YOLO"));
        assert!(collapsed.contains("step 3/50"), "{collapsed}");
        assert!(collapsed.contains("$0.120/$3.00"), "{collapsed}");
        assert!(
            !collapsed.contains("o fold"),
            "footer hints belong in ? help:
{collapsed}"
        );
        assert!(
            collapsed.contains("more lines  (o to expand)"),
            "{collapsed}"
        );
        assert!(!collapsed.contains("line 8"), "{collapsed}");

        ui.state.steps_log[0].output_expanded = true;
        let expanded = render_state(&ui.state);
        assert!(expanded.contains("line 8"), "{expanded}");
        assert!(
            !expanded.contains("more lines  (o to expand)"),
            "{expanded}"
        );
    }

    #[test]
    fn ledger_expand_hint_only_appears_when_output_can_expand() {
        let mut ui = LedgerUi::new(
            "anthropic/claude-sonnet-4.5".into(),
            PathBuf::from("/tmp/proj"),
            50,
            3.0,
            InteractiveMode::Yolo,
            true,
        );
        ui.state.steps_log.push(crate::tui::app::TranscriptStep {
            thought: "Short output".into(),
            command: "printf 'one\\ntwo\\nthree\\n'".into(),
            returncode: Some(0),
            output: "one\ntwo\nthree\n".into(),
            duration_ms: 1,
            timed_out: false,
            output_expanded: false,
            edited: false,
            diff: None,
        });
        let rendered = render_state(&ui.state);
        assert!(rendered.contains("three"), "{rendered}");
        assert!(!rendered.contains("to expand"), "{rendered}");
    }

    #[test]
    fn ledger_renders_snapshot() {
        let content = render_ledger_text();
        if let Ok(path) = std::env::var("BASHCRAB_TUI_DUMP") {
            let _ = std::fs::write(path, &content);
        }
        insta::assert_snapshot!("ledger_confirm_card", content);
    }
}
