//! LiteLLM-compatible local model registry for cost tracking.
//!
//! Mirrors mini's `LITELLM_MODEL_REGISTRY_PATH` / `litellm_model_registry`: a JSON
//! object of model id → `{ input_cost_per_token, output_cost_per_token, ... }`.
//! Used when liter-llm's embedded catalog has no row for a model.

use liter_llm::cost::exact_model_info;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, RwLock};

static REGISTRY: LazyLock<RwLock<HashMap<String, (f64, f64)>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Provider declared by a registered model's `litellm_provider` field.
///
/// mini's `register_model` folds these entries into litellm's per-provider
/// model sets, which is what lets a registered bare model name participate in
/// provider inference. Keep the declaration beside the prices for the same
/// reason; it is not used for cost lookup.
static REGISTRY_PROVIDERS: LazyLock<RwLock<HashMap<String, String>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Load / merge a litellm-style model registry JSON file into the process map.
pub fn register_model_registry_file(path: &Path) -> Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        format!(
            "failed to read litellm_model_registry {}: {e}",
            path.display()
        )
    })?;
    register_model_registry_json(&text)
}

/// Parse litellm `register_model` JSON and merge into the process registry.
pub fn register_model_registry_json(text: &str) -> Result<usize, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| format!("invalid litellm_model_registry JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "litellm_model_registry must be a JSON object".to_string())?;
    let mut n = 0usize;
    let mut guard = REGISTRY
        .write()
        .map_err(|_| "litellm_model_registry lock poisoned".to_string())?;
    let mut providers = REGISTRY_PROVIDERS
        .write()
        .map_err(|_| "litellm_model_registry provider lock poisoned".to_string())?;
    for (name, meta) in obj {
        if let Some(provider) = meta.get("litellm_provider").and_then(|v| v.as_str()) {
            if !provider.is_empty() {
                providers.insert(name.clone(), provider.to_string());
            }
        }
        let inp = meta
            .get("input_cost_per_token")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                meta.get("input_cost_per_token_above_128k_tokens")
                    .and_then(|v| v.as_f64())
            });
        let out = meta
            .get("output_cost_per_token")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                meta.get("output_cost_per_token_above_128k_tokens")
                    .and_then(|v| v.as_f64())
            });
        if let (Some(i), Some(o)) = (inp, out) {
            guard.insert(name.clone(), (i, o));
            n += 1;
        }
    }
    Ok(n)
}

/// The `litellm_provider` a registry entry declares, if any.
pub fn registered_provider(model: &str) -> Option<String> {
    let guard = REGISTRY_PROVIDERS.read().ok()?;
    guard.get(model).cloned()
}

/// The provider a registered bare model declares, matching mini's
/// `register_model` -> `add_known_models` inference path.
pub fn registered_bare_provider(model: &str) -> Option<String> {
    if model.contains('/') {
        return None;
    }
    registered_provider(model)
}

/// Providers whose litellm model sets participate in bare-name inference.
/// Kept beside the registry because both a registered `litellm_provider` and
/// the embedded catalog route through the same mini/litellm check.
pub fn litellm_provider_infers_bare(provider: &str) -> bool {
    matches!(
        provider,
        "openai"
            | "text-completion-openai"
            | "anthropic"
            | "anthropic_text"
            | "cohere"
            | "cohere_chat"
            | "replicate"
            | "openrouter"
            | "maritalk"
            | "vertex_ai"
            | "ai21"
            | "ai21_chat"
            | "aleph_alpha"
            | "baseten"
            | "nlp_cloud"
            | "petals"
            | "bedrock"
            | "bedrock_converse"
            | "watsonx"
            | "empower"
            | "gradient_ai"
    )
}

/// Catalog provider ids whose exact model rows mini/litellm can infer from a
/// bare model name, mapped to litellm's routing provider key.
const BARE_INFERENCE_CATALOG_PROVIDERS: &[(&str, &str)] = &[
    ("openai", "openai"),
    ("anthropic", "anthropic"),
    ("google", "vertex_ai"),
    ("google-vertex", "vertex_ai"),
    ("cohere", "cohere"),
    ("amazon-bedrock", "bedrock"),
    ("watsonx", "watsonx"),
];

/// The litellm provider litellm would infer for an exact catalog model id.
/// Unlike a family-prefix guess, this only accepts a full `provider/model`
/// catalog key, so a mistyped name never reaches an unrelated endpoint.
pub fn catalog_bare_provider(model: &str) -> Option<String> {
    if model.contains('/') {
        return None;
    }
    BARE_INFERENCE_CATALOG_PROVIDERS
        .iter()
        .find_map(|(catalog_provider, provider)| {
            if !litellm_provider_infers_bare(provider) {
                return None;
            }
            exact_model_info(&format!("{catalog_provider}/{model}")).map(|_| (*provider).to_owned())
        })
}

/// Lookup `(input_per_token, output_per_token)` in the registered litellm price table.
///
/// Matches `litellm.utils.register_model` / `completion_cost` key resolution:
/// exact id, then the id with its provider prefix stripped. A bare name matches
/// a single `provider/name` row. Substring matches are not used — `gpt-4` must
/// not bill as `gpt-4o-mini`.
pub fn lookup_registry_prices(model: &str) -> Option<(f64, f64)> {
    let guard = REGISTRY.read().ok()?;
    if let Some(p) = guard.get(model) {
        return Some(*p);
    }
    if let Some((_, bare)) = model.rsplit_once('/') {
        if let Some(p) = guard.get(bare) {
            return Some(*p);
        }
        let mut found: Option<(f64, f64)> = None;
        for (k, v) in guard.iter() {
            if k.rsplit_once('/').is_some_and(|(_, name)| name == bare) && k != model {
                if found.is_some() {
                    return None;
                }
                found = Some(*v);
            }
        }
        return found;
    }
    let mut found: Option<(f64, f64)> = None;
    for (k, v) in guard.iter() {
        if k.rsplit_once('/').is_some_and(|(_, name)| name == model) {
            if found.is_some() {
                return None;
            }
            found = Some(*v);
        }
    }
    found
}

/// `litellm.cost_calculator.completion_cost` against the registered price table.
///
/// `prompt_tokens * input_cost_per_token + completion_tokens * output_cost_per_token`.
/// `None` when the model is not in the table (mini then raises if cost tracking
/// is not `ignore_errors`).
pub fn price_table_cost(model: &str, prompt_tokens: u64, completion_tokens: u64) -> Option<f64> {
    let (input, output) = lookup_registry_prices(model)?;
    Some(prompt_tokens as f64 * input + completion_tokens as f64 * output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn loads_litellm_style_registry() {
        let mut f = NamedTempFile::new().unwrap();
        write!(
            f,
            r#"{{"my/local-model": {{"input_cost_per_token": 1e-6, "output_cost_per_token": 2e-6}}}}"#
        )
        .unwrap();
        let n = register_model_registry_file(f.path()).unwrap();
        assert_eq!(n, 1);
        let (i, o) = lookup_registry_prices("my/local-model").unwrap();
        assert!((i - 1e-6).abs() < 1e-12);
        assert!((o - 2e-6).abs() < 1e-12);
        let cost = price_table_cost("my/local-model", 1_000, 500).unwrap();
        let expected = 1_000.0 * 1e-6 + 500.0 * 2e-6;
        assert!((cost - expected).abs() < 1e-12);
    }

    #[test]
    fn d286_registered_bare_provider_is_available_for_inference() {
        register_model_registry_json(
            r#"{"d286-registry-provider":{"litellm_provider":"openai","input_cost_per_token":1e-6,"output_cost_per_token":2e-6}}"#,
        )
        .unwrap();
        assert_eq!(
            registered_provider("d286-registry-provider").as_deref(),
            Some("openai")
        );
        assert_eq!(
            registered_bare_provider("d286-registry-provider").as_deref(),
            Some("openai")
        );
        assert!(registered_bare_provider("openai/d286-registry-provider").is_none());
    }

    #[test]
    fn d286_catalog_bare_provider_requires_an_exact_row() {
        assert_eq!(catalog_bare_provider("gpt-4o").as_deref(), Some("openai"));
        assert!(catalog_bare_provider("gpt-unknownfixture").is_none());
        assert!(catalog_bare_provider("claude-unknownfixture").is_none());
        assert!(catalog_bare_provider("o3-not-a-model").is_none());
        assert!(catalog_bare_provider("deepseek-chat").is_none());
        assert!(catalog_bare_provider("gemini-unknownfixture").is_none());
        assert!(catalog_bare_provider("command-unknownfixture").is_none());
    }

    #[test]
    fn d385_price_table_does_not_substring_match() {
        register_model_registry_json(
            r#"{"openai/gpt-4o-mini":{"input_cost_per_token":1.5e-7,"output_cost_per_token":6e-7}}"#,
        )
        .unwrap();
        assert!(lookup_registry_prices("gpt-4").is_none());
        assert!(lookup_registry_prices("gpt-4o").is_none());
        assert!(price_table_cost("totally-unknown-xyz", 10, 10).is_none());
        let (i, o) = lookup_registry_prices("gpt-4o-mini").unwrap();
        assert!((i - 1.5e-7).abs() < 1e-15);
        assert!((o - 6e-7).abs() < 1e-15);
    }
}
