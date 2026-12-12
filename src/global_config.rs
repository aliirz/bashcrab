//! Global config directory and `.env` helpers (mini-extra `config` parity).
//!
//! Default path: `dirs::config_dir()/bashcrab/.env`
//! Override with `BASHCRAB_GLOBAL_CONFIG_DIR` / `MSWEA_GLOBAL_CONFIG_DIR`.

use crate::error::{BashcrabError, Result};
use std::io::{IsTerminal, Write};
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
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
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
You can edit it manually or use the bashcrab-extra config set or bashcrab-extra config edit commands.\n\n\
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
    rewrite_env(path, key, Some(value))
}

pub fn unset_key_in_file(path: &Path, key: &str) -> Result<()> {
    rewrite_env(path, key, None)
}

fn rewrite_env(path: &Path, key: &str, value: Option<&str>) -> Result<()> {
    let original = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };
    let replacement = value.map(|v| format!("{key}='{}'\n", v.replace('\'', "\\'")));
    let mut found = false;
    let mut out = String::new();
    for line in original.split_inclusive('\n') {
        let candidate = line
            .trim_start()
            .strip_prefix("export ")
            .unwrap_or(line.trim_start());
        if candidate
            .split_once('=')
            .is_some_and(|(k, _)| k.trim() == key)
        {
            found = true;
            if let Some(text) = &replacement {
                out.push_str(text);
            }
        } else {
            out.push_str(line);
        }
    }
    if !found {
        if let Some(text) = replacement {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&text);
        }
    }
    atomic_write(path, out.as_bytes())
}

/// Mini's import-time banner precedes argument parsing, including --help.
pub fn print_startup() {
    let _ = ensure_global_config_dir();
    if std::env::var("MSWEA_SILENT_STARTUP")
        .unwrap_or_default()
        .is_empty()
        && std::env::var("BASHCRAB_SILENT_STARTUP")
            .unwrap_or_default()
            .is_empty()
    {
        println!("This is mini-swe-agent version {}.\nCheck the v2 migration guide at https://klieret.short.gy/mini-v2-migration\nLoading global config from '{}'", crate::MINI_VERSION, global_config_file().display());
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // NamedTempFile uses exclusive creation and mode 0600 on Unix. Keep it in
    // the destination directory so persistence is an atomic rename, including
    // when replacing an older, overly permissive config file.
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// Interactive / non-interactive first-run setup (marks `MSWEA_CONFIGURED=true`).
pub fn setup_interactive(_stdin_is_tty: bool) -> Result<()> {
    ensure_global_config_dir()?;
    // D260 — help/setup prints .env path.
    println!("{SETUP_HELP}");

    let default_model = std::env::var("MSWEA_MODEL_NAME")
        .or_else(|_| std::env::var("BASHCRAB_MODEL"))
        .or_else(|_| std::env::var("MSWEA_MODEL"))
        .unwrap_or_default();

    let model = prompt_line_with_default(
        "Enter your default model (e.g., anthropic/claude-opus-4-6-20260205): ",
        &default_model,
    )?;
    if !model.is_empty() {
        set_key("MSWEA_MODEL_NAME", &model)?;
    }

    // D081
    println!("{SETUP_ENV_KEYS_NOTE}");
    let key_name = prompt_line("Enter your API key name (e.g., ANTHROPIC_API_KEY): ")?;
    let mut key_value = None;
    if !key_name.is_empty() {
        validate_env_key(&key_name)?;
        let v = prompt_secret("Enter your API key value (e.g., sk-1234567890): ")?;
        if !v.is_empty() {
            set_key(&key_name, &v)?;
            key_value = Some(v);
        }
    }
    if key_value.is_none() {
        // Exact mini (D083).
        println!(
            "API key setup not completed. Totally fine if you have your keys as environment variables."
        );
    }

    set_key("MSWEA_CONFIGURED", "true")?;
    reload_global_dotenv()?;
    // D084, with the installed executable name.
    println!();
    println!("Config finished. If you want to revisit it, run bashcrab-extra config setup.");
    Ok(())
}

/// Run setup if `MSWEA_CONFIGURED` / `BASHCRAB_CONFIGURED` is unset.
pub fn configure_if_first_time() -> Result<()> {
    let _ = load_global_dotenv();
    if !std::env::var("MSWEA_CONFIGURED")
        .unwrap_or_default()
        .is_empty()
        || !std::env::var("BASHCRAB_CONFIGURED")
            .unwrap_or_default()
            .is_empty()
    {
        return Ok(());
    }
    println!("{}", crate::agent::STEP_RULE);
    setup_interactive(true)?;
    println!("{}", crate::agent::STEP_RULE);
    Ok(())
}

fn prompt_line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "EOFError").into());
    }
    Ok(line.trim().to_string())
}

/// Own the terminal change so every return path (including unwinding) restores it.
struct SecretTerminal {
    restore: bool,
    #[cfg(unix)]
    signals: Vec<(nix::sys::signal::Signal, nix::sys::signal::SigAction)>,
}

#[cfg(unix)]
static SECRET_INTERRUPTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn interrupt_secret_input(_: nix::libc::c_int) {
    // No I/O, allocation, or terminal manipulation in a signal handler.
    SECRET_INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

impl SecretTerminal {
    fn enter() -> std::io::Result<Self> {
        let mut guard = Self {
            restore: false,
            #[cfg(unix)]
            signals: Vec::new(),
        };
        // Install handlers before changing terminal state. Polling below lets us
        // restore in ordinary Rust code instead of inside a signal handler.
        #[cfg(unix)]
        {
            use nix::sys::signal::{sigaction, SaFlags, SigAction, SigHandler, SigSet, Signal};
            SECRET_INTERRUPTED.store(false, std::sync::atomic::Ordering::SeqCst);
            let action = SigAction::new(
                SigHandler::Handler(interrupt_secret_input),
                SaFlags::empty(),
                SigSet::empty(),
            );
            for signal in [
                Signal::SIGINT,
                Signal::SIGTERM,
                Signal::SIGHUP,
                Signal::SIGQUIT,
            ] {
                // SAFETY: the handler only stores an atomic flag. Retain the
                // exact previous disposition and restore it when the guard drops.
                let previous =
                    unsafe { sigaction(signal, &action) }.map_err(std::io::Error::from)?;
                guard.signals.push((signal, previous));
            }
        }
        guard.restore = !crossterm::terminal::is_raw_mode_enabled()?;
        crossterm::terminal::enable_raw_mode()?;
        Ok(guard)
    }

    fn restore(&mut self) -> std::io::Result<()> {
        if self.restore {
            crossterm::terminal::disable_raw_mode()?;
            self.restore = false;
        }
        Ok(())
    }
}

impl Drop for SecretTerminal {
    fn drop(&mut self) {
        let _ = self.restore();
        #[cfg(unix)]
        for (signal, previous) in self.signals.drain(..).rev() {
            // SAFETY: these are the unchanged dispositions returned by sigaction.
            let _ = unsafe { nix::sys::signal::sigaction(signal, &previous) };
        }
    }
}

fn prompt_secret(prompt: &str) -> Result<String> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

    // Check the actual input, including first-run callers that pass `true`
    // unconditionally. Never read /dev/tty when setup input is piped.
    if !std::io::stdin().is_terminal() {
        return prompt_line(prompt);
    }
    let mut terminal = SecretTerminal::enter()?;
    // Echo is already disabled before the user can see the prompt.
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut value = String::new();
    loop {
        #[cfg(unix)]
        if SECRET_INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "credential input interrupted",
            )
            .into());
        }
        if !event::poll(std::time::Duration::from_millis(50))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => break,
            KeyCode::Char('c' | 'z') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "credential input interrupted",
                )
                .into());
            }
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err(
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "EOFError").into(),
                );
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => value.clear(),
            KeyCode::Backspace => {
                value.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => value.push(c),
            _ => {}
        }
    }
    terminal.restore()?;
    println!();
    Ok(value.trim().to_string())
}

fn prompt_line_with_default(prompt: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        return prompt_line(prompt);
    }
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "EOFError").into());
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn setup_help_matches_mini_phrases() {
        assert!(SETUP_HELP.contains("To get started, we need to set up your global config file."));
        assert!(SETUP_HELP.contains("bashcrab-extra config set"));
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
        assert!(text.contains("MSWEA_MODEL_NAME='openai/gpt-4o'"));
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
        assert!(text.contains("FOO='a b'"));
    }

    #[test]
    fn rejects_bad_keys() {
        assert!(validate_env_key("1BAD").is_err());
        assert!(validate_env_key("GOOD_KEY").is_ok());
    }
}
