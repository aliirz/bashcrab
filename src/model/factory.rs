//! Model class registry / factory (mini `models/__init__.py`, G11/G32/G33).

use crate::error::{BashcrabError, Result};
use crate::model::litellm::{LitellmConfig, LitellmModel};
use crate::model::openrouter::{
    default_base_url_for, ActionMode, ApiStyle, CostTracking, OpenRouterConfig, OpenRouterModel,
    ProviderKind,
};
use crate::model::roulette::{InterleavingModel, RouletteModel};
use crate::model::test_models::DeterministicModel;
use crate::model::Model;
use crate::model::{default_format_error_template, default_toolcall_format_error_template};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Known `model_class` shortcuts matching mini's `_MODEL_CLASS_MAPPING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelClass {
    OpenRouter,
    OpenRouterTextbased,
    OpenRouterResponse,
    Litellm,
    LitellmTextbased,
    LitellmResponse,
    Portkey,
    PortkeyResponse,
    Requesty,
    Deterministic,
    Roulette,
    Interleaving,
}

impl ModelClass {
    /// Mini `_MODEL_CLASS_MAPPING` shortcuts → mini import paths.
    const MAPPING: &'static [(&'static str, &'static str)] = &[
        ("litellm", "minisweagent.models.litellm_model.LitellmModel"),
        (
            "litellm_textbased",
            "minisweagent.models.litellm_textbased_model.LitellmTextbasedModel",
        ),
        (
            "litellm_response",
            "minisweagent.models.litellm_response_model.LitellmResponseModel",
        ),
        (
            "openrouter",
            "minisweagent.models.openrouter_model.OpenRouterModel",
        ),
        (
            "openrouter_textbased",
            "minisweagent.models.openrouter_textbased_model.OpenRouterTextbasedModel",
        ),
        (
            "openrouter_response",
            "minisweagent.models.openrouter_response_model.OpenRouterResponseModel",
        ),
        ("portkey", "minisweagent.models.portkey_model.PortkeyModel"),
        (
            "portkey_response",
            "minisweagent.models.portkey_response_model.PortkeyResponseAPIModel",
        ),
        (
            "requesty",
            "minisweagent.models.requesty_model.RequestyModel",
        ),
        (
            "deterministic",
            "minisweagent.models.test_models.DeterministicModel",
        ),
    ];

    /// Mini `get_model_class` error text, including the shortcut mapping.
    fn unknown(class: &str, full_path: &str) -> String {
        let available: Vec<String> = Self::MAPPING
            .iter()
            .map(|(k, v)| format!("'{k}': '{v}'"))
            .collect();
        format!(
            "Unknown model class: {class} (resolved to {full_path}, available: {{{}}})",
            available.join(", ")
        )
    }

    pub fn parse(class: Option<&str>) -> std::result::Result<Self, String> {
        let Some(raw) = class.map(str::trim).filter(|s| !s.is_empty()) else {
            // D269: mini defaults empty model_class to litellm (liter-llm in bashcrab).
            return Ok(Self::Litellm);
        };
        // Mini: `_MODEL_CLASS_MAPPING.get(model_class, model_class)`, then the
        // class name is the last dotted segment of the resolved path.
        let full_path = Self::MAPPING
            .iter()
            .find(|(k, _)| *k == raw)
            .map(|(_, v)| *v)
            .unwrap_or(raw);
        let leaf = full_path.rsplit('.').next().unwrap_or(full_path);
        let parsed = match full_path {
            "minisweagent.models.litellm_model.LitellmModel" => Self::Litellm,
            "minisweagent.models.litellm_textbased_model.LitellmTextbasedModel" => {
                Self::LitellmTextbased
            }
            "minisweagent.models.litellm_response_model.LitellmResponseModel" => {
                Self::LitellmResponse
            }
            "minisweagent.models.openrouter_model.OpenRouterModel" => Self::OpenRouter,
            "minisweagent.models.openrouter_textbased_model.OpenRouterTextbasedModel" => {
                Self::OpenRouterTextbased
            }
            "minisweagent.models.openrouter_response_model.OpenRouterResponseModel" => {
                Self::OpenRouterResponse
            }
            "minisweagent.models.portkey_model.PortkeyModel" => Self::Portkey,
            "minisweagent.models.portkey_response_model.PortkeyResponseAPIModel" => {
                Self::PortkeyResponse
            }
            "minisweagent.models.requesty_model.RequestyModel" => Self::Requesty,
            "minisweagent.models.test_models.DeterministicModel" => Self::Deterministic,
            "minisweagent.models.extra.roulette.RouletteModel" => Self::Roulette,
            "minisweagent.models.extra.roulette.InterleavingModel" => Self::Interleaving,
            _ => match leaf {
                "LitellmModel" => Self::Litellm,
                "LitellmTextbasedModel" => Self::LitellmTextbased,
                "LitellmResponseModel" => Self::LitellmResponse,
                "OpenRouterModel" => Self::OpenRouter,
                "OpenRouterTextbasedModel" => Self::OpenRouterTextbased,
                "OpenRouterResponseModel" => Self::OpenRouterResponse,
                "PortkeyModel" => Self::Portkey,
                "PortkeyResponseAPIModel" => Self::PortkeyResponse,
                "RequestyModel" => Self::Requesty,
                "DeterministicModel" => Self::Deterministic,
                "RouletteModel" => Self::Roulette,
                "InterleavingModel" => Self::Interleaving,
                _ => return Err(Self::unknown(raw, full_path)),
            },
        };
        Ok(parsed)
    }

    pub fn action_mode(self) -> ActionMode {
        match self {
            Self::OpenRouterTextbased | Self::LitellmTextbased | Self::Deterministic => {
                ActionMode::TextBased
            }
            _ => ActionMode::ToolCalling,
        }
    }

    pub fn api_style(self) -> ApiStyle {
        match self {
            Self::OpenRouterResponse | Self::LitellmResponse | Self::PortkeyResponse => {
                ApiStyle::Responses
            }
            _ => ApiStyle::ChatCompletions,
        }
    }

    pub fn provider(self) -> ProviderKind {
        match self {
            Self::Portkey | Self::PortkeyResponse => ProviderKind::Portkey,
            Self::Requesty => ProviderKind::Requesty,
            Self::Litellm | Self::LitellmTextbased | Self::LitellmResponse => ProviderKind::Generic,
            _ => ProviderKind::OpenRouter,
        }
    }
}

/// Shared fields used to build HTTP model configs from app config.
#[derive(Debug, Clone, Default)]
pub struct ModelBuildOpts {
    pub model_name: Option<String>,
    pub model_class: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model_kwargs: HashMap<String, Value>,
    pub action_regex: Option<String>,
    pub format_error_template: Option<String>,
    pub observation_template: Option<String>,
    pub cost_tracking: Option<String>,
    pub max_retries: Option<u32>,
    pub timeout_secs: Option<u64>,
    pub set_cache_control: Option<String>,
    pub multimodal_regex: Option<String>,
    pub portkey_provider: Option<String>,
    /// For deterministic / roulette / interleaving.
    pub outputs: Option<Vec<Value>>,
    pub nested_models: Option<Vec<HashMap<String, Value>>>,
    pub interleaving_sequence: Option<Vec<usize>>,
    /// LiteLLM-compatible cost registry path (`LITELLM_MODEL_REGISTRY_PATH`).
    pub litellm_model_registry: Option<String>,
    /// Cost-lookup model id override (Portkey / alias mismatch).
    pub litellm_model_name_override: Option<String>,
}

impl ModelBuildOpts {
    pub fn to_openrouter_config(&self, class: ModelClass) -> OpenRouterConfig {
        let action_mode = class.action_mode();
        let format_error_template =
            self.format_error_template
                .clone()
                .unwrap_or_else(|| match action_mode {
                    ActionMode::TextBased => default_format_error_template().to_string(),
                    ActionMode::ToolCalling => default_toolcall_format_error_template().to_string(),
                });
        let provider = class.provider();
        let mut cfg = OpenRouterConfig {
            action_mode,
            api_style: class.api_style(),
            provider,
            format_error_template,
            base_url: self
                .base_url
                .clone()
                .unwrap_or_else(|| default_base_url_for(provider).to_string()),
            portkey_provider: self.portkey_provider.clone(),
            ..OpenRouterConfig::default()
        };
        // Preserve OpenRouter default base when class is openrouter* and no override.
        if self.base_url.is_none() && matches!(provider, ProviderKind::OpenRouter) {
            cfg.base_url = default_base_url_for(ProviderKind::OpenRouter).to_string();
        }
        if let Some(name) = &self.model_name {
            cfg.model_name = name.clone();
        }
        // G32: provider-prefix model names (anthropic/, openai/, gemini/, deepseek/,
        // hosted_vllm/) are passed through unchanged — routing is the proxy's job.
        cfg.api_key = self.api_key.clone();
        cfg.model_kwargs = self.model_kwargs.clone();
        // D278: promote api_base onto base_url when set.
        if let Some(Value::String(api_base)) = self.model_kwargs.get("api_base") {
            if !api_base.is_empty() {
                cfg.base_url = api_base.trim_end_matches('/').to_string();
            }
        }
        if let Some(r) = &self.action_regex {
            cfg.action_regex = r.clone();
        }
        if let Some(t) = &self.observation_template {
            cfg.observation_template = t.clone();
        }
        if let Some(c) = &self.cost_tracking {
            cfg.cost_tracking = match c.as_str() {
                "ignore_errors" => CostTracking::IgnoreErrors,
                _ => CostTracking::Default,
            };
        }
        if let Some(n) = self.max_retries {
            cfg.max_retries = n;
        }
        if let Some(t) = self.timeout_secs {
            cfg.timeout_secs = t;
        }
        if let Some(c) = &self.set_cache_control {
            cfg.set_cache_control = if c == "null" || c.is_empty() {
                None
            } else {
                Some(c.clone())
            };
        }
        if let Some(m) = &self.multimodal_regex {
            cfg.multimodal_regex = m.clone();
        }
        if let Some(r) = &self.litellm_model_registry {
            cfg.litellm_model_registry = Some(std::path::PathBuf::from(r));
        }
        if let Some(o) = &self.litellm_model_name_override {
            cfg.litellm_model_name_override = o.clone();
        }
        cfg
    }

    /// Build a liter-llm [`LitellmConfig`] for `litellm*` model classes.
    pub fn to_litellm_config(&self, class: ModelClass) -> LitellmConfig {
        let action_mode = class.action_mode();
        let format_error_template = self.format_error_template.clone().unwrap_or_else(|| match action_mode {
            ActionMode::TextBased => "Please always provide EXACTLY ONE action in triple backticks, found {{actions|length}} actions.".into(),
            ActionMode::ToolCalling => "{{ error }}".into(),
        });
        let mut cfg = LitellmConfig {
            action_mode,
            api_style: class.api_style(),
            format_error_template,
            // No default base_url — liter-llm routes by provider prefix unless the
            // user points at a LiteLLM / OpenAI-compatible proxy.
            base_url: self.base_url.clone().filter(|u| !u.is_empty()),
            ..LitellmConfig::default()
        };
        if let Some(name) = &self.model_name {
            cfg.model_name = name.clone();
        }
        cfg.api_key = self.api_key.clone();
        cfg.model_kwargs = self.model_kwargs.clone();
        // D278: promote api_base onto base_url when set (litellm kwargs).
        if cfg.base_url.as_ref().map(|s| s.is_empty()).unwrap_or(true) {
            if let Some(Value::String(api_base)) = self.model_kwargs.get("api_base") {
                if !api_base.is_empty() {
                    cfg.base_url = Some(api_base.trim_end_matches('/').to_string());
                }
            }
        }
        if let Some(r) = &self.action_regex {
            cfg.action_regex = r.clone();
        }
        if let Some(t) = &self.observation_template {
            cfg.observation_template = t.clone();
        }
        if let Some(c) = &self.cost_tracking {
            cfg.cost_tracking = match c.as_str() {
                "ignore_errors" => CostTracking::IgnoreErrors,
                _ => CostTracking::Default,
            };
        }
        if let Some(n) = self.max_retries {
            cfg.max_retries = n;
        }
        if let Some(t) = self.timeout_secs {
            cfg.timeout_secs = t;
        }
        if let Some(c) = &self.set_cache_control {
            cfg.set_cache_control = if c == "null" || c.is_empty() {
                None
            } else {
                Some(c.clone())
            };
        }
        if let Some(m) = &self.multimodal_regex {
            cfg.multimodal_regex = m.clone();
        }
        if let Some(r) = &self.litellm_model_registry {
            cfg.litellm_model_registry = Some(std::path::PathBuf::from(r));
        }
        if let Some(o) = &self.litellm_model_name_override {
            cfg.litellm_model_name_override = o.clone();
        }
        cfg
    }
}

/// Build a [`Model`] from class + options.
pub fn build_model(opts: ModelBuildOpts) -> Result<Arc<dyn Model>> {
    if let Some(slug) = opts
        .model_name
        .as_deref()
        .and_then(|s| s.strip_prefix("chatgpt/"))
    {
        return Ok(Arc::new(super::chatgpt::ChatGpt::new(slug, &opts)?));
    }
    // Mini: an explicit class always wins; the model name never changes it.
    // `openrouter/<model>` under the default LitellmModel routes through
    // litellm's OpenRouter provider (prefix stripped there), not the native client.
    let class = ModelClass::parse(opts.model_class.as_deref()).map_err(BashcrabError::Config)?;
    match class {
        ModelClass::Deterministic => {
            let outputs = opts.outputs.clone().unwrap_or_default();
            Ok(Arc::new(DeterministicModel::new(outputs)) as Arc<dyn Model>)
        }
        ModelClass::Roulette => {
            let nested = opts.nested_models.clone().unwrap_or_default();
            let models = build_nested(nested)?;
            Ok(Arc::new(RouletteModel::new(models)) as Arc<dyn Model>)
        }
        ModelClass::Interleaving => {
            let nested = opts.nested_models.clone().unwrap_or_default();
            let models = build_nested(nested)?;
            Ok(Arc::new(InterleavingModel::new(
                models,
                opts.interleaving_sequence.clone(),
            )) as Arc<dyn Model>)
        }
        ModelClass::Litellm | ModelClass::LitellmTextbased | ModelClass::LitellmResponse => {
            let cfg = opts.to_litellm_config(class);
            let model = LitellmModel::from_config(cfg, opts.timeout_secs.is_none())?;
            Ok(Arc::new(model) as Arc<dyn Model>)
        }
        _ => {
            let cfg = opts.to_openrouter_config(class);
            let model = OpenRouterModel::new(cfg)?;
            Ok(Arc::new(model) as Arc<dyn Model>)
        }
    }
}

fn build_nested(specs: Vec<HashMap<String, Value>>) -> Result<Vec<Arc<dyn Model>>> {
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let mut nested = ModelBuildOpts::default();
        if let Some(Value::String(n)) = spec.get("model_name") {
            nested.model_name = Some(n.clone());
        }
        if let Some(Value::String(c)) = spec.get("model_class") {
            nested.model_class = Some(c.clone());
        }
        if let Some(Value::String(u)) = spec.get("base_url") {
            nested.base_url = Some(u.clone());
        }
        if let Some(Value::String(k)) = spec.get("api_key") {
            nested.api_key = Some(k.clone());
        }
        if let Some(Value::Object(kw)) = spec.get("model_kwargs") {
            nested.model_kwargs = kw.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        }
        if let Some(Value::String(c)) = spec.get("cost_tracking") {
            nested.cost_tracking = Some(c.clone());
        }
        out.push(build_model(nested)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_response_classes() {
        assert_eq!(
            ModelClass::parse(Some("openrouter_response")).unwrap(),
            ModelClass::OpenRouterResponse
        );
        assert_eq!(
            ModelClass::parse(Some("litellm_response"))
                .unwrap()
                .api_style(),
            ApiStyle::Responses
        );
        assert_eq!(
            ModelClass::parse(Some("portkey")).unwrap().provider(),
            ProviderKind::Portkey
        );
    }

    #[test]
    fn default_class_is_litellm() {
        assert_eq!(ModelClass::parse(None).unwrap(), ModelClass::Litellm);
        assert_eq!(ModelClass::parse(Some("")).unwrap(), ModelClass::Litellm);
    }

    #[test]
    fn explicit_class_is_not_overridden_by_model_name() {
        // D274: default/explicit litellm keeps litellm for openrouter/-prefixed ids.
        assert_eq!(ModelClass::parse(None).unwrap(), ModelClass::Litellm);
        assert_eq!(
            ModelClass::parse(Some("litellm")).unwrap(),
            ModelClass::Litellm
        );
        assert_eq!(
            ModelClass::parse(Some("minisweagent.models.litellm_model.LitellmModel")).unwrap(),
            ModelClass::Litellm
        );
        assert_eq!(
            ModelClass::parse(Some("openrouter_textbased")).unwrap(),
            ModelClass::OpenRouterTextbased
        );
    }

    #[test]
    fn unknown_model_class_matches_mini_error() {
        let err = ModelClass::parse(Some("nope")).unwrap_err();
        assert!(
            err.starts_with("Unknown model class: nope (resolved to nope, available: {"),
            "message: {err}"
        );
    }

    #[test]
    fn rejects_unknown() {
        let err = ModelClass::parse(Some("nope")).unwrap_err();
        assert!(err.contains("resolved to nope"));
        assert!(err.contains("available:"));
    }
}
