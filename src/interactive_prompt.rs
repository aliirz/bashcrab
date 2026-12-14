//! Process-cached tool guidance; never interpolate credential values.
use std::{ffi::OsStr, path::Path, sync::OnceLock};

pub fn system_template() -> String {
    static HAS_RG: OnceLock<bool> = OnceLock::new();
    let has_rg = *HAS_RG.get_or_init(|| has_rg_on_path(std::env::var_os("PATH").as_deref()));
    build(has_rg)
}

fn has_rg_on_path(path: Option<&OsStr>) -> bool {
    path.is_some_and(|path| std::env::split_paths(path).any(|dir| executable(&dir.join("rg"))))
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn build(has_rg: bool) -> String {
    let search = if has_rg {
        "- Use rg for searching (it is installed). Prefer its gitignore-aware defaults; explicitly skip node_modules, .git, .pnpm-store, target and dist. Start with targeted paths or rg --files, not broad recursive searches."
    } else {
        "- Use git ls-files to narrow tracked paths. For recursive search, use grep -R with --exclude-dir=.git --exclude-dir=node_modules --exclude-dir=.pnpm-store --exclude-dir=target --exclude-dir=dist; never scan the whole dependency tree."
    };
    let prompt = crate::config::INTERACTIVE_SYSTEM_TEMPLATE.replace(
        "- Prefer rg for searching; skip node_modules, .git, .pnpm-store, target and other ignored directories.", search);
    format!("{prompt}\n{NETWORK_GUIDANCE}")
}

const NETWORK_GUIDANCE: &str = r#"<network_guidance>
You can use bash with curl to read URLs and tickets. Credentials may already be available as environment variables such as LINEAR_API_KEY or GITHUB_TOKEN, or through gh. Check presence without revealing values, for example: [ -n "$LINEAR_API_KEY" ]. Never print credentials, enable shell tracing around them, or include them in files or replies.
For a Linear URL identifying SK-3993, query the API instead of searching the repository for the ticket:
curl -sS https://api.linear.app/graphql -H "Authorization: $LINEAR_API_KEY" -H 'Content-Type: application/json' --data '{"query":"{ issue(id: \"SK-3993\") { identifier title description } }"}'
Use project instruction files for local tool or service guidance. If a URL cannot be reached or authorized, tell the user and ask for the relevant content; do not pretend the repository contains that remote resource.
</network_guidance>"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guidance_matches_available_search_tool_and_contains_no_values() {
        let rg = build(true);
        assert!(rg.contains("Use rg for searching (it is installed)"));
        let fallback = build(false);
        assert!(!fallback.contains("rg for searching"));
        for dir in [".git", "node_modules", ".pnpm-store", "target", "dist"] {
            assert!(fallback.contains(&format!("--exclude-dir={dir}")));
        }
        for prompt in [rg, fallback] {
            assert!(prompt.contains("[ -n \"$LINEAR_API_KEY\" ]"));
            assert!(prompt.contains("https://api.linear.app/graphql"));
            assert!(prompt.contains("Never print credentials"));
        }
    }
    #[cfg(unix)]
    #[test]
    fn path_detection_checks_executable_once_without_spawning() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_rg_on_path(Some(dir.path().as_os_str())));
        std::fs::write(dir.path().join("rg"), "synthetic").unwrap();
        std::fs::set_permissions(
            dir.path().join("rg"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        assert!(!has_rg_on_path(Some(dir.path().as_os_str())));
        std::fs::set_permissions(
            dir.path().join("rg"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        assert!(has_rg_on_path(Some(dir.path().as_os_str())));
        assert!(!has_rg_on_path(None));
    }
}
