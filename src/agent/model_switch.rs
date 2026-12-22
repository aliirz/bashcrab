//! Safe construction of the model client for an in-session `/model` switch.
//!
//! A picker result is a model id, not a transport override. Reusing the launch
//! config would forward a custom gateway/base URL (and its credentials) to a
//! different endpoint. Every switch starts from a fresh provider configuration.

use crate::agent::ModelPicker;
use crate::config::AppConfig;
use crate::error::{BashcrabError, Result};
use crate::model::{build_model, Model};
use async_trait::async_trait;
use std::sync::Arc;

/// CLI-backed picker using the shared provider catalog/save implementation.
pub struct SharedModelPicker;

#[async_trait]
impl ModelPicker for SharedModelPicker {
    async fn pick_and_save(&self) -> anyhow::Result<Option<String>> {
        crate::model_picker::pick_and_save().await
    }
    async fn pick_for(&self, active: &str) -> anyhow::Result<Option<String>> {
        crate::model_picker::pick_for(Some(active)).await
    }
}

/// Build a fresh provider client for `selection`.
///
/// No `base_url`, API key, provider hint, nested model, or model kwargs are
/// inherited from the launch config. The default LiteLLM route honours the
/// standard OpenRouter environment variables (`OPENROUTER_API_BASE` and
/// `OPENROUTER_API_KEY`), so a previous custom gateway never receives the new
/// model id or its credentials.
pub fn build_selected_model(selection: &str) -> Result<Arc<dyn Model>> {
    let selection = selection.trim();
    if selection.is_empty() {
        return Err(BashcrabError::Config("empty model selection".into()));
    }
    // Unqualified models retain the historical OpenRouter default.
    let model_name = if crate::providers::Provider::from_model(selection).is_some() {
        selection.to_string()
    } else {
        format!("openrouter/{selection}")
    };

    let mut config = AppConfig::builtin_mini();

    config.model.model_class = Some("litellm".into());
    // Explicitly drop transport and routing overrides from any sources.
    config.model.base_url = None;
    config.model.api_key = None;
    config.model.provider = None;
    config.model.model_kwargs.clear();
    crate::model_picker::apply_saved_effort(&model_name, &mut config.model.model_kwargs);
    config.model.model_name = Some(model_name);
    config.model.outputs = None;
    config.model.model_kwargs_list = None;
    config.model.sequence = None;
    config.model.litellm_model_registry = None;
    config.model.litellm_model_name_override = None;

    build_model(config.to_model_build_opts())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_selection_preserves_route_and_billing() {
        for name in ["chatgpt/demo", "openai/gpt-4o", "openrouter/openai/gpt-4o"] {
            let model = build_selected_model(name).unwrap();
            assert_eq!(model.get_template_vars()["model_name"], name);
            assert_eq!(model.is_chatgpt_plan(), name.starts_with("chatgpt/"));
        }
    }

    #[test]
    fn rejects_empty_selection() {
        assert!(build_selected_model("   ").is_err());
    }

    #[test]
    fn switch_uses_fresh_openrouter_transport_and_canonical_name() {
        let model = build_selected_model("openrouter/anthropic/claude-sonnet-4.5").unwrap();
        let info = model.serialize_info();
        assert_eq!(
            info["model"]["model_name"],
            "openrouter/anthropic/claude-sonnet-4.5"
        );
        assert!(info["model"]["base_url"].is_null());
        assert!(info["model"]["api_key"].is_null());
        assert!(model
            .get_template_vars()
            .get("model_name")
            .and_then(|v| v.as_str())
            .unwrap()
            .starts_with("openrouter/"));

        let bare = build_selected_model("anthropic/claude-sonnet-4.5").unwrap();
        assert_eq!(
            bare.get_template_vars()["model_name"],
            "openrouter/anthropic/claude-sonnet-4.5"
        );
    }
}
