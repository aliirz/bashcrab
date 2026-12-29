//! All live rows, including popovers, share the editor's redraw boundary.
use super::{fit_width, sanitize_terminal_text, Editor};
use crate::agent::display::{paint, secondary};
use unicode_width::UnicodeWidthChar;

impl Editor {
    fn label(&self, text: &str) -> String {
        fit_width(
            &sanitize_terminal_text(text).replace('\n', " "),
            self.width - 1,
        )
    }

    fn rule(&self, title: &str, style: &str) -> String {
        let bar = if self.caps.unicode { "─" } else { "-" };
        let mut line = if title.is_empty() {
            String::new()
        } else {
            format!("{bar} {title} ")
        };
        line.push_str(&bar.repeat((self.width - 1).saturating_sub(line.chars().count())));
        let line = self.label(&line);
        if style.is_empty() {
            secondary(self.caps, &line)
        } else {
            paint(self.caps, style, &line)
        }
    }

    fn draft_rows(&self) -> (Vec<String>, (usize, usize)) {
        let mut safe = sanitize_terminal_text(&self.text);
        let mut offset = sanitize_terminal_text(&self.text[..self.cursor]).len();
        if let Some(range) = &self.fold {
            if range.end <= offset && safe.get(range.clone()).is_some() {
                let marker = format!("[Pasted {} lines]", safe[range.clone()].lines().count());
                safe.replace_range(range.clone(), &marker);
                offset = offset - range.len() + marker.len();
            }
        }
        let mut rows = vec![String::from(if self.caps.unicode { "› " } else { "> " })];
        let mut col = 2;
        let mut cursor = (0, 2);
        for (i, c) in safe.char_indices() {
            let len = c.width().unwrap_or(0);
            if col + len >= self.width && c != '\n' {
                rows.push(String::from("  "));
                col = 2;
            }
            if i == offset {
                cursor = (rows.len() - 1, col)
            }
            if c == '\n' {
                rows.push(String::from(if self.caps.unicode { "· " } else { "| " }));
                col = 2;
            } else {
                rows.last_mut().unwrap().push(c);
                col += len;
            }
        }
        if offset >= safe.len() {
            cursor = (rows.len() - 1, col)
        }
        if self.text.is_empty() {
            let hint = if self.editing_command {
                "Enter edited Bash command"
            } else if self.restoring {
                "Type the confirmation below or Esc to cancel"
            } else if self.approval && self.approval_shortcuts {
                "Reply to reject or choose below"
            } else if self.approval {
                "y+enter run · enter or text rejects"
            } else if !self.activity.is_empty() {
                "Ask bashcrab · Enter steer · Ctrl+F follow-up · Esc stop"
            } else {
                "Ask bashcrab to do something…  @ files  / commands"
            };
            rows[0].push_str(&secondary(self.caps, &fit_width(hint, self.width - 3)));
        }
        (rows, cursor)
    }

    fn menu(&self, available: usize) -> Vec<String> {
        if available == 0 {
            return vec![];
        }
        let mut items = if self.approving() {
            self.approvals()
                .iter()
                .map(|a| a.label().to_string())
                .collect()
        } else {
            self.choices()
                .into_iter()
                .map(|choice| choice.label)
                .collect::<Vec<_>>()
        };
        if self.search.is_some() && items.is_empty() {
            items.push("No matches".into())
        }
        let first = (self.selection + 1).saturating_sub(available);
        items
            .into_iter()
            .enumerate()
            .skip(first)
            .take(available)
            .map(|(i, item)| {
                if i == self.selection {
                    paint(self.caps, "1;36", &self.label(&format!("> {item}")))
                } else {
                    secondary(self.caps, &self.label(&format!("  {item}")))
                }
            })
            .collect()
    }

    pub(super) fn layout(&self) -> (Vec<String>, (usize, usize)) {
        let cap = self.height.saturating_sub(1).max(1);
        if !self.overlay.is_empty() {
            let rows = self
                .overlay
                .iter()
                .take(cap)
                .map(|s| self.label(s))
                .collect::<Vec<_>>();
            return (rows, (0, 0));
        }
        let mut top = Vec::new();
        if !self.activity.is_empty() {
            top.push(paint(self.caps, "36", &self.label(&self.activity)))
        } else if self.reserve_activity {
            top.push(String::new())
        }
        let hidden = self.pending.len().saturating_sub(3);
        if hidden > 0 {
            top.push(secondary(
                self.caps,
                &self.label(&format!("+{hidden} pending")),
            ))
        }
        for s in self.pending.iter().skip(hidden) {
            top.push(secondary(self.caps, &self.label(s)))
        }
        if let Some(error) = &self.notice {
            top.push(paint(self.caps, "33", &self.label(error)))
        }
        if let Some(query) = &self.search {
            top.push(paint(
                self.caps,
                "1",
                &self.label(&format!("History  {query}")),
            ));
        }
        let (title, style) = if self.restoring {
            ("Restore file", "1;33")
        } else if self.approval {
            if self.approval_shortcuts {
                ("Approval", "33")
            } else {
                ("Destructive command", "1;31")
            }
        } else if self.editing_command {
            ("Edit Bash command", "33")
        } else if self.text.trim_start().starts_with("!!") {
            ("Bash · private", "35")
        } else if self.text.trim_start().starts_with('!') {
            ("Bash · shared", "35")
        } else if self.yolo {
            ("YOLO", "1;33")
        } else {
            ("", "")
        };
        let mut bottom = Vec::new();
        if cap >= 4 {
            top.push(self.rule(title, style));
            bottom.push(self.rule("", style));
        }
        for s in self.status.lines().take(2) {
            bottom.push(secondary(self.caps, &self.label(s)));
        }
        bottom.truncate(cap - 1);
        let room = cap - 1 - bottom.len();
        if top.len() > room {
            top.drain(..top.len() - room);
        }
        let menu = self.menu((room - top.len()).min(5));
        let (draft, mut cursor) = self.draft_rows();
        let visible = cap - top.len() - bottom.len() - menu.len();
        let start = (cursor.0 + 1).saturating_sub(visible);
        cursor.0 = cursor.0 - start + top.len();
        top.extend(draft.into_iter().skip(start).take(visible));
        top.extend(menu);
        top.extend(bottom);
        (top, cursor)
    }
}
