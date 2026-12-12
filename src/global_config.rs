//! Global config directory and `.env` helpers (mini-extra `config` parity).
//!
//! Default path: `dirs::config_dir()/bashcrab/.env`
//! Override with `BASHCRAB_GLOBAL_CONFIG_DIR` (directory containing `.env`).

use crate::error::{BashcrabError, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Resolve the global config directory.
pub fn global_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BASHCRAB_GLOBAL_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("bashcrab")
}

/// Path to the global `.env` file.
pub fn global_config_file() -> PathBuf {
    global_config_dir().join(".env")
}

/// Ensure the global config directory exists.
pub fn ensure_global_config_dir() -> Result<PathBuf> {
    let dir = global_config_dir();
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// MSWEA_* / BASHCRAB_* keys recognized in docs and first-run setup (G17).
pub const KNOWN_GLOBAL_ENV_KEYS: &[&str] = &[
    "MSWEA_GLOBAL_CONFIG_DIR",
    "BASHCRAB_GLOBAL_CONFIG_DIR",
    "MSWEA_CONFIGURED",
    "BASHCRAB_CONFIGURED",
    "MSWEA_MODEL_NAME",
    "BASHCRAB_MODEL",
    "MSWEA_MODEL",
    "MSWEA_COST_TRACKING",
    "MSWEA_GLOBAL_COST_LIMIT",
    "BASHCRAB_GLOBAL_COST_LIMIT",
    "MSWEA_GLOBAL_CALL_LIMIT",
    "BASHCRAB_GLOBAL_CALL_LIMIT",
    "MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT",
    "MSWEA_CONFIG_DIR",
    "BASHCRAB_CONFIG_DIR",
    "MSWEA_MINI_CONFIG_PATH",
    "BASHCRAB_MINI_CONFIG_PATH",
    "MSWEA_SILENT_STARTUP",
    "BASHCRAB_SILENT_STARTUP",
    "MSWEA_DOCKER_EXECUTABLE",
    "MSWEA_SINGULARITY_EXECUTABLE",
    "MSWEA_BUBBLEWRAP_EXECUTABLE",
    "MSWEA_INSPECTOR_STYLE_PATH",
];

/// Load the global `.env` into the process environment.
///
/// Does **not** override variables already present in the real environment
/// (mini package-import parity). Use [`reload_global_dotenv`] after `set`/`unset`.
pub fn load_global_dotenv() -> Result<()> {
    let path = global_config_file();
    if path.exists() {
        dotenvy::from_path(&path).map_err(|e| {
            BashcrabError::Config(format!("failed to load {}: {e}", path.display()))
        })?;
    }
    Ok(())
}

/// Reload `.env` with override=true (after config set/unset/edit/setup).
pub fn reload_global_dotenv() -> Result<()> {
    let path = global_config_file();
    if path.exists() {
        dotenvy::from_path_override(&path).map_err(|e| {
            BashcrabError::Config(format!("failed to reload {}: {e}", path.display()))
        })?;
    }
    Ok(())
}

/// Set `KEY=value` in the global `.env` (create file/dir if needed).
pub fn set_key(key: &str, value: &str) -> Result<()> {
    set_key_in_file(&global_config_file(), key, value)
}

/// Unset `KEY` from the global `.env`.
pub fn unset_key(key: &str) -> Result<()> {
    unset_key_in_file(&global_config_file(), key)
}

/// Set a key in an arbitrary `.env` file (used by tests).
pub fn set_key_in_file(path: &Path, key: &str, value: &str) -> Result<()> {
    validate_env_key(key)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let escaped = escape_env_value(value);
    let new_line = format!("{key}={escaped}\n");
    let existing = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };
    let mut out = String::new();
    let mut replaced = false;
    for line in existing.lines() {
        if let Some((k, _)) = split_env_line(line) {
            if k == key {
                out.push_str(&new_line);
                replaced = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !replaced {
        out.push_str(&new_line);
    }
    atomic_write(path, out.as_bytes())?;
    Ok(())
}

/// Remove a key from an arbitrary `.env` file.
pub fn unset_key_in_file(path: &Path, key: &str) -> Result<()> {
    validate_env_key(key)?;
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(path)?;
    let mut out = String::new();
    for line in existing.lines() {
        if let Some((k, _)) = split_env_line(line) {
            if k == key {
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    atomic_write(path, out.as_bytes())?;
    Ok(())
}

/// Interactive / non-interactive first-run setup (marks `BASHCRAB_CONFIGURED=true`).
pub fn setup_interactive(stdin_is_tty: bool) -> Result<()> {
    ensure_global_config_dir()?;
    let file = global_config_file();
    eprintln!("bashcrab global config: {}", file.display());
    eprintln!();
    eprintln!("Popular models + API keys:");
    eprintln!("  anthropic/claude-sonnet-4   (ANTHROPIC_API_KEY or OPENROUTER_API_KEY)");
    eprintln!("  openai/gpt-4o              (OPENAI_API_KEY or OPENROUTER_API_KEY)");
    eprintln!("  Leave blank to skip any prompt.");
    eprintln!();

    let default_model = std::env::var("BASHCRAB_MODEL")
        .or_else(|_| std::env::var("MSWEA_MODEL_NAME"))
        .or_else(|_| std::env::var("MSWEA_MODEL"))
        .unwrap_or_default();

    let model = if stdin_is_tty {
        prompt_line(&format!(
            "Default model [{}]: ",
            if default_model.is_empty() {
                "none"
            } else {
                &default_model
            }
        ))?
    } else {
        default_model.clone()
    };
    let model = if model.is_empty() {
        default_model
    } else {
        model
    };
    if !model.is_empty() {
        set_key("BASHCRAB_MODEL", &model)?;
        // Also set mini-compatible alias for tooling that reads MSWEA_*.
        set_key("MSWEA_MODEL_NAME", &model)?;
    }

    if stdin_is_tty {
        let key_name = prompt_line("API key name (e.g. OPENROUTER_API_KEY): ")?;
        if !key_name.is_empty() {
            let existing = std::env::var(&key_name).unwrap_or_default();
            let key_value = prompt_line(&format!("Value for {key_name}: "))?;
            let key_value = if key_value.is_empty() {
                existing
            } else {
                key_value
            };
            if key_value.is_empty() {
                eprintln!("API key setup skipped (no value). Env vars are fine.");
            } else {
                set_key(&key_name, &key_value)?;
            }
        }
    }

    set_key("BASHCRAB_CONFIGURED", "true")?;
    set_key("MSWEA_CONFIGURED", "true")?;
    reload_global_dotenv()?;
    eprintln!("Config finished. Re-run `bashcrab-extra config setup` (or `bashcrab config setup`) to revisit.");
    Ok(())
}

/// Run setup if `BASHCRAB_CONFIGURED` / `MSWEA_CONFIGURED` is unset.
pub fn configure_if_first_time() -> Result<()> {
    let _ = load_global_dotenv();
    if std::env::var("BASHCRAB_CONFIGURED").is_ok() || std::env::var("MSWEA_CONFIGURED").is_ok() {
        return Ok(());
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Ok(());
    }
    eprintln!("First run — setting up global config…");
    setup_interactive(true)
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn validate_env_key(key: &str) -> Result<()> {
    if key.is_empty()
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || key.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return Err(BashcrabError::Config(format!(
            "invalid env key `{key}` (use [A-Za-z_][A-Za-z0-9_]*)"
        )));
    }
    Ok(())
}

fn escape_env_value(value: &str) -> String {
    if value.is_empty()
        || value.contains(char::is_whitespace)
        || value.contains(['#', '"', '\'', '=', '\\'])
    {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

fn split_env_line(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (k, v) = trimmed.split_once('=')?;
    Some((k.trim(), v))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("env.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn set_and_unset_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        set_key_in_file(&path, "BASHCRAB_MODEL", "openai/gpt-4o").unwrap();
        set_key_in_file(&path, "OPENROUTER_API_KEY", "sk-test").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("BASHCRAB_MODEL=openai/gpt-4o"));
        assert!(text.contains("OPENROUTER_API_KEY=sk-test"));

        set_key_in_file(&path, "BASHCRAB_MODEL", "anthropic/claude").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("BASHCRAB_MODEL=anthropic/claude"));
        assert_eq!(text.matches("BASHCRAB_MODEL=").count(), 1);

        unset_key_in_file(&path, "OPENROUTER_API_KEY").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("OPENROUTER_API_KEY"));
        assert!(text.contains("BASHCRAB_MODEL=anthropic/claude"));
    }

    #[test]
    fn rejects_bad_keys() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        assert!(set_key_in_file(&path, "bad-key", "x").is_err());
        assert!(set_key_in_file(&path, "1ABC", "x").is_err());
    }

    #[test]
    fn quotes_values_with_spaces() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        set_key_in_file(&path, "MSG", "hello world").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("MSG=\"hello world\""));
    }
}
