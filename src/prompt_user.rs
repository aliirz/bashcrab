//! Interactive prompt helpers matching mini `agents/utils/prompt_user.py` (D073/D432).
//!
//! - History file: `{global_config_dir}/interactive_history.txt` (prompt_toolkit FileHistory format)
//! - Multiline toolbar: Esc then Enter / Arrow Up/Down / Ctrl+R
//! - Non-TTY: blank-line terminated fallback (tests / pipes)

use crate::global_config::{ensure_global_config_dir, global_config_dir};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Exact multiline bottom toolbar text from mini (HTML stripped to plain).
pub const MULTILINE_TOOLBAR: &str =
    "Submit message: Esc, then Enter | Navigate history: Arrow Up/Down | Search history: Ctrl+R";

/// History filename under the global config dir (exact mini name).
pub const INTERACTIVE_HISTORY_NAME: &str = "interactive_history.txt";

pub fn interactive_history_path() -> PathBuf {
    global_config_dir().join(INTERACTIVE_HISTORY_NAME)
}

/// Load history entries (oldest → newest) from a prompt_toolkit-compatible FileHistory file.
pub fn load_file_history(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            if !cur.is_empty() {
                entries.push(cur.join("\n"));
                cur.clear();
            }
        } else if let Some(rest) = line.strip_prefix('+') {
            cur.push(rest.to_string());
        } else if line.trim().is_empty() && !cur.is_empty() {
            entries.push(cur.join("\n"));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        entries.push(cur.join("\n"));
    }
    entries
}

/// Append one entry in prompt_toolkit FileHistory format.
pub fn append_file_history(path: &Path, entry: &str) -> io::Result<()> {
    if entry.trim().is_empty() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    writeln!(f, "# {ts:.6}")?;
    for line in entry.lines() {
        writeln!(f, "+{line}")?;
    }
    writeln!(f)?;
    Ok(())
}

/// Multiline prompt with Esc→Enter submit, history arrows, Ctrl+R search (TTY).
///
/// Non-TTY / raw-mode failure: blank-line (or EOF) terminated join — used by tests/pipes.
pub fn multiline_prompt() -> io::Result<String> {
    let _ = ensure_global_config_dir();
    let hist_path = interactive_history_path();
    let history = load_file_history(&hist_path);

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        let text = multiline_prompt_piped()?;
        let _ = append_file_history(&hist_path, &text);
        return Ok(text);
    }

    eprintln!("{MULTILINE_TOOLBAR}");
    match multiline_prompt_raw(&history) {
        Ok(text) => {
            let _ = append_file_history(&hist_path, &text);
            Ok(text)
        }
        Err(_) => {
            // Fall back if raw mode unavailable.
            let text = multiline_prompt_piped()?;
            let _ = append_file_history(&hist_path, &text);
            Ok(text)
        }
    }
}

fn multiline_prompt_piped() -> io::Result<String> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = io::stdin().read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        if trimmed_end.is_empty() && !lines.is_empty() {
            break;
        }
        if trimmed_end.is_empty() && lines.is_empty() {
            continue;
        }
        lines.push(trimmed_end.to_string());
        if !io::stdin().is_terminal() {
            // Keep reading to EOF for pipes.
            continue;
        }
    }
    Ok(lines.join("\n"))
}

fn multiline_prompt_raw(history: &[String]) -> io::Result<String> {
    enable_raw_mode()?;
    let result = (|| -> io::Result<String> {
        let mut lines: Vec<String> = vec![String::new()];
        let mut row = 0usize;
        let mut col = 0usize;
        let mut esc_armed = false;
        let mut hist_idx: Option<usize> = None;
        let mut search: Option<String> = None;
        let mut scratch_before_hist: Option<Vec<String>> = None;

        eprint!("\r\n");
        redraw(&lines, row, col, esc_armed, search.as_deref())?;

        loop {
            if !event::poll(Duration::from_millis(500))? {
                continue;
            }
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }

            // Ctrl+R → reverse history search mode.
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('r') {
                search = Some(String::new());
                redraw(&lines, row, col, esc_armed, search.as_deref())?;
                continue;
            }

            if let Some(ref mut q) = search {
                match key.code {
                    KeyCode::Esc => {
                        search = None;
                    }
                    KeyCode::Enter => {
                        if let Some(hit) = history
                            .iter()
                            .rev()
                            .find(|e| e.to_lowercase().contains(&q.to_lowercase()))
                        {
                            lines = hit.lines().map(str::to_string).collect();
                            if lines.is_empty() {
                                lines.push(String::new());
                            }
                            row = lines.len() - 1;
                            col = lines[row].len();
                        }
                        search = None;
                    }
                    KeyCode::Backspace => {
                        q.pop();
                    }
                    KeyCode::Char(c) => {
                        q.push(c);
                    }
                    _ => {}
                }
                redraw(&lines, row, col, esc_armed, search.as_deref())?;
                continue;
            }

            match key.code {
                KeyCode::Esc => {
                    esc_armed = true;
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Enter if esc_armed => {
                    // Esc, then Enter → submit (D432).
                    let text = lines.join("\n");
                    eprint!("\r\n");
                    let _ = io::stderr().flush();
                    return Ok(text);
                }
                KeyCode::Enter => {
                    esc_armed = false;
                    // Insert newline.
                    let rest = lines[row].split_off(col);
                    lines.insert(row + 1, rest);
                    row += 1;
                    col = 0;
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Up => {
                    if hist_idx.is_none() {
                        scratch_before_hist = Some(lines.clone());
                    }
                    let next = match hist_idx {
                        None if !history.is_empty() => Some(history.len() - 1),
                        Some(i) if i > 0 => Some(i - 1),
                        other => other,
                    };
                    if let Some(i) = next {
                        hist_idx = Some(i);
                        lines = history[i].lines().map(str::to_string).collect();
                        if lines.is_empty() {
                            lines.push(String::new());
                        }
                        row = lines.len() - 1;
                        col = lines[row].len();
                        esc_armed = false;
                        redraw(&lines, row, col, esc_armed, None)?;
                    }
                }
                KeyCode::Down => {
                    if let Some(i) = hist_idx {
                        if i + 1 < history.len() {
                            hist_idx = Some(i + 1);
                            lines = history[i + 1].lines().map(str::to_string).collect();
                        } else {
                            hist_idx = None;
                            lines = scratch_before_hist
                                .take()
                                .unwrap_or_else(|| vec![String::new()]);
                        }
                        if lines.is_empty() {
                            lines.push(String::new());
                        }
                        row = lines.len() - 1;
                        col = lines[row].len();
                        esc_armed = false;
                        redraw(&lines, row, col, esc_armed, None)?;
                    }
                }
                KeyCode::Left => {
                    esc_armed = false;
                    if col > 0 {
                        col -= 1;
                    } else if row > 0 {
                        row -= 1;
                        col = lines[row].len();
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Right => {
                    esc_armed = false;
                    if col < lines[row].len() {
                        col += 1;
                    } else if row + 1 < lines.len() {
                        row += 1;
                        col = 0;
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Backspace => {
                    esc_armed = false;
                    hist_idx = None;
                    if col > 0 {
                        lines[row].remove(col - 1);
                        col -= 1;
                    } else if row > 0 {
                        let cur = lines.remove(row);
                        row -= 1;
                        col = lines[row].len();
                        lines[row].push_str(&cur);
                    }
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                KeyCode::Char(c) => {
                    esc_armed = false;
                    hist_idx = None;
                    lines[row].insert(col, c);
                    col += 1;
                    redraw(&lines, row, col, esc_armed, None)?;
                }
                _ => {}
            }
        }
    })();
    disable_raw_mode()?;
    result
}

fn redraw(
    lines: &[String],
    row: usize,
    col: usize,
    esc_armed: bool,
    search: Option<&str>,
) -> io::Result<()> {
    // Clear a few lines and redraw buffer + toolbar (best-effort terminal UX).
    eprint!("\r\n───\r\n");
    for (i, line) in lines.iter().enumerate() {
        if i == row {
            let (a, b) = line.split_at(col.min(line.len()));
            eprint!("{a}|{b}\r\n");
        } else {
            eprint!("{line}\r\n");
        }
    }
    if let Some(q) = search {
        eprint!("(reverse-i-search)`{q}': \r\n");
    } else if esc_armed {
        eprint!("[Esc armed — press Enter to submit]\r\n");
    }
    eprint!("{MULTILINE_TOOLBAR}\r\n");
    let _ = io::stderr().flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn toolbar_text_matches_mini() {
        assert!(MULTILINE_TOOLBAR.contains("Esc, then Enter"));
        assert!(MULTILINE_TOOLBAR.contains("Arrow Up/Down"));
        assert!(MULTILINE_TOOLBAR.contains("Ctrl+R"));
    }

    #[test]
    fn history_roundtrip_filehistory_format() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(INTERACTIVE_HISTORY_NAME);
        append_file_history(&path, "first").unwrap();
        append_file_history(&path, "line a\nline b").unwrap();
        let entries = load_file_history(&path);
        assert_eq!(
            entries,
            vec!["first".to_string(), "line a\nline b".to_string()]
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("+first"));
        assert!(raw.contains("+line a"));
        assert!(raw.contains("+line b"));
        assert!(raw.contains('#'));
    }

    #[test]
    fn history_path_under_global_config_dir() {
        let dir = tempdir().unwrap();
        std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
        let p = interactive_history_path();
        assert_eq!(p, dir.path().join("interactive_history.txt"));
        std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
    }
}
