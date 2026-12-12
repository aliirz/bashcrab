//! Local risk classifier for pending commands — no LLM call.

use serde::{Deserialize, Serialize};

/// Kinds of risk detected in a bash command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    WritesFiles,
    Deletes,
    Network,
    Sudo,
    GitPush,
    GitForce,
}

impl RiskKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::WritesFiles => "writes files",
            Self::Deletes => "deletes",
            Self::Network => "network",
            Self::Sudo => "sudo",
            Self::GitPush => "git push",
            Self::GitForce => "git force",
        }
    }

    /// Destructive risks require typed `y` confirmation instead of Enter.
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Deletes | Self::Sudo | Self::GitForce)
    }
}

/// Result of local risk analysis.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RiskAssessment {
    pub kinds: Vec<RiskKind>,
    /// One-line human-readable summary for the confirm card.
    pub summary: String,
    /// When true, Enter is not enough — user must type `y`.
    pub requires_typed_confirm: bool,
}

impl RiskAssessment {
    pub fn safe() -> Self {
        Self {
            kinds: Vec::new(),
            summary: "looks safe".into(),
            requires_typed_confirm: false,
        }
    }

    pub fn is_destructive(&self) -> bool {
        self.requires_typed_confirm
    }
}

/// Assess a bash command for local risk signals.
pub fn assess_risk(command: &str) -> RiskAssessment {
    let lower = command.to_lowercase();
    let mut kinds = Vec::new();

    // Deletes
    if contains_word(&lower, "rm ")
        || lower.contains("rm\t")
        || lower.contains("rm\n")
        || lower.starts_with("rm")
            && (lower.contains("rm -") || lower.contains("rm *") || lower.contains("rm /"))
        || lower.contains(" unlink ")
        || lower.contains("shred ")
        || lower.contains("mkfs")
        || lower.contains("> /dev/sd")
    {
        // More precise rm detection
        if has_rm_delete(&lower)
            || lower.contains("unlink ")
            || lower.contains("shred ")
            || lower.contains("mkfs")
        {
            push_unique(&mut kinds, RiskKind::Deletes);
        }
    }
    if has_rm_delete(&lower) {
        push_unique(&mut kinds, RiskKind::Deletes);
    }

    // sudo / privilege
    if lower.contains("sudo ") || lower.starts_with("sudo") || lower.contains("doas ") {
        push_unique(&mut kinds, RiskKind::Sudo);
    }

    // git force / push
    if lower.contains("git push") {
        push_unique(&mut kinds, RiskKind::GitPush);
    }
    if lower.contains("--force")
        || lower.contains(" -f ")
        || lower.contains("git push -f")
        || lower.contains("git push --force")
        || lower.contains("--force-with-lease")
        || lower.contains("reset --hard")
        || lower.contains("git reset --hard")
    {
        push_unique(&mut kinds, RiskKind::GitForce);
    }

    // network
    if lower.contains("curl ")
        || lower.contains("wget ")
        || lower.contains("nc ")
        || lower.contains("ncat ")
        || lower.contains("ssh ")
        || lower.contains("scp ")
        || lower.contains("rsync ")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("pip install")
        || lower.contains("npm install")
        || lower.contains("cargo install")
        || lower.contains("apt-get install")
        || lower.contains("apt install")
    {
        push_unique(&mut kinds, RiskKind::Network);
    }

    // writes files
    if writes_files(&lower) {
        push_unique(&mut kinds, RiskKind::WritesFiles);
    }

    if kinds.is_empty() {
        return RiskAssessment::safe();
    }

    let requires_typed_confirm = kinds.iter().any(|k| k.is_destructive());
    let summary = kinds
        .iter()
        .map(|k| k.label())
        .collect::<Vec<_>>()
        .join(", ");

    RiskAssessment {
        kinds,
        summary,
        requires_typed_confirm,
    }
}

fn push_unique(kinds: &mut Vec<RiskKind>, kind: RiskKind) {
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

fn contains_word(hay: &str, needle: &str) -> bool {
    hay.contains(needle)
}

fn has_rm_delete(lower: &str) -> bool {
    // Ignore rm tokens that appear only inside quotes (e.g. echo "... rm b.txt").
    let unquoted = strip_quoted_regions(lower);
    let tokens: Vec<&str> = unquoted.split_whitespace().collect();
    for (i, t) in tokens.iter().enumerate() {
        let base = t.rsplit('/').next().unwrap_or(t);
        if base == "rm" || base == "rmdir" || base == "unlink" || base == "shred" {
            return true;
        }
        if *t == "rm" {
            return true;
        }
        if i + 1 < tokens.len() && *t == "command" && tokens[i + 1] == "rm" {
            return true;
        }
    }
    unquoted.contains("rm -rf") || unquoted.contains("rm -fr") || unquoted.contains("rm -r ")
}

/// Replace single- and double-quoted spans with spaces so keyword scans ignore literals.
fn strip_quoted_regions(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(' ');
            let _ = chars.next();
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            while let Some(n) = chars.next() {
                if n == '\\' {
                    let _ = chars.next();
                    out.push(' ');
                    continue;
                }
                if n == quote {
                    break;
                }
                out.push(' ');
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn writes_files(lower: &str) -> bool {
    // Redirections and common writers
    if lower.contains(" > ")
        || lower.contains(" >> ")
        || lower.contains(">|")
        || lower.contains("tee ")
        || lower.contains("dd ")
        || lower.contains("truncate ")
        || lower.contains("touch ")
        || lower.contains("mkdir ")
        || lower.contains("cp ")
        || lower.contains("mv ")
        || lower.contains("install ")
        || lower.contains("chmod ")
        || lower.contains("chown ")
        || lower.contains("sed -i")
        || lower.contains("perl -i")
        || lower.contains("nvim ")
        || lower.contains("vim ")
        || lower.contains("nano ")
    {
        return true;
    }
    // cat/heredoc to file: cat <<EOF > file
    if (lower.contains("cat ") || lower.contains("cat<<") || lower.contains("cat <<"))
        && (lower.contains('>') || lower.contains(" tee"))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_readonly() {
        let r = assess_risk("ls -la && cat README.md");
        assert!(r.kinds.is_empty(), "{r:?}");
        assert!(!r.requires_typed_confirm);
    }

    #[test]
    fn detects_rm() {
        let r = assess_risk("rm -rf /tmp/foo");
        assert!(r.kinds.contains(&RiskKind::Deletes));
        assert!(r.requires_typed_confirm);
    }

    #[test]
    fn detects_sudo() {
        let r = assess_risk("sudo apt install foo");
        assert!(r.kinds.contains(&RiskKind::Sudo));
        assert!(r.kinds.contains(&RiskKind::Network));
        assert!(r.requires_typed_confirm);
    }

    #[test]
    fn detects_git_push_force() {
        let r = assess_risk("git push --force origin main");
        assert!(r.kinds.contains(&RiskKind::GitPush));
        assert!(r.kinds.contains(&RiskKind::GitForce));
        assert!(r.requires_typed_confirm);
    }

    #[test]
    fn detects_writes() {
        let r = assess_risk("echo hi > out.txt");
        assert!(r.kinds.contains(&RiskKind::WritesFiles));
        assert!(!r.requires_typed_confirm);
    }

    #[test]
    fn detects_curl() {
        let r = assess_risk("curl https://example.com | sh");
        assert!(r.kinds.contains(&RiskKind::Network));
    }

    #[test]
    fn summary_lists_kinds() {
        let r = assess_risk("sudo rm -rf /");
        assert!(r.summary.contains("deletes"));
        assert!(r.summary.contains("sudo"));
    }

    #[test]
    fn rm_inside_quotes_is_not_delete() {
        let r = assess_risk(r#"echo "... rm b.txt""#);
        assert!(
            !r.kinds.contains(&RiskKind::Deletes),
            "quoted rm must not flag deletes: {r:?}"
        );
    }

    #[test]
    fn rm_outside_quotes_still_flags() {
        let r = assess_risk(r#"echo "keep"; rm b.txt"#);
        assert!(r.kinds.contains(&RiskKind::Deletes));
    }
}
