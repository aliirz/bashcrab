//! Ledger view rendering.

use crate::agent::change_diff::{DiffLine, DiffLineKind};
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

/// Expanded output is still bounded. Keep the first and last half so a huge
/// command cannot make the Ledger unresponsive, and say exactly how many rows
/// are not drawn. The full observation remains in `TranscriptStep::output`.
const EXPANDED_OUTPUT_LINE_CAP: usize = 2000;
const DIFF_LINES_PER_FILE: usize = 80;

pub fn draw_ledger(frame: &mut Frame<'_>, state: &LedgerState) {
    let area = frame.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),    // transcript (also fits short panes)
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
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut selected_start = 0usize;

    if state.steps_log.is_empty() {
        lines.push(Line::from(Span::styled(
            " waiting for the model…",
            Style::default().fg(MUTED),
        )));
    }

    for (i, step) in state.steps_log.iter().enumerate() {
        let selected = i == state.selected;
        if selected {
            selected_start = lines.len();
        }

        let thought = if step.thought.is_empty() {
            "…".to_string()
        } else {
            one_line(&crate::agent::display::sanitize_terminal_text(
                &step.thought,
            ))
        };
        let thought = truncate(&thought, (area.width as usize).saturating_sub(2));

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

        let command = one_line(&crate::agent::display::sanitize_command_text(&step.command));
        let command = truncate(&command, (area.width as usize).saturating_sub(20));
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

        append_output_lines(
            &mut lines,
            &step.output,
            step.output_expanded,
            area.width as usize,
        );

        if let Some(diff) = &step.diff {
            if !diff.is_empty() {
                append_diff_lines(&mut lines, diff, area.width as usize);
            }
        }
        lines.push(Line::from(""));
    }

    let rows = area.height as usize;
    let max_scroll = lines.len().saturating_sub(rows);
    // `transcript_scroll` is relative to the selected step. Navigation resets
    // it to zero, so j/k always brings the selected history into view; PgUp /
    // PgDn let an expanded block be read even when the terminal is short.
    let desired = selected_start.saturating_add(state.transcript_scroll);
    let scroll = desired.min(max_scroll).min(u16::MAX as usize) as u16;

    let block = Block::default()
        .borders(Borders::NONE)
        .title(Span::styled(" bashcrab ", Style::default().fg(ORANGE)));
    let para = Paragraph::new(lines).block(block).scroll((scroll, 0));
    frame.render_widget(para, area);
}

fn append_output_lines(lines: &mut Vec<Line<'static>>, output: &str, expanded: bool, width: usize) {
    if output.is_empty() {
        return;
    }
    let all: Vec<&str> = output.lines().collect();
    if all.is_empty() {
        return;
    }

    let is_diff = crate::agent::display::is_unified_diff(output);
    if expanded {
        let (head, tail, omitted) = capped_range(all.len(), EXPANDED_OUTPUT_LINE_CAP);
        for line in &all[..head] {
            push_output_line(lines, line, is_diff, width);
        }
        if omitted > 0 {
            lines.push(Line::from(Span::styled(
                format!(
                    "    … {omitted} more lines not drawn (Ledger display cap; full output retained)"
                ),
                Style::default().fg(MUTED),
            )));
            for line in &all[all.len() - tail..] {
                push_output_line(lines, line, is_diff, width);
            }
        }
        return;
    }

    // Collapsed output uses the shared preview (5+5 for text, 30 body lines for diffs).
    let preview = crate::agent::display::output_preview(output);
    let head_len = preview.head_len.min(preview.lines.len());
    for line in &preview.lines[..head_len] {
        push_output_line(lines, line, is_diff, width);
    }
    if let Some(omitted) = preview.omitted {
        let note = crate::agent::display::format_omission_note(omitted, &preview.hidden_files);
        lines.push(Line::from(Span::styled(
            format!("    {note}  (o to expand)"),
            Style::default().fg(MUTED),
        )));
        for line in &preview.lines[head_len..] {
            push_output_line(lines, line, is_diff, width);
        }
    } else {
        for line in &preview.lines[head_len..] {
            push_output_line(lines, line, is_diff, width);
        }
    }
}

fn push_output_line(lines: &mut Vec<Line<'static>>, line: &str, is_diff: bool, width: usize) {
    let style = if is_diff {
        match crate::agent::display::classify_diff_line(line) {
            crate::agent::display::DiffLineKind::FileHeader => {
                Style::default().add_modifier(Modifier::BOLD)
            }
            crate::agent::display::DiffLineKind::HunkHeader => Style::default().fg(BLUE),
            crate::agent::display::DiffLineKind::Added => Style::default().fg(GREEN),
            crate::agent::display::DiffLineKind::Removed => Style::default().fg(RED),
            crate::agent::display::DiffLineKind::Context => Style::default().fg(MUTED),
        }
    } else {
        Style::default().fg(MUTED)
    };
    let line = crate::agent::display::sanitize_terminal_text(line);
    let line = truncate(&line, width.saturating_sub(4));
    lines.push(Line::from(Span::styled(format!("    {line}"), style)));
}

fn capped_range(total: usize, cap: usize) -> (usize, usize, usize) {
    if cap == 0 || total <= cap {
        (total, 0, 0)
    } else {
        let head = cap.div_ceil(2);
        let tail = cap.saturating_sub(head);
        (head, tail, total - head - tail)
    }
}

fn append_diff_lines(
    lines: &mut Vec<Line<'static>>,
    report: &crate::agent::DiffReport,
    width: usize,
) {
    for file in &report.files {
        let path = crate::agent::display::sanitize_terminal_text(&file.path);
        let mut header = format!(
            "    {}  +{} -{}",
            one_line(&path),
            file.added_lines,
            file.removed_lines
        );
        if file.truncated {
            header.push_str(" (truncated)");
        }
        lines.push(Line::from(Span::styled(
            truncate(&header, width.saturating_sub(4)),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        )));

        if file.lines.is_empty() {
            continue;
        }
        let old_width = file
            .lines
            .iter()
            .filter_map(|line| line.old_lineno)
            .max()
            .unwrap_or(0)
            .to_string()
            .len()
            .max(3);
        let new_width = file
            .lines
            .iter()
            .filter_map(|line| line.new_lineno)
            .max()
            .unwrap_or(0)
            .to_string()
            .len()
            .max(3);
        let (head, tail, omitted) = capped_range(file.lines.len(), DIFF_LINES_PER_FILE);
        for line in &file.lines[..head] {
            push_diff_line(lines, line, old_width, new_width);
        }
        if omitted > 0 {
            lines.push(Line::from(Span::styled(
                format!("    … {omitted} more diff lines (Ledger display cap)"),
                Style::default().fg(MUTED),
            )));
            for line in &file.lines[file.lines.len() - tail..] {
                push_diff_line(lines, line, old_width, new_width);
            }
        }
    }
    if report.truncated {
        lines.push(Line::from(Span::styled(
            "    … diff report truncated by snapshot limits",
            Style::default().fg(AMBER),
        )));
    }
}

fn push_diff_line(
    lines: &mut Vec<Line<'static>>,
    line: &DiffLine,
    old_width: usize,
    new_width: usize,
) {
    if line.kind == DiffLineKind::Hunk {
        let text: String = line.segments.iter().map(|s| s.text.as_str()).collect();
        lines.push(Line::from(Span::styled(
            format!(
                "    {}",
                crate::agent::display::sanitize_terminal_text(&text)
            ),
            Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
        )));
        return;
    }

    let (marker, color) = match line.kind {
        DiffLineKind::Removed => ('-', RED),
        DiffLineKind::Added => ('+', GREEN),
        DiffLineKind::Context | DiffLineKind::Hunk => (' ', MUTED),
    };
    let old_number = line
        .old_lineno
        .map(|number| number.to_string())
        .unwrap_or_default();
    let new_number = line
        .new_lineno
        .map(|number| number.to_string())
        .unwrap_or_default();
    let mut spans = vec![Span::styled(
        format!("    {old_number:>old_width$} {new_number:>new_width$} │ {marker} "),
        Style::default().fg(color),
    )];
    for segment in &line.segments {
        // The shared diff model already sanitizes, but rendering sanitizes
        // again as defence in depth. We never parse or emit raw ANSI here.
        let text = crate::agent::display::sanitize_terminal_text(&segment.text);
        let mut style = Style::default().fg(color);
        if segment.changed {
            style = style.add_modifier(Modifier::REVERSED);
        }
        spans.push(Span::styled(text, style));
    }
    lines.push(Line::from(spans));
}

/// Wrap by terminal cells, retaining all command characters (tabs are expanded
/// only for display). Unlike truncation, every row remains reachable by paging.
fn command_page(command: &str, width: u16, has_thought: bool) -> (Vec<String>, usize) {
    use unicode_width::UnicodeWidthChar;
    let width = usize::from(width.saturating_sub(4)).max(1);
    let text = crate::agent::display::sanitize_command_text(command).replace('\t', "    ");
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::new();
        let mut cells = 0;
        for ch in line.chars() {
            let n = ch.width().unwrap_or(0);
            if cells + n > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                cells = 0;
            }
            row.push(ch);
            cells += n;
        }
        rows.push(row);
    }
    // Fixed eight-row card: six interior rows minus risk/actions/thought.
    let available = 6 - 2 - usize::from(has_thought);
    let page = if rows.len() > available {
        available - 1
    } else {
        available
    };
    (rows, page)
}

pub(super) fn command_page_size(state: &LedgerState, width: u16) -> usize {
    state.pending.as_ref().map_or(1, |pending| {
        command_page(&pending.command, width, !pending.thought.trim().is_empty()).1
    })
}

pub(super) fn max_command_scroll(state: &LedgerState, width: u16) -> usize {
    state.pending.as_ref().map_or(0, |pending| {
        let (rows, page) =
            command_page(&pending.command, width, !pending.thought.trim().is_empty());
        rows.len().saturating_sub(page)
    })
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
                    if p.awaiting_typed_y {
                        "shortcut mode · [y]/[Y] then Enter confirm · [e] edit · [r] reject · [i] instruct · [m] mode · Tab text"
                    } else {
                        "shortcut mode · [Enter] run · [e] edit · [r] reject · [i] instruct · [m] mode · Tab text"
                    }
                } else if p.awaiting_typed_y {
                    "text entry · type y then Enter to confirm · typed text rejects · Tab on empty for shortcuts"
                } else {
                    "text entry · [Enter] runs on empty input · typed text rejects · Tab on empty for shortcuts"
                };

                // Command first: a long thought must never push the command
                // out of the pinned card.
                let width = area.width as usize;
                let thought = one_line(&crate::agent::display::sanitize_terminal_text(&p.thought));
                let has_thought = !thought.trim().is_empty();
                let (command_lines, page_rows) = command_page(&p.command, area.width, has_thought);
                let max_scroll = command_lines.len().saturating_sub(page_rows);
                let start = state.command_scroll.min(max_scroll);
                let mut body = Vec::new();
                for (index, line) in command_lines.iter().enumerate().skip(start).take(page_rows) {
                    let mut spans = vec![if index == 0 {
                        Span::styled("$ ", Style::default().fg(ORANGE))
                    } else {
                        Span::raw("  ")
                    }];
                    spans.extend(shell_spans(line, Style::default().fg(Color::White)));
                    body.push(Line::from(spans));
                }
                if max_scroll > 0 {
                    body.push(Line::from(Span::styled(
                        truncate(
                            &format!(
                                "PgUp/PgDn · rows {}-{}/{}",
                                start + 1,
                                (start + page_rows).min(command_lines.len()),
                                command_lines.len()
                            ),
                            width.saturating_sub(2),
                        ),
                        Style::default().fg(MUTED),
                    )));
                }
                if has_thought {
                    body.push(Line::from(Span::styled(
                        truncate(&thought, width.saturating_sub(4)),
                        Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
                    )));
                }
                body.push(Line::from(Span::styled(
                    truncate(
                        &crate::agent::display::sanitize_terminal_text(&risk_line),
                        width.saturating_sub(2),
                    ),
                    Style::default().fg(AMBER),
                )));
                body.push(Line::from(Span::styled(
                    truncate(actions, width.saturating_sub(2)),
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
                        "steps {steps}/{step_limit}   cost {}/{}",
                        crate::agent::display::format_cost(cost),
                        crate::agent::display::format_cost(cost_limit),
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
                    "type text to reject · Enter on empty runs · Tab on empty for shortcuts".into()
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
        crate::agent::display::format_cost(state.cost)
    } else {
        format!(
            "{}/{}",
            crate::agent::display::format_cost(state.cost),
            crate::agent::display::format_cost(state.cost_limit)
        )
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
 Approval is text entry: Enter on empty runs, typed text rejects, Tab on empty for shortcuts.
 Enter run · e edit · Ctrl-E $EDITOR · r reject · i instruct (shortcut mode)
 Shift-Y run + YOLO · m cycle mode · Space pause · o fold output
 j/k or ↑↓ select step · PgUp/PgDn scroll selected output · Home/End
 y copy command · ? help · Ctrl-C×2 quit
 /y yolo · /c confirm · /u human · /h help · /m multiline reject note · /model switch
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

fn one_line(s: &str) -> String {
    s.replace('\n', " ").replace('\r', "")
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
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    #[test]
    fn command_wrap_and_paging_reveal_tail_without_editing_action() {
        let command = format!("echo {}TAIL", "界x".repeat(100));
        let (rows, _) = command_page(&command, 40, false);
        assert_eq!(rows.concat(), command);
        assert!(rows
            .iter()
            .all(|row| Line::from(row.as_str()).width() <= 36));
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("."),
            0,
            0.0,
            InteractiveMode::Confirm,
            false,
        );
        ui.state.begin_confirm(
            String::new(),
            command.clone(),
            crate::agent::assess_risk(&command),
        );
        let first = render_state_sized(&ui.state, 40, 16);
        assert!(
            first.contains("pending command") && first.contains("PgUp/PgDn"),
            "{first}"
        );
        ui.state.command_page_size = command_page_size(&ui.state, 40);
        ui.state.input_buf = "keep this comment".into();
        for _ in 0..10 {
            assert!(ui
                .state
                .handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE))
                .is_none());
            ui.state.command_scroll = ui
                .state
                .command_scroll
                .min(max_command_scroll(&ui.state, 40));
        }
        let last = render_state_sized(&ui.state, 40, 16);
        assert!(last.contains("TAIL"), "{last}");
        assert_eq!(ui.state.input_buf, "keep this comment");
        assert_eq!(ui.state.pending.as_ref().unwrap().command, command);
        assert_eq!(ui.state.steps_log[0].command, command);
        ui.state
            .handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(ui.state.command_scroll < max_command_scroll(&ui.state, 40));
    }

    #[test]
    fn thought_card_paging_visits_every_command_row() {
        for (width, height) in [(80, 20), (120, 40)] {
            let rows: Vec<_> = (1..=8).map(|n| format!("echo ROW_{n}_END")).collect();
            let command = rows.join("\n");
            let mut ui = LedgerUi::new(
                "fixture".into(),
                PathBuf::from("."),
                0,
                0.0,
                InteractiveMode::Confirm,
                false,
            );
            ui.state.begin_confirm(
                "A thought takes a card row".into(),
                command.clone(),
                crate::agent::assess_risk(&command),
            );
            ui.state.command_page_size = command_page_size(&ui.state, width);
            assert_eq!(ui.state.command_page_size, 2);
            let mut screens = String::new();
            for start in [0, 2, 4, 6] {
                assert_eq!(ui.state.command_scroll, start);
                screens.push_str(&render_state_sized(&ui.state, width, height));
                ui.state
                    .handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
                ui.state.command_scroll = ui
                    .state
                    .command_scroll
                    .min(max_command_scroll(&ui.state, width));
            }
            for row in &rows {
                assert!(screens.contains(row), "missing {row}: {screens}");
            }
            ui.state
                .handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
            assert_eq!(ui.state.command_scroll, 4);
            assert_eq!(ui.state.pending.as_ref().unwrap().command, command);
        }
    }

    #[test]
    fn multiline_and_tabs_remain_reachable() {
        let command = "echo\tfirst\necho second\necho third\necho fourth\necho final";
        let (rows, page) = command_page(command, 32, true);
        assert_eq!(rows[0], "echo    first");
        assert_eq!(rows.last().unwrap(), "echo final");
        assert!(rows.len() > page);
    }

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
        render_state_sized(state, 100, 30)
    }

    fn render_state_sized(state: &LedgerState, width: u16, height: u16) -> String {
        let buffer = render_buffer(state, width, height);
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

    fn render_buffer(state: &LedgerState, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| draw_ledger(f, state)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn step(thought: &str, command: &str, output: &str) -> crate::tui::app::TranscriptStep {
        crate::tui::app::TranscriptStep {
            thought: thought.into(),
            command: command.into(),
            returncode: Some(0),
            output: output.into(),
            duration_ms: 12,
            timed_out: false,
            output_expanded: false,
            edited: false,
            diff: None,
        }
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
            command: "seq 12".into(),
            returncode: Some(0),
            output: (1..=12).map(|n| format!("line {n}\n")).collect(),
            duration_ms: 12,
            timed_out: false,
            output_expanded: false,
            edited: false,
            diff: None,
        });

        let collapsed = render_state(&ui.state);
        assert!(collapsed.contains("CONFIRM") || collapsed.contains("YOLO"));
        assert!(collapsed.contains("step 3/50"), "{collapsed}");
        assert!(collapsed.contains("$0.1200/$3.0000"), "{collapsed}");
        assert!(
            !collapsed.contains("o fold"),
            "footer hints belong in ? help:
{collapsed}"
        );
        assert!(
            collapsed.contains("… 2 more lines  (o to expand)"),
            "{collapsed}"
        );
        // Like Plain: first five and last five, with only the middle omitted.
        for visible in [1, 2, 3, 4, 5, 8, 9, 10, 11, 12] {
            assert!(
                collapsed.contains(&format!("line {visible}")),
                "{collapsed}"
            );
        }
        assert!(!collapsed.contains("line 6"), "{collapsed}");
        assert!(!collapsed.contains("line 7"), "{collapsed}");

        ui.state.steps_log[0].output_expanded = true;
        let expanded = render_state(&ui.state);
        assert!(expanded.contains("line 6"), "{expanded}");
        assert!(expanded.contains("line 7"), "{expanded}");
        assert!(expanded.contains("line 12"), "{expanded}");
        assert!(
            !expanded.contains("more lines  (o to expand)"),
            "{expanded}"
        );
    }

    #[test]
    fn ledger_navigation_and_scrolling_follow_selected_output() {
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("/tmp/proj"),
            50,
            3.0,
            InteractiveMode::Yolo,
            true,
        );
        for index in 0..4 {
            let mut entry = step(
                &format!("thought {index}"),
                &format!("echo step-{index}"),
                &(1..=30)
                    .map(|line| format!("step-{index}-line-{line}\n"))
                    .collect::<String>(),
            );
            entry.output_expanded = true;
            ui.state.steps_log.push(entry);
        }
        ui.state.selected = 0;
        ui.state.transcript_scroll = 0;

        let first = render_state_sized(&ui.state, 100, 16);
        assert!(first.contains("thought 0"), "{first}");
        assert!(first.contains("step-0-line-1"), "{first}");

        // j follows the selected history; the previous step scrolls away.
        ui.state
            .handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(ui.state.selected, 1);
        assert_eq!(ui.state.transcript_scroll, 0);
        let second = render_state_sized(&ui.state, 100, 16);
        assert!(second.contains("thought 1"), "{second}");
        assert!(second.contains("step-1-line-1"), "{second}");
        assert!(!second.contains("thought 0"), "{second}");

        // The selected expanded output is longer than the viewport. PgDn must
        // let the user reach its final rows in a bounded terminal.
        for _ in 0..3 {
            ui.state
                .handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        }
        let tail = render_state_sized(&ui.state, 100, 16);
        assert!(tail.contains("step-1-line-30"), "{tail}");
    }

    #[test]
    fn ledger_diff_rows_use_colour_and_intra_line_reverse() {
        use crate::agent::change_diff::{
            diff_snapshots, ChangeSnapshot, DiffOptions, SnapshotEntry, SnapshotStats,
        };
        use std::collections::BTreeMap;

        let root = PathBuf::from("/tmp/proj");
        let snapshot = |text: &str| ChangeSnapshot {
            root: root.clone(),
            entries: BTreeMap::from([(
                PathBuf::from("app.txt"),
                SnapshotEntry {
                    text: text.into(),
                    bytes: text.len(),
                    existed: true,
                },
            )]),
            skipped: BTreeMap::new(),
            stats: SnapshotStats::default(),
        };
        let report = diff_snapshots(
            &snapshot("alpha old omega\nsame\n"),
            &snapshot("alpha new omega\nsame\n"),
            &DiffOptions {
                context_lines: 1,
                max_time: std::time::Duration::from_secs(1),
                max_files: 10,
                intra_line: true,
            },
        );
        let mut ui = LedgerUi::new(
            "fixture".into(),
            root,
            10,
            1.0,
            InteractiveMode::Yolo,
            false,
        );
        let mut entry = step("edit app", "edit app.txt", "");
        entry.diff = Some(report);
        ui.state.steps_log.push(entry);

        let buffer = render_buffer(&ui.state, 120, 30);
        let mut red = false;
        let mut green = false;
        let mut red_reverse = false;
        let mut green_reverse = false;
        for y in 0..buffer.area().height {
            for x in 0..buffer.area().width {
                let cell = &buffer[(x, y)];
                let reversed = cell.modifier.contains(Modifier::REVERSED);
                if cell.fg == RED {
                    red = true;
                    red_reverse |= reversed;
                }
                if cell.fg == GREEN {
                    green = true;
                    green_reverse |= reversed;
                }
            }
        }
        assert!(red, "removed diff rows must be red");
        assert!(green, "added diff rows must be green");
        assert!(red_reverse, "changed removed words need reverse spans");
        assert!(green_reverse, "changed added words need reverse spans");
    }

    #[test]
    fn confirm_card_prioritises_command_over_long_thought() {
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("/tmp/proj"),
            10,
            1.0,
            InteractiveMode::Confirm,
            false,
        );
        ui.state.begin_confirm(
            "a very long thought paragraph that would otherwise fill the whole card and hide the command. ".repeat(20),
            "echo THE_ACTUAL_COMMAND".into(),
            crate::agent::assess_risk("echo THE_ACTUAL_COMMAND"),
        );
        let rendered = render_state_sized(&ui.state, 90, 22);
        let card = &rendered[rendered
            .find("pending command")
            .expect("pinned card must be present")..];
        let command_at = card
            .find("$ echo THE_ACTUAL_COMMAND")
            .expect("command must be visible in the pinned card");
        let thought_at = card
            .find("a very long thought")
            .expect("thought should still be visible, but bounded");
        assert!(command_at < thought_at, "{rendered}");
    }

    #[test]
    fn ledger_output_and_diff_never_render_raw_ansi() {
        let mut ui = LedgerUi::new(
            "fixture".into(),
            PathBuf::from("/tmp/proj"),
            10,
            1.0,
            InteractiveMode::Yolo,
            false,
        );
        let mut entry = step(
            "raw output",
            "printf unsafe",
            "before \x1b[41mHOSTILE\x1b[0m after\n",
        );
        entry.output_expanded = true;
        ui.state.steps_log.push(entry);
        let rendered = render_state_sized(&ui.state, 100, 30);
        assert!(rendered.contains("before HOSTILE after"), "{rendered}");
        assert!(!rendered.contains("[41m"), "{rendered}");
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
