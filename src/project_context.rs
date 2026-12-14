//! Bounded, ordered project instructions for local interactive sessions.
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const NAMES: &[&str] = &[
    "AGENTS.override.md",
    "AGENTS.md",
    "AGENTS.MD",
    "CLAUDE.md",
    "CLAUDE.MD",
];
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
pub struct ContextFile {
    pub path: PathBuf,
    pub content: String,
}

#[derive(Debug, Default)]
pub struct ProjectContext {
    pub files: Vec<ContextFile>,
    pub warnings: Vec<String>,
}

impl ProjectContext {
    pub fn load(global: &Path, cwd: &Path) -> Self {
        let mut context = Self::default();
        let mut seen = HashSet::new();
        if let Some(file) = context.read_directory(global) {
            seen.insert(file.path.clone());
            context.files.push(file);
        }
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let shadowed = shadowed_main_dir(&cwd);
        let mut ancestors = Vec::new();
        // Walk upward so aliases keep the closest scope, then render root first.
        for dir in cwd.ancestors() {
            if shadowed.as_deref() == Some(dir) {
                continue;
            }
            if let Some(file) = context.read_directory(dir) {
                if seen.insert(file.path.clone()) {
                    ancestors.push(file);
                }
            }
        }
        ancestors.reverse();
        context.files.extend(ancestors);
        context
    }

    fn read_directory(&mut self, dir: &Path) -> Option<ContextFile> {
        for name in NAMES {
            let path = dir.join(name);
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    self.warnings
                        .push(format!("Cannot read {}: {e}", path.display()));
                    continue;
                }
            }
            match read_file(&path) {
                Ok((content, truncated)) => {
                    if truncated {
                        self.warnings
                            .push(format!("{} truncated to 64 KiB", path.display()));
                    }
                    return Some(ContextFile {
                        path: path.canonicalize().unwrap_or(path),
                        content,
                    });
                }
                Err(e) => self
                    .warnings
                    .push(format!("Cannot read {}: {e}", path.display())),
            }
        }
        None
    }

    pub fn render(&self) -> String {
        if self.files.is_empty() {
            return String::new();
        }
        let mut text =
            String::from("\n<project_context>\nProject-specific instructions and guidelines:\n");
        for file in &self.files {
            let path = file
                .path
                .to_string_lossy()
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            text.push_str(&format!(
                "<project_instructions path=\"{path}\">\n{}\n</project_instructions>\n",
                file.content
            ));
        }
        text.push_str("</project_context>");
        text
    }

    pub fn summary(&self) -> Option<String> {
        (!self.files.is_empty()).then(|| {
            format!(
                "context: {}",
                self.files
                    .iter()
                    .map(|file| file.path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }
}

fn read_file(path: &Path) -> std::io::Result<(String, bool)> {
    // O_NONBLOCK also protects against a file replaced by a FIFO after metadata.
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NONBLOCK);
    }
    let file: File = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > MAX_BYTES;
    bytes.truncate(MAX_BYTES as usize);
    let text = String::from_utf8_lossy(&bytes);
    Ok((text.trim_start_matches('\u{feff}').to_string(), truncated))
}

fn shadowed_main_dir(cwd: &Path) -> Option<PathBuf> {
    let root = cwd.ancestors().find(|p| p.join(".git").exists())?;
    if !root.join(".git").is_file() || !NAMES.iter().any(|name| root.join(name).is_file()) {
        return None;
    }
    let gitfile = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = root.join(gitfile.trim().strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = gitdir.join(common.trim()).canonicalize().ok()?;
    let main = common.parent()?;
    if main != root
        && root.starts_with(main)
        && main.join(".git").canonicalize().ok().as_ref() == Some(&common)
    {
        Some(main.to_path_buf())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_order_bom_bound_and_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("global");
        let cwd = tmp.path().join("repo/sub");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        assert!(ProjectContext::load(&global, &cwd).render().is_empty());
        std::fs::write(global.join("CLAUDE.md"), "global").unwrap();
        std::fs::write(tmp.path().join("repo/AGENTS.md"), "parent").unwrap();
        std::fs::write(cwd.join("AGENTS.md"), "shadowed").unwrap();
        std::fs::write(
            cwd.join("AGENTS.override.md"),
            "\u{feff}closest {{literal}}",
        )
        .unwrap();
        let context = ProjectContext::load(&global, &cwd);
        assert_eq!(
            context
                .files
                .iter()
                .map(|f| f.content.as_str())
                .collect::<Vec<_>>(),
            vec!["global", "parent", "closest {{literal}}"]
        );
        assert!(context.render().contains("<project_instructions path=\""));
        std::fs::write(
            cwd.join("AGENTS.override.md"),
            vec![b'x'; MAX_BYTES as usize + 20],
        )
        .unwrap();
        let context = ProjectContext::load(&global, &cwd);
        assert_eq!(
            context.files.last().unwrap().content.len(),
            MAX_BYTES as usize
        );
        assert_eq!(context.warnings.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn dedupes_realpaths_and_skips_special_files() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let global = tmp.path().join("global");
        let cwd = tmp.path().join("repo/sub");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(tmp.path().join("repo/AGENTS.md"), "one copy").unwrap();
        symlink(tmp.path().join("repo/AGENTS.md"), global.join("AGENTS.md")).unwrap();
        symlink(tmp.path().join("repo/AGENTS.md"), cwd.join("CLAUDE.md")).unwrap();
        std::fs::create_dir(cwd.join("AGENTS.override.md")).unwrap();
        let context = ProjectContext::load(&global, &cwd);
        assert_eq!(context.files.len(), 1);
        assert_eq!(context.files[0].content, "one copy");
    }
    #[test]
    fn nested_worktree_shadows_main_repository_context() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("repo");
        let worktree = main.join("trees/topic");
        let gitdir = main.join(".git/worktrees/topic");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..").unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}", gitdir.display()),
        )
        .unwrap();
        std::fs::write(main.join("AGENTS.md"), "main copy").unwrap();
        std::fs::write(worktree.join("AGENTS.md"), "worktree copy").unwrap();
        let context = ProjectContext::load(&tmp.path().join("global"), &worktree);
        assert_eq!(context.files.len(), 1);
        assert_eq!(context.files[0].content, "worktree copy");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_candidate_warns_and_uses_next_regular_file() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        symlink("AGENTS.override.md", tmp.path().join("AGENTS.override.md")).unwrap();
        std::fs::write(tmp.path().join("CLAUDE.md"), "fallback").unwrap();
        let context = ProjectContext::load(&tmp.path().join("global"), tmp.path());
        assert_eq!(context.warnings.len(), 1);
        assert_eq!(context.files[0].content, "fallback");
    }
}
