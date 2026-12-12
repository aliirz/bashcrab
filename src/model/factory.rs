//! Model class registry / factory (mini `models/__init__.py`, G11/G32/G33).

use crate::error::{BashcrabError, Result};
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
    pub fn parse(class: Option<&str>) -> std::result::Result<Self, String> {
        match class.map(str::trim).filter(|s| !s.is_empty()) {
            // Mini defaults empty model_class to Litellm; bashcrab defaults to OpenRouter
            // (OpenAI-compatible HTTP) which is the established default for this crate.
            None | Some("openrouter") | Some("OpenRouterModel") => Ok(Self::OpenRouter),
            Some("openrouter_textbased") | Some("OpenRouterTextbasedModel") => {
                Ok(Self::OpenRouterTextbased)
            }
            Some("openrouter_response") | Some("OpenRouterResponseModel") => {
                Ok(Self::OpenRouterResponse)
            }
            Some("litellm") | Some("LitellmModel") => Ok(Self::Litellm),
            Some("litellm_textbased") | Some("LitellmTextbasedModel") => Ok(Self::LitellmTextbased),
            Some("litellm_response") | Some("LitellmResponseModel") => Ok(Self::LitellmResponse),
            Some("portkey") | Some("PortkeyModel") => Ok(Self::Portkey),
            Some("portkey_response") | Some("PortkeyResponseAPIModel") => Ok(Self::PortkeyResponse),
            Some("requesty") | Some("RequestyModel") => Ok(Self::Requesty),
            Some("deterministic") | Some("DeterministicModel") => Ok(Self::Deterministic),
            Some("roulette")
            | Some("RouletteModel")
            | Some("minisweagent.models.extra.roulette.RouletteModel") => Ok(Self::Roulette),
            Some("interleaving")
            | Some("InterleavingModel")
            | Some("minisweagent.models.extra.roulette.InterleavingModel") => {
                Ok(Self::Interleaving)
            }
            Some(other) => Err(format!(
                "Unknown model class: {other} (available: openrouter, openrouter_textbased, \
                 openrouter_response, litellm, litellm_textbased, litellm_response, portkey, \
                 portkey_response, requesty, deterministic, roulette, interleaving)"
            )),
        }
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
        cfg
    }
}

/// Build a [`Model`] from class + options.
pub fn build_model(opts: ModelBuildOpts) -> Result<Arc<dyn Model>> {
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
    fn rejects_unknown() {
        assert!(ModelClass::parse(Some("nope")).is_err());
    }
}
