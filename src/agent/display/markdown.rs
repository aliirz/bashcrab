//! A small, line-oriented Markdown renderer. Input is already sanitized.
//! Preserve code as typed and leave unsupported markup visible.
use super::{
    accent, highlight_shell_line, paint, secondary, DisplayCaps, ACCENT, CYAN, GREEN, SECONDARY,
    YELLOW,
};
use regex::Regex;
use std::sync::LazyLock;
use unicode_width::UnicodeWidthStr;

pub(super) fn render(text: &str, caps: DisplayCaps, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    let mut fence = None;
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some((marker, lang)) = fence {
            if trimmed.trim_end() == marker {
                fence = None;
                out.push(secondary(caps, line));
            } else {
                out.push(code_line(line, lang, caps));
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let end = trimmed
                .find(|ch| !trimmed.starts_with(ch))
                .unwrap_or(trimmed.len());
            let (marker, lang) = trimmed.split_at(end);
            fence = Some((marker, lang.trim()));
            out.push(secondary(caps, line));
            continue;
        }

        if let Some(header) = cells(line) {
            if lines
                .peek()
                .is_some_and(|next| is_divider(next, header.len()))
            {
                let divider = lines.next().unwrap();
                let mut table = vec![header];
                while let Some(row) = lines.peek().and_then(|s| cells(s)) {
                    if row.len() != table[0].len() {
                        break;
                    }
                    lines.next();
                    table.push(row);
                }
                out.extend(render_table(&table, divider, caps, width));
                continue;
            }
        }

        if trimmed.starts_with('#') && trimmed.trim_start_matches('#').starts_with(' ') {
            out.push(paint(caps, "1", line));
            continue;
        }
        let indent = &line[..line.len() - trimmed.len()];
        let (prefix, body) = if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            (
                format!(
                    "{indent}{} ",
                    accent(caps, if caps.unicode { "•" } else { "-" })
                ),
                item,
            )
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            (
                format!(
                    "{indent}{} ",
                    secondary(caps, if caps.unicode { "│" } else { ">" })
                ),
                quote,
            )
        } else {
            (indent.to_string(), trimmed)
        };
        let hanging = line.len() - body.len();
        let spans = inline(body);
        let mut row = prefix;
        let mut used = hanging;
        for (style, text) in spans {
            let mut part = String::new();
            for word in text.split_inclusive(' ') {
                let len = word.width();
                if used > hanging && used.saturating_add(len) > width && hanging < width {
                    row.push_str(&styled(caps, style, part.trim_end()));
                    out.push(row.trim_end().to_owned());
                    row = " ".repeat(hanging);
                    part.clear();
                    used = hanging;
                }
                used += len;
                part.push_str(word);
            }
            row.push_str(&styled(caps, style, &part));
        }
        out.push(row);
    }
    out
}

fn styled(caps: DisplayCaps, style: &str, text: &str) -> String {
    if style.is_empty() {
        text.to_owned()
    } else {
        paint(caps, style, text)
    }
}

// Deliberately keep patterns local to one line. Unmatched delimiters are literal.
fn inline(line: &str) -> Vec<(&'static str, &str)> {
    static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\*\*(?P<bold>[^*]+)\*\*|`(?P<code>[^`]+)`|\[(?P<label>[^\]]+)\]\((?P<url>[^)]+)\)",
        )
        .unwrap()
    });
    let mut end = 0;
    let mut spans = Vec::new();
    for found in MARKUP.captures_iter(line) {
        let whole = found.get(0).unwrap();
        spans.push(("", &line[end..whole.start()]));
        if let Some(bold) = found.name("bold") {
            spans.push(("1", bold.as_str()));
        } else if let Some(code) = found.name("code") {
            spans.push((CYAN, code.as_str()));
        } else {
            spans.push(("4", found.name("label").unwrap().as_str()));
            spans.push(("", " ("));
            spans.push((CYAN, found.name("url").unwrap().as_str()));
            spans.push(("", ")"));
        }
        end = whole.end();
    }
    spans.push(("", &line[end..]));
    spans
}

fn cells(line: &str) -> Option<Vec<&str>> {
    if !line.contains('|') || line.contains(r"\|") {
        return None;
    }
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let parts: Vec<_> = line.split('|').map(str::trim).collect();
    (parts.len() > 1).then_some(parts)
}

fn is_divider(line: &str, n: usize) -> bool {
    cells(line).is_some_and(|parts| {
        parts.len() == n
            && parts.iter().all(|text| {
                let text = text.trim_matches(':');
                text.len() >= 3 && text.chars().all(|ch| ch == '-')
            })
    })
}

fn render_table(rows: &[Vec<&str>], divider: &str, caps: DisplayCaps, width: usize) -> Vec<String> {
    let cols = cells(divider).unwrap();
    let mut widths = vec![0; cols.len()];
    for row in rows {
        for (w, value) in widths.iter_mut().zip(row) {
            *w = (*w).max(value.width());
        }
    }
    let compact = widths.iter().sum::<usize>() + 3 * (widths.len() - 1) > width;
    let mut out = Vec::new();
    let sep = secondary(caps, if caps.unicode { " │ " } else { " | " });
    for (i, row) in rows.iter().enumerate() {
        if compact && rows.len() > 1 {
            if i > 0 {
                if i > 1 {
                    out.push(String::new());
                }
                for (name, value) in rows[0].iter().zip(row) {
                    out.push(format!("{}  {value}", paint(caps, "1", name)));
                }
            }
            continue;
        }
        let values = row
            .iter()
            .enumerate()
            .map(|(j, cell)| {
                let pad = " ".repeat(widths[j] - cell.width());
                let content = if i == 0 {
                    paint(caps, "1", cell)
                } else {
                    cell.to_string()
                };
                if cols[j].ends_with(':') {
                    format!("{pad}{content}")
                } else {
                    format!("{content}{pad}")
                }
            })
            .collect::<Vec<_>>();
        out.push(values.join(&sep).trim_end().to_string());
        if i == 0 {
            let (rule, joint) = if caps.unicode {
                ("─", "─┼─")
            } else {
                ("-", "-+-")
            };
            out.push(secondary(
                caps,
                &widths
                    .iter()
                    .map(|w| rule.repeat(*w))
                    .collect::<Vec<_>>()
                    .join(joint),
            ));
        }
    }
    out
}

/// Lexical colour only. Never change the visible content of fenced or read code.
pub(super) fn code_line(line: &str, lang: &str, caps: DisplayCaps) -> String {
    if !caps.color {
        return line.to_owned();
    }
    match lang {
        "sh" | "bash" | "zsh" | "shell" => return highlight_shell_line(line, caps),
        "rust" | "rs" | "py" | "python" | "ts" | "tsx" | "js" | "jsx" | "javascript"
        | "typescript" | "go" | "json" | "toml" | "yaml" | "yml" | "java" | "c" | "cpp" => {}
        _ => return line.to_owned(),
    }
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r###"(?P<string>"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|(?P<comment>//.*|# .*)|(?P<number>\b[0-9]+(?:\.[0-9]+)?\b)|\b(?:fn|def|class|function|let|mut|const|var|return|import|from|export|pub|struct|enum|impl|trait|use|mod|async|await|if|else|elif|for|loop|while|match|case|switch|in|break|continue|type|interface|true|false|True|False|null|None|package|func)\b"###
    ).unwrap()
    });
    let mut result = String::new();
    let mut end = 0;
    for found in TOKENS.captures_iter(line) {
        let token = found.get(0).unwrap();
        result.push_str(&line[end..token.start()]);
        let style = if found.name("comment").is_some() {
            SECONDARY
        } else if found.name("string").is_some() {
            GREEN
        } else if found.name("number").is_some() {
            YELLOW
        } else {
            ACCENT
        };
        result.push_str(&paint(caps, style, token.as_str()));
        end = token.end();
    }
    result.push_str(&line[end..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_tables_use_terminal_columns_and_stack_when_narrow() {
        let text = "|Name|Count|\n|---|---:|\n|猫|10|\n|rust|2|";
        let wide = render(text, DisplayCaps::plain(), 40);
        assert_eq!(wide[2], "猫   |    10");
        let narrow = render(text, DisplayCaps::plain(), 10);
        assert_eq!(
            narrow,
            ["Name  猫", "Count  10", "", "Name  rust", "Count  2"]
        );
    }

    #[test]
    fn wrap_bullets_preserving_indent_and_visible_urls() {
        let lines = render("  - **one** two three\n> [x](y)", DisplayCaps::plain(), 12);
        assert_eq!(lines, ["  - one two", "    three", "> x (y)"]);
    }

    #[test]
    fn lexical_colours_preserve_every_character_inside_unclosed_fences() {
        for (lang, text) in [
            ("sh", "echo \"$A\" # hello"),
            ("rs", "let 価格 = \"x\"; // note"),
            ("unknown", "- **bold**"),
        ] {
            let block = format!("~~~{lang}\n{text}");
            let ansi = render(&block, DisplayCaps::ansi(), 10);
            assert_eq!(super::super::sanitize_terminal_text(&ansi[1]), text);
            let plain = render(&block, DisplayCaps::plain(), 10);
            assert_eq!(plain.join("\n"), block);
        }
    }
}
