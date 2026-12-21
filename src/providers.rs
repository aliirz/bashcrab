//! Connections offered by the interactive CLI. A saved model selects a route.
//! Connecting or disconnecting another provider never changes that selection.
use crate::{chatgpt, global_config};
use anyhow::{bail, Context, Result};
use std::io::IsTerminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Provider {
    Openrouter,
    Chatgpt,
    Openai,
}
impl Provider {
    pub const ALL: [Self; 3] = [Self::Openrouter, Self::Chatgpt, Self::Openai];

    pub fn label(self) -> &'static str {
        match self {
            Self::Openrouter => "OpenRouter",
            Self::Chatgpt => "ChatGPT plan",
            Self::Openai => "OpenAI API (separate billing)",
        }
    }
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Openrouter => "openrouter",
            Self::Chatgpt => "chatgpt",
            Self::Openai => "openai",
        }
    }
    pub fn from_model(model: &str) -> Option<Self> {
        let (prefix, _) = model.split_once('/')?;
        Self::ALL.into_iter().find(|p| p.prefix() == prefix)
    }
    fn key(self) -> Option<&'static str> {
        match self {
            Self::Openrouter => Some("OPENROUTER_API_KEY"),
            Self::Openai => Some("OPENAI_API_KEY"),
            Self::Chatgpt => None,
        }
    }
    pub fn status(self) -> Result<&'static str> {
        let Some(key) = self.key() else {
            return chatgpt::status();
        };
        Ok(
            if std::env::var(key).is_ok_and(|v| !v.trim().is_empty()) || saved_key(key)?.is_some() {
                "key configured"
            } else {
                "no key"
            },
        )
    }
    pub async fn login(self) -> Result<()> {
        if self == Self::Chatgpt {
            return chatgpt::login().await;
        }
        self.ensure_key()?;
        eprintln!("{} key configured.", self.label());
        Ok(())
    }
    pub async fn logout(self) -> Result<()> {
        let Some(key) = self.key() else {
            return chatgpt::logout().await;
        };
        if saved_key(key)?.is_some() {
            global_config::unset_key(key)?;
            println!("Removed {key} from Bashcrab.");
        } else {
            println!("No saved {key} in Bashcrab.")
        }
        println!("An exported {key} will still apply. Revoke the key at the provider if needed.");
        Ok(())
    }
    pub(crate) fn ensure_key(self) -> Result<()> {
        let key = self
            .key()
            .context("ChatGPT requires browser authorization")?;
        if std::env::var(key).is_ok_and(|v| !v.trim().is_empty()) {
            return Ok(());
        }
        if let Some(saved) = saved_key(key)? {
            std::env::set_var(key, saved);
            return Ok(());
        }
        if !std::io::stdin().is_terminal() {
            bail!("{key} is not set and no interactive terminal is available")
        }
        let name = if self == Self::Openrouter {
            "OpenRouter"
        } else {
            "OpenAI"
        };
        let value = global_config::prompt_secret(&format!("Enter your {name} API key: "))?;
        let value = value.trim();
        if value.is_empty() || value.contains(char::is_whitespace) {
            bail!("Invalid {name} API key")
        }
        global_config::set_key(key, value)
            .with_context(|| format!("failed to save {name} API key"))?;
        std::env::set_var(key, value);
        Ok(())
    }
}
fn saved_key(wanted: &str) -> Result<Option<String>> {
    let path = global_config::global_config_file();
    if !path.exists() {
        return Ok(None);
    }
    for item in dotenvy::from_path_iter(&path)? {
        let (key, value) = item.map_err(|_| anyhow::anyhow!("Invalid global config entry"))?;
        if key == wanted && !value.trim().is_empty() {
            return Ok(Some(value));
        }
    }
    Ok(None)
}
