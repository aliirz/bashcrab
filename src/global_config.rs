//! Global config directory and `.env` helpers (mini-extra `config` parity).
//!
//! Default path: `dirs::config_dir()/bashcrab/.env`
//! Override with `BASHCRAB_GLOBAL_CONFIG_DIR` / `MSWEA_GLOBAL_CONFIG_DIR`.

use crate::error::{BashcrabError, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Resolve the global config directory.
pub fn global_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("BASHCRAB_GLOBAL_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(dir) = std::env::var("MSWEA_GLOBAL_CONFIG_DIR") {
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
    "LITELLM_MODEL_REGISTRY_PATH",
];

/// Exact mini `_SETUP_HELP` (prompt texts match mini; D074–D084).
pub const SETUP_HELP: &str = "To get started, we need to set up your global config file.\n\n\
You can edit it manually or use the mini-extra config set or mini-extra config edit commands.\n\n\
This setup will ask you for your model and an API key.\n\n\
Here's a few popular models and the required API keys:\n\n\
anthropic/claude-opus-4-6-20260205 (ANTHROPIC_API_KEY)\n\
openai/gpt-5.4 or openai/gpt-5.4-mini (OPENAI_API_KEY)\n\
gemini/gemini-3-pro-preview (GEMINI_API_KEY)\n\n\
Note: Please always include the provider (e.g., \"openai/\") in the model name.\n\n\
You can leave any setting blank to skip it.\n\n\
More information at https://mini-swe-agent.com/latest/quickstart/\n\
To find the best model, check the leaderboard at https://swebench.com/\n";

/// D081 — note shown before API key prompts.
pub const SETUP_ENV_KEYS_NOTE: &str =
    "If you already have your API keys set as environment variables, you can ignore the next question.";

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

pub fn set_key(key: &str, value: &str) -> Result<()> {
    validate_env_key(key)?;
    ensure_global_config_dir()?;
    set_key_in_file(&global_config_file(), key, value)
}

pub fn unset_key(key: &str) -> Result<()> {
    validate_env_key(key)?;
    unset_key_in_file(&global_config_file(), key)
}

pub fn set_key_in_file(path: &Path, key: &str, value: &str) -> Result<()> {
    let mut map = read_env_map(path)?;
    map.insert(key.to_string(), value.to_string());
    write_env_map(path, &map)
}

pub fn unset_key_in_file(path: &Path, key: &str) -> Result<()> {
    let mut map = read_env_map(path)?;
    map.remove(key);
    write_env_map(path, &map)
}

fn read_env_map(path: &Path) -> Result<std::collections::BTreeMap<String, String>> {
    let mut map = std::collections::BTreeMap::new();
    if !path.exists() {
        return Ok(map);
    }
    let text = std::fs::read_to_string(path)?;
    for line in text.lines() {
        if let Some((k, v)) = split_env_line(line) {
            map.insert(k.to_string(), v.to_string());
        }
    }
    Ok(map)
}

fn write_env_map(path: &Path, map: &std::collections::BTreeMap<String, String>) -> Result<()> {
    let mut out = String::new();
    for (k, v) in map {
        out.push_str(k);
        out.push('=');
        out.push_str(&escape_env_value(v));
        out.push('\n');
    }
    atomic_write(path, out.as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("env.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Interactive / non-interactive first-run setup (marks `MSWEA_CONFIGURED=true`).
pub fn setup_interactive(stdin_is_tty: bool) -> Result<()> {
    ensure_global_config_dir()?;
    let file = global_config_file();
    // D260 — help/setup prints .env path.
    eprintln!("{SETUP_HELP}");
    eprintln!("Global config file: {}", file.display());
    eprintln!();

    let default_model = std::env::var("MSWEA_MODEL_NAME")
        .or_else(|_| std::env::var("BASHCRAB_MODEL"))
        .or_else(|_| std::env::var("MSWEA_MODEL"))
        .unwrap_or_default();

    let model = if stdin_is_tty {
        // Exact mini prompt (D075).
        prompt_line_with_default(
            "Enter your default model (e.g., anthropic/claude-opus-4-6-20260205): ",
            &default_model,
        )?
    } else {
        default_model.clone()
    };
    if !model.is_empty() {
        set_key("MSWEA_MODEL_NAME", &model)?;
        set_key("BASHCRAB_MODEL", &model)?;
    }

    // D081
    eprintln!("{SETUP_ENV_KEYS_NOTE}");
    let key_name = if stdin_is_tty {
        prompt_line("Enter your API key name (e.g., ANTHROPIC_API_KEY): ")?
    } else {
        String::new()
    };
    let mut key_value = None;
    if !key_name.is_empty() {
        let existing = std::env::var(&key_name).unwrap_or_default();
        let v = if stdin_is_tty {
            prompt_line_with_default(
                "Enter your API key value (e.g., sk-1234567890): ",
                &existing,
            )?
        } else {
            existing
        };
        if !v.is_empty() {
            set_key(&key_name, &v)?;
            key_value = Some(v);
        }
    }
    if key_value.is_none() {
        // Exact mini (D083).
        eprintln!(
            "API key setup not completed. Totally fine if you have your keys as environment variables."
        );
    }

    set_key("MSWEA_CONFIGURED", "true")?;
    set_key("BASHCRAB_CONFIGURED", "true")?;
    reload_global_dotenv()?;
    // Exact mini finish (D084) — prompt text keeps mini-extra.
    eprintln!();
    eprintln!("Config finished. If you want to revisit it, run mini-extra config setup.");
    Ok(())
}

/// Run setup if `MSWEA_CONFIGURED` / `BASHCRAB_CONFIGURED` is unset.
pub fn configure_if_first_time() -> Result<()> {
    let _ = load_global_dotenv();
    if std::env::var("MSWEA_CONFIGURED").is_ok() || std::env::var("BASHCRAB_CONFIGURED").is_ok() {
        return Ok(());
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return Ok(());
    }
    setup_interactive(true)
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn prompt_line_with_default(prompt: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        return prompt_line(prompt);
    }
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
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
    let v = v.trim().trim_matches('"');
    Some((k.trim(), v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn setup_help_matches_mini_phrases() {
        assert!(SETUP_HELP.contains("To get started, we need to set up your global config file."));
        assert!(SETUP_HELP.contains("mini-extra config set"));
        assert!(SETUP_HELP.contains("anthropic/claude-opus-4-6-20260205"));
        assert!(SETUP_HELP.contains("Please always include the provider"));
        assert_eq!(
            SETUP_ENV_KEYS_NOTE,
            "If you already have your API keys set as environment variables, you can ignore the next question."
        );
    }

    #[test]
    fn set_and_unset_roundtrip() {
        let dir = tempdir().unwrap();
        std::env::set_var("BASHCRAB_GLOBAL_CONFIG_DIR", dir.path());
        set_key("MSWEA_MODEL_NAME", "openai/gpt-4o").unwrap();
        let text = std::fs::read_to_string(global_config_file()).unwrap();
        assert!(text.contains("MSWEA_MODEL_NAME=openai/gpt-4o"));
        unset_key("MSWEA_MODEL_NAME").unwrap();
        let text = std::fs::read_to_string(global_config_file()).unwrap();
        assert!(!text.contains("MSWEA_MODEL_NAME"));
        std::env::remove_var("BASHCRAB_GLOBAL_CONFIG_DIR");
    }

    #[test]
    fn quotes_values_with_spaces() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        set_key_in_file(&path, "FOO", "a b").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("FOO=\"a b\""));
    }

    #[test]
    fn rejects_bad_keys() {
        assert!(validate_env_key("1BAD").is_err());
        assert!(validate_env_key("GOOD_KEY").is_ok());
    }
}
