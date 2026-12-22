//! Provider capability parsing and per-model picker preferences.
use crate::{global_config, providers::Provider};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

const LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Effort {
    pub levels: Vec<&'static str>,
    pub default: Option<&'static str>,
}

impl Effort {
    pub fn parse(provider: Provider, entry: &Value) -> Self {
        let reasoning = &entry["reasoning"];
        let mandatory = reasoning["mandatory"] == true;
        let choices = match provider {
            Provider::Openrouter => reasoning.get("supported_efforts"),
            Provider::Chatgpt => entry.get("supported_reasoning_levels"),
            Provider::Openai => entry
                .get("supported_reasoning_levels")
                .or_else(|| entry.get("supported_reasoning_efforts")),
        };
        let allows = |level: &&str| {
            if mandatory && *level == "none" {
                return false;
            }
            match choices {
                Some(Value::Array(values)) => values
                    .iter()
                    .any(|v| v.get("effort").unwrap_or(v) == *level),
                Some(Value::Null) if provider == Provider::Openrouter => true,
                None if provider == Provider::Openai => {
                    api_levels(entry["id"].as_str().unwrap_or("")).contains(level)
                }
                _ => false,
            }
        };
        let levels: Vec<_> = LEVELS.iter().copied().filter(allows).collect();
        let default = levels
            .iter()
            .copied()
            .find(|v| reasoning["default_effort"] == *v || entry["default_reasoning_level"] == *v);
        Self { levels, default }
    }
    pub fn cycle(&self, current: Option<&str>, forward: bool) -> Option<&'static str> {
        let n = self.levels.len() + 1;
        let index = self
            .levels
            .iter()
            .position(|v| Some(*v) == current)
            .map_or(0, |i| i + 1);
        let next = (index + if forward { 1 } else { n - 1 }) % n;
        next.checked_sub(1).map(|i| self.levels[i])
    }
}

// The OpenAI API's /models generally returns IDs only. Keep a conservative
// Chat Completions subset for recognized families. Unknown IDs stay automatic.
fn api_levels(id: &str) -> &'static [&'static str] {
    let family = |name: &str| {
        id == name
            || id
                .strip_prefix(name)
                .is_some_and(|tail| tail.starts_with("-20"))
    };
    if ["o1", "o3", "o3-mini", "o4-mini"].iter().any(|m| family(m)) {
        return &["low", "medium", "high"];
    }
    if ["gpt-5", "gpt-5-mini", "gpt-5-nano"]
        .iter()
        .any(|m| family(m))
    {
        return &["minimal", "low", "medium", "high"];
    }
    if family("gpt-5.1") {
        return &["none", "low", "medium", "high"];
    }
    if [
        "gpt-5.2",
        "gpt-5.4",
        "gpt-5.4-mini",
        "gpt-5.4-nano",
        "gpt-5.5",
    ]
    .iter()
    .any(|m| family(m))
    {
        return &["none", "low", "medium", "high", "xhigh"];
    }
    if id.starts_with("gpt-6")
        && ["-astra", "-sol", "-luna", "-terra"]
            .iter()
            .any(|suffix| id.ends_with(suffix))
    {
        return &["low", "medium", "high", "xhigh"];
    }
    &[]
}

type Preferences = BTreeMap<String, String>;
pub(super) fn read() -> Result<Preferences> {
    let path = global_config::global_config_dir().join("reasoning-efforts.json");
    match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).with_context(|| format!("Invalid {}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Preferences::new()),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn save(model: &str, effort: Option<&str>) -> Result<()> {
    let mut prefs = read()?;
    if prefs.get(model).map(String::as_str) == effort {
        return Ok(());
    }
    match effort {
        Some(value) => {
            prefs.insert(model.into(), value.into());
        }
        None => {
            prefs.remove(model);
        }
    }
    let path = global_config::ensure_global_config_dir()?.join("reasoning-efforts.json");
    global_config::atomic_write(&path, &serde_json::to_vec_pretty(&prefs)?)?;
    Ok(())
}
pub fn saved_effort(model: &str) -> Option<&'static str> {
    let prefs = read().ok()?;
    let saved = prefs.get(model)?;
    LEVELS.iter().copied().find(|level| level == saved)
}

pub fn apply_saved_effort(model: &str, kwargs: &mut HashMap<String, Value>) {
    if kwargs.contains_key("reasoning") || kwargs.contains_key("reasoning_effort") {
        return;
    }
    if let Some(level) = saved_effort(model) {
        apply(model, level, kwargs);
    }
}
fn apply(model: &str, level: &str, kwargs: &mut HashMap<String, Value>) {
    match Provider::from_model(model) {
        Some(Provider::Openrouter) => {
            kwargs.insert("reasoning".into(), json!({"effort":level}));
        }
        Some(Provider::Chatgpt | Provider::Openai) => {
            kwargs.insert("reasoning_effort".into(), json!(level));
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn router_respects_exact_options_and_mandatory_reasoning() {
        let model = json!({"reasoning":{"supported_efforts":["max","high","low","none"],"mandatory":true,"default_effort":"high"}});
        let e = Effort::parse(Provider::Openrouter, &model);
        assert_eq!(e.levels, ["low", "high", "max"]);
        assert_eq!(e.default, Some("high"));
        assert_eq!(e.cycle(None, true), Some("low"));
        assert_eq!(e.cycle(None, false), Some("max"));
        assert_eq!(e.cycle(Some("max"), true), None);
        let any = Effort::parse(
            Provider::Openrouter,
            &json!({"reasoning":{"supported_efforts":null}}),
        );
        assert_eq!(any.levels, LEVELS);
        let absent = Effort::parse(
            Provider::Openrouter,
            &json!({"supported_parameters":["reasoning"]}),
        );
        assert!(absent.levels.is_empty());
    }
    #[test]
    fn account_levels_and_api_models_are_independent() {
        let plan = Effort::parse(
            Provider::Chatgpt,
            &json!({
            "supported_reasoning_levels":[{"effort":"medium"},{"effort":"persistent"},{"effort":"ultra"},{"effort":"max"}],
            "default_reasoning_level":"medium"}),
        );
        assert_eq!(plan.levels, ["medium", "max"]);
        assert_eq!(plan.default, Some("medium"));
        assert!(Effort::parse(Provider::Openai, &json!({"id":"gpt-4o"}))
            .levels
            .is_empty());
        assert_eq!(
            Effort::parse(Provider::Openai, &json!({"id":"o3-mini"})).levels,
            ["low", "medium", "high"]
        );
        assert_eq!(
            Effort::parse(
                Provider::Openai,
                &json!({"id":"o3-mini","supported_reasoning_efforts":["low"]})
            )
            .levels,
            ["low"]
        );
    }
    #[test]
    fn translates_effort_for_each_transport() {
        for name in ["chatgpt/demo", "openai/demo", "openrouter/openai/demo"] {
            let mut kwargs = HashMap::new();
            apply(name, "high", &mut kwargs);
            if name.starts_with("openrouter/") {
                assert_eq!(kwargs["reasoning"], json!({"effort":"high"}));
            } else {
                assert_eq!(kwargs["reasoning_effort"], "high");
            }
            assert_eq!(kwargs.len(), 1);
        }
    }
}
