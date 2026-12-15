//! Completion stays local. Selecting a path inserts its name, never its contents.
use super::{sanitize_terminal_text, Editor};
use std::{collections::VecDeque, path::Path};

pub(super) const COMMANDS: &[(&str, &str)] = &[
    ("/model", "Choose a model"),
    ("/confirm", "Ask before running commands"),
    ("/output", "Inspect the latest command"),
    ("/help", "Show keyboard shortcuts"),
    ("/quit", "Leave this conversation"),
    ("/yolo", "Auto-run ordinary commands"),
];

pub(super) struct Choice {
    pub value: String,
    pub label: String,
}

fn files(root: &Path) -> Vec<String> {
    // Bound both traversal and retained paths for large or generated workspaces.
    let mut budget = 20_000;
    let mut dirs = VecDeque::from([root.to_path_buf()]);
    let mut paths = Vec::new();
    while let Some(dir) = dirs.pop_front() {
        let Ok(entries) = dir.read_dir() else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                return paths;
            }
            budget -= 1;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.') || sanitize_terminal_text(&name) != name || name.contains('\n')
            {
                continue;
            }
            let path = entry.path();
            if kind.is_dir()
                && !matches!(
                    name.as_str(),
                    "target" | "node_modules" | "dist" | "vendor" | "__pycache__"
                )
            {
                dirs.push_back(path);
            } else if kind.is_file() {
                if let Ok(name) = path.strip_prefix(root) {
                    paths.push(name.to_string_lossy().into_owned());
                }
            }
        }
    }
    paths
}

// Rank contiguous matches first, then ordered subsequences with the fewest gaps.
fn rank(path: &str, query: &str) -> Option<(bool, usize, usize)> {
    let lower = path.to_lowercase();
    if let Some(offset) = lower.find(query) {
        return Some((false, offset, path.len()));
    }
    let mut rest = lower.as_str();
    let mut gaps = 0;
    for c in query.chars() {
        let i = rest.find(c)?;
        gaps += i;
        rest = &rest[i + c.len_utf8()..];
    }
    Some((true, gaps, path.len()))
}

impl Editor {
    fn mention(&self) -> Option<&str> {
        if self.approval
            || self.text.trim_start().starts_with(['!', '/'])
            || self
                .fold
                .as_ref()
                .is_some_and(|fold| self.text.len() == fold.end)
        {
            return None;
        }
        self.text[..self.cursor]
            .rsplit(char::is_whitespace)
            .next()?
            .strip_prefix('@')
    }

    pub(super) fn choices(&self) -> Vec<Choice> {
        if let Some(query) = &self.search {
            let needle = query.to_lowercase();
            return self
                .history
                .iter()
                .rev()
                .filter(|s| s.to_lowercase().contains(&needle))
                .take(100)
                .map(|s| Choice {
                    value: s.clone(),
                    label: s.replace('\n', " "),
                })
                .collect();
        }
        if self.dismissed || self.editing_command {
            return Vec::new();
        }
        if self.text.starts_with('/') && !self.text.contains(char::is_whitespace) {
            return self
                .commands
                .iter()
                .filter(|(cmd, _)| cmd.starts_with(&self.text))
                .map(|(cmd, desc)| Choice {
                    value: cmd.to_string(),
                    label: format!("{cmd:<12} {desc}"),
                })
                .collect();
        }
        let Some(query) = self.mention() else {
            return Vec::new();
        };
        let query = query.to_lowercase();
        let paths = self.paths.get_or_init(|| files(Path::new(".")));
        let mut best = Vec::new();
        for path in paths {
            if let Some(score) = rank(path, &query) {
                let item = (score, path);
                let i = best.partition_point(|other| other < &item);
                if i < 100 {
                    best.insert(i, item);
                    best.truncate(100);
                }
            }
        }
        best.into_iter()
            .enumerate()
            .map(|(i, (_, path))| {
                let label = if i == self.selection {
                    std::fs::symlink_metadata(path)
                        .ok()
                        .filter(|meta| meta.is_file())
                        .map(|meta| format!("{path}   {} B · Tab insert", meta.len()))
                        .unwrap_or_else(|| path.clone())
                } else {
                    path.clone()
                };
                Choice {
                    value: path.clone(),
                    label,
                }
            })
            .collect()
    }

    pub(super) fn choose(&mut self) -> bool {
        let choices = self.choices();
        let Some(choice) = choices.get(self.selection) else {
            return false;
        };
        if let Some(query) = self.mention() {
            let start = self.cursor - query.len();
            let value = if choice.value.contains(char::is_whitespace) {
                format!("{:?} ", choice.value)
            } else {
                format!("{} ", choice.value)
            };
            self.text.replace_range(start..self.cursor, &value);
            self.cursor = start + value.len();
        } else {
            self.replace(choice.value.clone());
        }
        self.dismissed = true;
        self.selection = 0;
        true
    }

    pub(super) fn step_selection(&mut self, up: bool, count: usize) {
        if count > 0 {
            self.selection = (self.selection + if up { count - 1 } else { 1 }) % count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_is_relative_and_skips_hidden_generated_and_symlinked_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in ["src", "target", ".git"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("main.rs"), "").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("loop")).unwrap();
        assert_eq!(files(root), ["src/main.rs"]);
    }
}
