//! Real LiteLLM-class models wrapping [`liter_llm`] (mini `LitellmModel` /
//! `LitellmTextbasedModel` / `LitellmResponseModel`).
//!
//! OpenRouter* classes stay on [`super::openrouter::OpenRouterModel`]'s native HTTP
//! client. This module is the liter-llm-backed path for `litellm*` model classes:
//! provider-prefix routing (`anthropic/`, `openai/`, `gemini/`, `deepseek/`, …),
//! chat Completions + Responses, cost via `liter_llm::cost`, and liter-llm retries.

use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::anthropic_utils::reorder_anthropic_thinking_blocks;
use crate::model::cache_control::{auto_cache_control_for_model, set_cache_control};
use crate::model::cost_registry::{
    catalog_bare_provider, litellm_provider_infers_bare, price_table_cost,
    register_model_registry_file, registered_bare_provider,
};
use crate::model::format_chat_message;
use crate::model::global_stats::global_model_stats;
use crate::model::multimodal::expand_multimodal_content;
use crate::model::openrouter::{ActionMode, ApiStyle, CostTracking};
use crate::model::parse::{parse_actions, DEFAULT_ACTION_REGEX};
use crate::model::response_api::{
    bash_tool_response_api, finish_reason_from_responses_api, format_response_message,
    format_response_observation_messages, message_from_responses_body,
    parse_toolcall_actions_response, prepare_responses_input,
};
use crate::model::retry::{retry_model_request, retry_stop_after_attempt};
use crate::model::toolcall::{
    bash_tool, format_toolcall_observation_messages, parse_toolcall_actions, ToolCallRef,
};
use crate::model::transport::SharedTransport;
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra, Model};
use crate::template::strict_env;
use async_trait::async_trait;
use liter_llm::cost::{completion_cost, usage_cost};
use liter_llm::types::{
    ChatCompletionRequest, ChatCompletionResponse, ChatCompletionTool, CreateResponseRequest,
    FinishReason, ResponseObject, ResponseTool, Usage,
};
use liter_llm::{
    DefaultClient, LiterLlmError, LlmClientRaw, LlmConfig, LlmProviderConfig, ResponseClient,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::Mutex;
use tracing::{debug, warn};

/// Python `str(float)` so cost error messages match mini byte-for-byte.
fn py_float(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn cost_candidates(model: &str) -> impl Iterator<Item = &str> {
    std::iter::once(model).chain(model.strip_prefix("openrouter/"))
}

/// Config token prices, then the registered litellm price table, then the catalog.
///
/// OpenRouter-routed models are priced like litellm's `completion_cost`: the
/// catalog keys the underlying `provider/model`, so `openrouter/anthropic/…`
/// falls back to the `anthropic/…` row (D385).
fn resolve_usage_usd(
    config_input: Option<f64>,
    config_output: Option<f64>,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    catalog: impl Fn(&str) -> Option<f64>,
) -> Option<f64> {
    if let (Some(input), Some(output)) = (config_input, config_output) {
        return Some(prompt_tokens as f64 * input + completion_tokens as f64 * output);
    }
    for candidate in cost_candidates(model) {
        if let Some(cost) = price_table_cost(candidate, prompt_tokens, completion_tokens) {
            return Some(cost);
        }
    }
    for candidate in cost_candidates(model) {
        if let Some(cost) = catalog(candidate) {
            return Some(cost);
        }
    }
    // This legacy direct-provider alias is still priced by mini's LiteLLM
    // table (1.113.3), but absent from liter-llm 3.0.4's DeepSeek catalog.
    if model == "deepseek/deepseek-chat" {
        return Some(prompt_tokens as f64 * 2.8e-7 + completion_tokens as f64 * 4.2e-7);
    }
    None
}

fn default_observation() -> String {
    "{% if output.exception_info %}<exception>{{output.exception_info}}</exception>\n{% endif %}<returncode>{{output.returncode}}</returncode>\n<output>\n{{output.output}}</output>".into()
}

fn default_cost_tracking() -> CostTracking {
    match std::env::var("MSWEA_COST_TRACKING")
        .or_else(|_| std::env::var("BASHCRAB_COST_TRACKING"))
        .as_deref()
    {
        Ok("ignore_errors") => CostTracking::IgnoreErrors,
        _ => CostTracking::Default,
    }
}

/// Configuration for [`LitellmModel`] (and textbased / response variants).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LitellmConfig {
    pub model_name: String,
    /// When set, all requests go to this OpenAI-compatible host (LiteLLM proxy /
    /// mock). When `None`, liter-llm routes by provider prefix to native APIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model_kwargs: HashMap<String, Value>,
    #[serde(default = "default_action_regex")]
    pub action_regex: String,
    #[serde(default = "default_format_error")]
    pub format_error_template: String,
    #[serde(default = "default_observation")]
    pub observation_template: String,
    #[serde(default = "default_cost_tracking")]
    pub cost_tracking: CostTracking,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Test-only fast retry backoff; production uses mini's 4s floor.
    #[serde(skip)]
    pub test_initial_backoff_ms: Option<u64>,
    #[serde(default)]
    pub input_cost_per_token: Option<f64>,
    #[serde(default)]
    pub output_cost_per_token: Option<f64>,
    #[serde(default)]
    pub action_mode: ActionMode,
    #[serde(default)]
    pub set_cache_control: Option<String>,
    #[serde(default)]
    pub multimodal_regex: String,
    #[serde(default)]
    pub api_style: ApiStyle,
    /// Optional custom provider routes (mock servers / private gateways).
    #[serde(default, skip_serializing)]
    pub providers: Option<Vec<LlmProviderConfig>>,
    /// Path to a litellm-style model registry JSON (or `LITELLM_MODEL_REGISTRY_PATH`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub litellm_model_registry: Option<PathBuf>,
    /// Override model id used only for cost lookup (Portkey / alias mismatch).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub litellm_model_name_override: String,
}

fn default_action_regex() -> String {
    DEFAULT_ACTION_REGEX.trim_start_matches("(?s)").to_string()
}
fn default_format_error() -> String {
    "{{ error }}".into()
}
fn default_max_retries() -> u32 {
    10
}
fn default_timeout_secs() -> u64 {
    60
}

impl Default for LitellmConfig {
    fn default() -> Self {
        Self {
            model_name: "anthropic/claude-sonnet-4.5".into(),
            base_url: None,
            api_key: None,
            model_kwargs: HashMap::new(),
            action_regex: default_action_regex(),
            format_error_template: default_format_error(),
            observation_template: default_observation(),
            cost_tracking: default_cost_tracking(),
            max_retries: default_max_retries(),
            timeout_secs: default_timeout_secs(),
            test_initial_backoff_ms: None,
            input_cost_per_token: None,
            output_cost_per_token: None,
            action_mode: ActionMode::ToolCalling,
            set_cache_control: None,
            multimodal_regex: String::new(),
            api_style: ApiStyle::ChatCompletions,
            providers: None,
            litellm_model_registry: std::env::var("LITELLM_MODEL_REGISTRY_PATH")
                .ok()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            litellm_model_name_override: String::new(),
        }
    }
}

impl LitellmConfig {
    /// Route `model_prefixes` to an OpenAI-compatible `base_url` (tests / private gateways).
    pub fn push_provider(
        &mut self,
        name: impl Into<String>,
        base_url: impl Into<String>,
        model_prefixes: Vec<String>,
    ) {
        let entry = LlmProviderConfig {
            name: name.into(),
            base_url: base_url.into(),
            auth_header: None,
            model_prefixes,
        };
        self.providers.get_or_insert_with(Vec::new).push(entry);
    }
}

/// Mini `LitellmModel` — liter-llm-backed chat Completions + tool calling.
pub struct LitellmModel {
    config: LitellmConfig,
    client: tokio::sync::OnceCell<DefaultClient>,
    transport: Arc<SharedTransport>,
    cost: Arc<Mutex<f64>>,
    n_calls: AtomicU64,
}

/// Mini `LitellmTextbasedModel` (same client; [`ActionMode::TextBased`]).
pub type LitellmTextbasedModel = LitellmModel;

/// Mini `LitellmResponseModel` (same client; [`ApiStyle::Responses`]).
pub type LitellmResponseModel = LitellmModel;

impl LitellmModel {
    pub fn new(config: LitellmConfig) -> Result<Self> {
        // A concrete config already has a caller-selected request limit.
        Self::from_config(config, false)
    }

    pub(super) fn from_config(mut config: LitellmConfig, infer_timeout: bool) -> Result<Self> {
        // D278: promote model_kwargs.api_base onto base_url (litellm.completion kwargs).
        if config
            .base_url
            .as_ref()
            .map(|s| s.is_empty())
            .unwrap_or(true)
        {
            if let Some(Value::String(api_base)) = config.model_kwargs.get("api_base") {
                if !api_base.is_empty() {
                    config.base_url = Some(api_base.trim_end_matches('/').to_string());
                }
            }
        }
        // D026: LiteLLM treats Anthropic's api_base as a host root and appends
        // `/v1/messages`; liter-llm appends only `/messages`. Normalize a bare
        // origin here, while keeping an explicit `/v1` (or any other path) as is.
        if provider_env_var_for_model(&config) == Some("ANTHROPIC_API_KEY") {
            if let Some(url) = config
                .base_url
                .as_deref()
                .and_then(anthropic_bare_origin_base)
            {
                config.base_url = Some(url);
            }
        }
        // Move the credential out of serializable kwargs before saving config.
        let explicit_key = resolve_api_key(&config);
        config.model_kwargs.remove("api_key");
        if !explicit_key.is_empty() {
            config.api_key = Some(explicit_key);
        }
        // D274: liter-llm has no built-in OpenRouter provider. Mini's litellm
        // routes `openrouter/<model>` to OpenRouter, strips the prefix and signs
        // with OPENROUTER_API_KEY. Register that route unless the user pointed at
        // a gateway of their own or supplied their own openrouter entry.
        if config.model_name.starts_with("openrouter/")
            && config.base_url.is_none()
            && !config
                .providers
                .as_ref()
                .is_some_and(|p| p.iter().any(|e| e.name == "openrouter"))
        {
            config.push_provider(
                "openrouter",
                openrouter_api_base(),
                vec!["openrouter/".into()],
            );
        }
        maybe_load_registry(config.litellm_model_registry.as_deref())?;
        // A reasoning turn can outlive a gateway's idle timeout. Keep the
        // connection active while collecting one complete reply before any action.
        let stream_chat = config.api_style == ApiStyle::ChatCompletions
            && native_provider_for_model(&config).as_deref() == Some("openai")
            && config
                .model_kwargs
                .get("stream")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    config.base_url.is_some()
                        && config
                            .model_kwargs
                            .get("reasoning_effort")
                            .and_then(Value::as_str)
                            .is_some_and(|effort| !matches!(effort, "" | "none"))
                });
        // chat_raw applies one deadline to the entire exchange, including our
        // stream collector. Preserve the usual 60 s guard between reads and
        // give a progressing stream more time. Explicit limits always win.
        let read_timeout = if stream_chat && infer_timeout {
            let idle = std::time::Duration::from_secs(config.timeout_secs);
            config.timeout_secs = 300;
            Some(idle)
        } else {
            None
        };
        Ok(Self {
            config,
            client: tokio::sync::OnceCell::new(),
            transport: Arc::new(SharedTransport::new(stream_chat, read_timeout)),
            cost: Arc::new(Mutex::new(0.0)),
            n_calls: AtomicU64::new(0),
        })
    }

    // Mini creates the SDK client on the first query, after agent setup.
    async fn client(&self) -> Result<&DefaultClient> {
        self.client
            .get_or_try_init(|| async { build_liter_client(&self.config, self.transport.clone()) })
            .await
    }

    fn cost_model_name(&self) -> &str {
        if self.config.litellm_model_name_override.is_empty() {
            &self.config.model_name
        } else {
            &self.config.litellm_model_name_override
        }
    }

    pub fn config(&self) -> &LitellmConfig {
        &self.config
    }

    fn prepare_chat_messages(&self, messages: &[Message]) -> Result<Vec<Value>> {
        let mut prepared = Vec::new();
        for m in messages.iter().filter(|m| m.role != "exit") {
            let mut obj = m.to_api_value();
            if self.uses_openai_shaped_history() {
                crate::model::deduplicate_reasoning(&mut obj);
            }
            if !self.config.multimodal_regex.is_empty() {
                obj = expand_multimodal_content(obj, &self.config.multimodal_regex)
                    .map_err(BashcrabError::Model)?;
            }
            prepared.push(obj);
        }
        let prepared = reorder_anthropic_thinking_blocks(prepared);
        let mode = auto_cache_control_for_model(
            &self.config.model_name,
            self.config.set_cache_control.as_deref(),
        );
        set_cache_control(prepared, mode.as_deref()).map_err(BashcrabError::Model)
    }

    fn to_liter_messages(values: &[Value]) -> Result<Vec<liter_llm::types::Message>> {
        values
            .iter()
            .map(|v| {
                liter_llm::types::Message::deserialize(v).map_err(|e| {
                    BashcrabError::Model(format!("message conversion for liter-llm failed: {e}"))
                })
            })
            .collect()
    }

    fn bash_tools(&self) -> Result<Option<Vec<ChatCompletionTool>>> {
        if self.config.action_mode != ActionMode::ToolCalling {
            return Ok(None);
        }
        let tool: ChatCompletionTool = serde_json::from_value(bash_tool())
            .map_err(|e| BashcrabError::Model(format!("BASH_TOOL → ChatCompletionTool: {e}")))?;
        Ok(Some(vec![tool]))
    }

    fn response_tools(&self) -> Result<Option<Vec<ResponseTool>>> {
        let tool: ResponseTool = serde_json::from_value(bash_tool_response_api()).map_err(|e| {
            BashcrabError::Model(format!("BASH_TOOL_RESPONSE_API → ResponseTool: {e}"))
        })?;
        Ok(Some(vec![tool]))
    }

    fn merge_kwargs_into_extra_body(&self) -> Option<Value> {
        if self.config.model_kwargs.is_empty() {
            return None;
        }
        let mut map = serde_json::Map::new();
        for (k, v) in &self.config.model_kwargs {
            // D278: api_base / custom_llm_provider are routing knobs (litellm.completion
            // kwargs), not JSON body fields.
            if k == "drop_params"
                || k == "api_base"
                || k == "api_key"
                || k == "custom_llm_provider"
                || k == "max_retries"
            {
                continue;
            }
            map.insert(k.clone(), v.clone());
        }
        if map.is_empty() {
            None
        } else {
            Some(Value::Object(map))
        }
    }

    /// D278: `model_kwargs.api_base` when present.
    pub fn kwargs_api_base(&self) -> Option<&str> {
        self.config
            .model_kwargs
            .get("api_base")
            .and_then(|v| v.as_str())
    }

    /// D278: `model_kwargs.custom_llm_provider` when present.
    pub fn custom_llm_provider(&self) -> Option<&str> {
        self.config
            .model_kwargs
            .get("custom_llm_provider")
            .and_then(|v| v.as_str())
    }

    fn uses_openai_shaped_history(&self) -> bool {
        // A base URL changes the host, not a native provider's wire format.
        // Explicit custom providers are registered as OpenAI-compatible routes.
        if matches!(
            custom_provider_routing(&self.config),
            Some(CustomProviderRouting::OpenRouter)
        ) {
            return true;
        }
        if self.config.providers.as_ref().is_some_and(|providers| {
            providers.iter().any(|provider| {
                provider
                    .model_prefixes
                    .iter()
                    .any(|prefix| self.config.model_name.starts_with(prefix))
            })
        }) {
            return true;
        }
        matches!(
            native_provider_for_model(&self.config).as_deref(),
            Some("openai" | "openrouter" | "deepseek" | "azure")
        ) || (self.config.base_url.is_some()
            && matches!(
                native_provider_for_model(&self.config).as_deref(),
                None | Some("custom" | "hosted_vllm")
            ))
    }

    fn chat_request(&self, messages: Vec<Value>) -> Result<ChatCompletionRequest> {
        let typed_messages = Self::to_liter_messages(&messages)?;
        let mut extra_body = self.merge_kwargs_into_extra_body();
        // The typed DTO drops OpenAI-compatible reasoning extensions. Restore
        // only assistant reasoning on OpenAI-shaped routes. Native provider
        // transforms must retain ownership of their message layout.
        if self.uses_openai_shaped_history()
            && messages.iter().any(|m| {
                m["role"] == "assistant"
                    && ["reasoning_content", "reasoning", "reasoning_details"]
                        .iter()
                        .any(|key| m.get(key).is_some())
            })
        {
            let mut replay = serde_json::to_value(&typed_messages)
                .map_err(|e| BashcrabError::Model(format!("serialize chat history: {e}")))?;
            for (typed, original) in replay.as_array_mut().unwrap().iter_mut().zip(&messages) {
                if original["role"] == "assistant" {
                    for key in ["reasoning_content", "reasoning", "reasoning_details"] {
                        if let Some(value) = original.get(key) {
                            typed[key] = value.clone();
                        }
                    }
                }
            }
            extra_body
                .get_or_insert_with(|| json!({}))
                .as_object_mut()
                .unwrap()
                .entry("messages")
                .or_insert(replay);
        }
        Ok(ChatCompletionRequest {
            model: self.config.model_name.clone(),
            messages: typed_messages,
            tools: self.bash_tools()?,
            extra_body,
            ..Default::default()
        })
    }

    async fn chat_once(
        &self,
        messages: Vec<Value>,
    ) -> Result<(ChatCompletionResponse, Option<Value>)> {
        validate_custom_provider_routing(&self.config)?;
        validate_provider_routing(&self.config)?;
        let req = self.chat_request(messages)?;
        let client = self.client().await?;
        // Keep extension fields before provider DTO decoding loses them. The
        // raw transport still applies normal routing and provider transforms.
        client
            .chat_raw(req)
            .await
            .map(|exchange| (exchange.data, exchange.raw_response))
            .map_err(|e| {
                // Use the normal retry budget and remember a gateway's rejection.
                // Never downgrade an explicitly requested streaming mode.
                if let LiterLlmError::BadRequest {
                    message,
                    status: 400 | 422,
                    ..
                } = &e
                {
                    if !self.config.model_kwargs.contains_key("stream")
                        && message
                            .to_ascii_lowercase()
                            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .any(|s| matches!(s, "stream" | "streaming" | "stream_options"))
                    {
                        self.transport.disable_streaming();
                    }
                }
                map_liter_error(e, &self.config.model_name)
            })
    }

    async fn responses_once(&self, input: Value) -> Result<(ResponseObject, Value)> {
        validate_custom_provider_routing(&self.config)?;
        validate_provider_routing(&self.config)?;
        let req = CreateResponseRequest {
            model: self.config.model_name.clone(),
            input,
            tools: self.response_tools()?,
            extra_body: self.merge_kwargs_into_extra_body(),
            ..Default::default()
        };
        let obj = self
            .client()
            .await?
            .create_response(req)
            .await
            .map_err(|e| map_liter_error(e, &self.config.model_name))?;
        // liter-llm's ResponseObject omits incomplete_details; serialize then
        // re-parse so our finish_reason helper can still see status. Gaps vs
        // OpenAI (e.g. incomplete_details) are filled when present on the wire
        // via a best-effort merge if serde kept extras — it does not, so we
        // normalize status aliases below.
        let mut raw = serde_json::to_value(&obj)
            .map_err(|e| BashcrabError::Model(format!("serialize ResponseObject: {e}")))?;
        if let Some(status) = raw.get("status").and_then(|s| s.as_str()) {
            // liter docs say "succeeded"; OpenAI / mini use "completed".
            if status == "succeeded" {
                if let Value::Object(map) = &mut raw {
                    map.insert("status".into(), Value::String("completed".into()));
                }
            }
        }
        Ok((obj, raw))
    }

    /// Mini `utils/retry.py`: retry every non-abort failure (including HTTP 400)
    /// with tenacity's 4s–60s exponential backoff (D379).
    async fn chat_with_retries(
        &self,
        messages: Vec<Value>,
    ) -> Result<(ChatCompletionResponse, Option<Value>)> {
        let max_attempts = retry_stop_after_attempt(self.config.max_retries);
        retry_model_request(
            max_attempts,
            self.config.test_initial_backoff_ms.unwrap_or(500),
            || self.chat_once(messages.clone()),
        )
        .await
    }

    async fn responses_with_retries(&self, input: Value) -> Result<(ResponseObject, Value)> {
        let max_attempts = retry_stop_after_attempt(self.config.max_retries);
        retry_model_request(
            max_attempts,
            self.config.test_initial_backoff_ms.unwrap_or(500),
            || self.responses_once(input.clone()),
        )
        .await
    }

    fn cost_from_usage(&self, usage: Option<&Usage>) -> Result<f64> {
        // Mini passes `model=self.config.model_name` into completion_cost, not
        // the id echoed on the response. `litellm_model_name_override` replaces
        // that key when set.
        let cost_model = self.cost_model_name().to_string();
        let empty = Usage::default();
        let u = usage.unwrap_or(&empty);
        self.enforce_cost(
            self.usage_usd(&cost_model, u.prompt_tokens, u.completion_tokens, |m| {
                usage_cost(m, u)
            }),
        )
    }

    fn cost_from_response_usage(
        &self,
        usage: Option<&liter_llm::types::ResponseUsage>,
    ) -> Result<f64> {
        let cost_model = self.cost_model_name().to_string();
        let (input, output) = usage
            .map(|u| (u.input_tokens, u.output_tokens))
            .unwrap_or_default();
        self.enforce_cost(self.usage_usd(&cost_model, input, output, |m| {
            completion_cost(m, input, output)
        }))
    }

    /// Mini `LitellmModel._calculate_cost` reads litellm's price table
    /// (`cost_calculator.completion_cost(response, model=config.model_name)` →
    /// `model_cost`, including `register_model` overrides) and rejects
    /// `cost <= 0`.
    ///
    /// Order here: explicit config token prices, then the registered litellm
    /// price-table JSON, then liter-llm's embedded catalog. There is no
    /// hardcoded fallback map — an unknown model stays at 0 and `enforce_cost`
    /// raises the same error mini does.
    fn usage_usd(
        &self,
        model: &str,
        prompt_tokens: u64,
        completion_tokens: u64,
        catalog: impl Fn(&str) -> Option<f64>,
    ) -> Option<f64> {
        resolve_usage_usd(
            self.config.input_cost_per_token,
            self.config.output_cost_per_token,
            model,
            prompt_tokens,
            completion_tokens,
            catalog,
        )
    }

    fn enforce_cost(&self, cost: Option<f64>) -> Result<f64> {
        let name = self.cost_model_name();
        if cost.unwrap_or_default() <= 0.0 && self.config.cost_tracking == CostTracking::Default {
            let provider = name.split_once('/').map(|(p, _)| p);
            let reason = match (cost, provider) {
                (Some(value), _) => format!("Cost must be > 0.0, got {}", py_float(value)),
                (None, Some(p @ ("openai"|"anthropic"|"deepseek"|"openrouter"|"gemini"|"hosted_vllm"))) => format!("This model isn't mapped yet. model={name}, custom_llm_provider={p}. Add it here - https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json."),
                _ => format!("litellm.BadRequestError: LLM Provider NOT provided. Pass in the LLM provider you are trying to call. You passed model={name}\n Pass model as E.g. For 'Huggingface' inference endpoints pass in `completion(model='huggingface/starcoder',..)` Learn more: https://docs.litellm.ai/docs/providers"),
            };
            // Exact mini `LitellmModel._calculate_cost` wording (D385/D398);
            // mini raises `RuntimeError`, which becomes the exit status.
            let msg = format!(
                "Error calculating cost for model {}: {reason}, perhaps it's not registered? You can ignore this issue from your config file with cost_tracking: 'ignore_errors' or globally with export MSWEA_COST_TRACKING='ignore_errors'. Alternatively check the 'Cost tracking' section in the documentation at https://github.com/aliirz/bashcrab#cost-tracking.  Still stuck? Please open a github issue at https://github.com/aliirz/bashcrab/issues/new!",
                self.config.model_name
            );
            return Err(BashcrabError::api("RuntimeError", msg));
        }
        Ok(cost.unwrap_or_default().max(0.0))
    }

    fn finalize_cost_result(
        &self,
        result: Result<f64>,
    ) -> std::result::Result<f64, AgentFlowError> {
        match result {
            Ok(c) => Ok(c),
            Err(e) if self.config.cost_tracking == CostTracking::IgnoreErrors => {
                warn!(error = %e, "cost extraction failed; using 0 (ignore_errors)");
                Ok(0.0)
            }
            Err(e) => Err(to_fatal(e)),
        }
    }

    async fn query_chat(
        &self,
        messages: &[Message],
    ) -> std::result::Result<Message, AgentFlowError> {
        let prepared = self.prepare_chat_messages(messages).map_err(to_fatal)?;
        let (response, raw_response) = self.chat_with_retries(prepared).await.map_err(to_fatal)?;

        let reported_cost = raw_response
            .as_ref()
            .and_then(|r| r.pointer("/usage/cost"))
            .and_then(Value::as_f64);
        let cost = self.finalize_cost_result(match reported_cost {
            Some(amount) => self.enforce_cost(Some(amount)),
            None => self.cost_from_usage(response.usage.as_ref()),
        })?;

        let choice = response
            .choices
            .first()
            .ok_or_else(|| to_fatal(BashcrabError::api("IndexError", "list index out of range")))?;
        let provider_message = Some(&choice.message);
        let content_text = provider_message
            .and_then(|m| m.text())
            .map(|c| c.into_owned())
            .unwrap_or_default();
        let content = if content_text.is_empty() {
            provider_message
                .and_then(|m| m.content.as_ref())
                .and_then(|c| serde_json::to_value(c).ok())
                .and_then(|v| MessageContent::from_value(&v))
        } else {
            Some(MessageContent::Text(content_text.clone()))
        };

        let finish_reason = choice.finish_reason.as_ref().map(|f| match f {
            FinishReason::Stop => "stop".to_string(),
            FinishReason::Length => "length".to_string(),
            FinishReason::ToolCalls => "tool_calls".to_string(),
            FinishReason::ContentFilter => "content_filter".to_string(),
            FinishReason::Other => "other".to_string(),
        });

        let response_value = chat_response_dump(&response, raw_response.as_ref());

        let actions = match self.config.action_mode {
            ActionMode::ToolCalling => {
                let tool_calls: Vec<ToolCallRef> = provider_message
                    .and_then(|m| m.tool_calls.as_ref())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|tc| {
                                let v = serde_json::to_value(tc).ok()?;
                                ToolCallRef::from_value(&v)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                parse_toolcall_actions(
                    &tool_calls,
                    &self.config.format_error_template,
                    finish_reason.as_deref(),
                    cost,
                )
            }
            ActionMode::TextBased => parse_actions(
                &content_text,
                &self.config.action_regex,
                &self.config.format_error_template,
                finish_reason.as_deref(),
                cost,
            ),
        };
        let actions = match actions {
            Ok(a) => a,
            Err(mut err) => {
                if let AgentFlowError::Format { messages } = &mut err {
                    if let Some(m) = messages.first_mut() {
                        m.extra.response = Some(response_value.clone());
                        m.extra.cost = Some(cost);
                    }
                }
                return Err(err);
            }
        };

        debug!(n_actions = actions.len(), cost, "litellm chat query ok");

        let mut rest = HashMap::new();
        if let Some(map) = response_value
            .pointer("/choices/0/message")
            .and_then(Value::as_object)
        {
            rest.extend(
                map.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "role" | "content"))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        rest.entry("provider_specific_fields".to_owned())
            .or_insert(Value::Null);

        Ok(Message {
            role: "assistant".into(),
            content,
            extra: MessageExtra {
                actions: Some(actions),
                cost: Some(cost),
                timestamp: Some(now_secs()),
                response: Some(super::chat_response_metadata(response_value)),
                ..MessageExtra::default()
            },
            rest,
        })
    }

    async fn query_responses(
        &self,
        messages: &[Message],
    ) -> std::result::Result<Message, AgentFlowError> {
        let prepared = prepare_responses_input(messages);
        let input = Value::Array(prepared);
        let (_obj, response) = self.responses_with_retries(input).await.map_err(to_fatal)?;

        let usage = response
            .get("usage")
            .cloned()
            .and_then(|v| serde_json::from_value::<liter_llm::types::ResponseUsage>(v).ok());
        let cost = self.finalize_cost_result(self.cost_from_response_usage(usage.as_ref()))?;

        let finish_reason = finish_reason_from_responses_api(&response);
        let output = response
            .get("output")
            .and_then(|o| o.as_array())
            .cloned()
            .unwrap_or_default();
        let actions = match parse_toolcall_actions_response(
            &output,
            &self.config.format_error_template,
            finish_reason.as_deref(),
            cost,
        ) {
            Ok(a) => a,
            Err(mut err) => {
                if let AgentFlowError::Format { messages } = &mut err {
                    if let Some(m) = messages.first_mut() {
                        m.extra.response = Some(response.clone());
                        m.extra.cost = Some(cost);
                    }
                }
                return Err(err);
            }
        };
        debug!(
            n_actions = actions.len(),
            cost, "litellm responses query ok"
        );
        Ok(message_from_responses_body(response, actions, cost))
    }
}

fn build_liter_client(
    config: &LitellmConfig,
    transport: Arc<SharedTransport>,
) -> Result<DefaultClient> {
    let mut api_key = resolve_api_key(config);
    let custom_route = custom_provider_routing(config);
    let openrouter_override = matches!(custom_route, Some(CustomProviderRouting::OpenRouter));
    // liter-llm's OpenAI `base_url` route is a generic OpenAI-compatible
    // provider with no env key of its own, so load the prefix's provider key
    // here. Anthropic keeps its env key in liter-llm, but loading it by the
    // same explicit route keeps both prefixes on one credential rule.
    if !openrouter_override && api_key.is_empty() && config.base_url.is_some() {
        if let Some(env_var) = provider_env_var_for_model(config) {
            api_key = std::env::var(env_var).unwrap_or_default();
        }
    }
    if !openrouter_override
        && api_key.is_empty()
        && provider_env_var_for_model(config) == Some("OPENAI_API_KEY")
    {
        api_key = std::env::var("OPENAI_API_KEY").unwrap_or_default();
        if api_key.is_empty() {
            return Err(BashcrabError::api("InternalServerError", "litellm.InternalServerError: InternalServerError: OpenAIException - Missing credentials. Please pass an `api_key`, `workload_identity`, `admin_api_key`, or set the `OPENAI_API_KEY` or `OPENAI_ADMIN_KEY` environment variable."));
        }
    }
    if openrouter_override {
        // The explicit custom route owns its credential. Never read the model
        // prefix's built-in key (for example OPENAI_API_KEY) here.
        if api_key.is_empty() {
            api_key = std::env::var("OPENROUTER_API_KEY").unwrap_or_default();
        }
        if api_key.is_empty() {
            return Err(BashcrabError::api("AuthenticationError", "The api_key client option must be set either by passing api_key to the client or by setting the OPENROUTER_API_KEY environment variable. You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."));
        }
    } else if api_key.is_empty() && config.model_name.starts_with("openrouter/") {
        api_key = std::env::var("OPENROUTER_API_KEY").unwrap_or_default();
        if api_key.is_empty() {
            return Err(BashcrabError::api("AuthenticationError", "The api_key client option must be set either by passing api_key to the client or by setting the OPENROUTER_API_KEY environment variable. You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."));
        }
    }
    // Outer retries are owned by `retry_model_request` (mini tenacity). The
    // OpenAI SDK that litellm uses for `openai/…` also retries transient 429/5xx
    // twice by default, so keep that inner count for the OpenAI liter-llm route
    // only. An explicit `model_kwargs.max_retries` wins, and every other provider
    // keeps inner retries disabled. Native OpenRouter is a separate client and
    // is intentionally untouched. `load_env` lets liter-llm pick the
    // provider-specific key (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`,
    // `OPENROUTER_API_KEY`, …) when none was configured.
    // A standalone `custom_llm_provider=openrouter` with no `api_base` must
    // target OpenRouter. Use liter-llm's generic OpenAI-compatible base route
    // with no model hint, so an unrelated model prefix (`openai/…`) is sent
    // verbatim instead of selecting the built-in OpenAI endpoint. The resolved
    // base stays inside the client; `config` keeps the user's original values
    // for trajectory serialization.
    let (base_url, model_hint) = if openrouter_override {
        (Some(openrouter_api_base()), None)
    } else {
        (
            config.base_url.clone().filter(|url| !url.is_empty()),
            Some(config.model_name.clone()),
        )
    };
    let mut llm = LlmConfig {
        api_key: Some(api_key),
        timeout_secs: Some(config.timeout_secs),
        max_retries: Some(inner_max_retries(config)),
        model_hint,
        load_env: Some(true),
        providers: config.providers.clone(),
        ..Default::default()
    };
    if let Some(url) = base_url {
        llm.base_url = Some(url);
    }

    let hint = llm.model_hint.clone();
    let builder = llm
        .into_client_builder()
        .map_err(|e| BashcrabError::Config(format!("liter-llm config: {e}")))?;
    let config = builder.http_transport(transport).build();
    DefaultClient::new(config, hint.as_deref()).map_err(|e| match e {
        LiterLlmError::Authentication { message, .. } => BashcrabError::api(
            "AuthenticationError",
            format!(
                "{message} You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."
            ),
        ),
        other => BashcrabError::Config(format!("liter-llm client: {other}")),
    })
}

/// OpenRouter's LiteLLM base: explicit `OPENROUTER_API_BASE`, then the native
/// default. Empty/whitespace values do not override the default.
fn openrouter_api_base_from(value: Option<String>) -> String {
    value
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string())
}

fn openrouter_api_base() -> String {
    openrouter_api_base_from(std::env::var("OPENROUTER_API_BASE").ok())
}

/// Routing outcome for a standalone `model_kwargs.custom_llm_provider` (no
/// `api_base`). This is deliberately narrow: only OpenRouter is synthesized;
/// `custom` matches litellm's missing-base failure and everything else either
/// keeps a genuinely native same-provider route or fails closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomProviderRouting {
    /// Route the explicitly named provider (no rewrite needed).
    Native,
    /// Use the OpenRouter base and OpenRouter-only credential.
    OpenRouter,
    /// `custom_llm_provider=custom` requires an explicit `api_base`.
    MissingCustomBase,
    /// No safe native route exists for this override.
    Unsupported,
}

fn native_provider_for_model(config: &LitellmConfig) -> Option<String> {
    if let Some((prefix, _)) = config.model_name.split_once('/') {
        return (!prefix.is_empty()).then(|| prefix.to_string());
    }
    registered_bare_provider(&config.model_name)
        .or_else(|| catalog_bare_provider(&config.model_name))
}

fn custom_provider_routing(config: &LitellmConfig) -> Option<CustomProviderRouting> {
    let custom = config
        .model_kwargs
        .get("custom_llm_provider")
        .and_then(|v| v.as_str())
        .filter(|provider| !provider.is_empty())?;
    // An explicit configured base always wins; this override is only for the
    // standalone no-base case in #34.
    if config
        .base_url
        .as_deref()
        .is_some_and(|url| !url.is_empty())
    {
        return None;
    }
    if custom == "custom" {
        return Some(CustomProviderRouting::MissingCustomBase);
    }
    if custom == "openrouter" {
        // The existing D274 route already owns `openrouter/…` and now honors
        // OPENROUTER_API_BASE. Every other prefix needs the explicit override.
        let prefix = config.model_name.split_once('/').map(|(prefix, _)| prefix);
        return Some(if prefix == Some("openrouter") {
            CustomProviderRouting::Native
        } else {
            CustomProviderRouting::OpenRouter
        });
    }
    let native = native_provider_for_model(config);
    let genuinely_native = native.as_deref() == Some(custom)
        || (custom == "openai" && !config.model_name.contains('/'));
    Some(if genuinely_native {
        CustomProviderRouting::Native
    } else {
        CustomProviderRouting::Unsupported
    })
}

/// Fail before any client/network work when a standalone custom provider cannot
/// be routed safely. In particular, never let a model-prefix provider send an
/// override request to its unrelated built-in endpoint.
fn validate_custom_provider_routing(config: &LitellmConfig) -> Result<()> {
    match custom_provider_routing(config) {
        Some(CustomProviderRouting::MissingCustomBase) => Err(BashcrabError::api(
            "APIConnectionError",
            "api_base not set. Set api_base or litellm.api_base for custom endpoints",
        )),
        Some(CustomProviderRouting::Unsupported) => {
            let provider = config
                .model_kwargs
                .get("custom_llm_provider")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            Err(BashcrabError::api(
                "BadRequestError",
                format!(
                    "custom_llm_provider={provider} without api_base is not supported for model {}; set model_kwargs.api_base or a configured provider route",
                    config.model_name
                ),
            ))
        }
        _ => Ok(()),
    }
}

/// Explicit config key, then `model_kwargs.api_key`; otherwise empty so
/// liter-llm resolves the routed provider's env var (D375).
fn resolve_api_key(config: &LitellmConfig) -> String {
    if let Some(k) = &config.api_key {
        if !k.is_empty() {
            return k.clone();
        }
    }
    if let Some(Value::String(k)) = config.model_kwargs.get("api_key") {
        if !k.is_empty() {
            return k.clone();
        }
    }
    String::new()
}

/// The OpenAI SDK's default `max_retries` under litellm, for `openai/…` paths.
const OPENAI_SDK_DEFAULT_MAX_RETRIES: u32 = 2;

/// Inner HTTP retries belong to the provider SDK, not the outer tenacity loop.
///
/// `model_kwargs.max_retries` is the user's explicit SDK override and wins for
/// any route. Without one, only the OpenAI liter-llm route gets the OpenAI SDK
/// default (2); all other providers keep zero inner retries so they do not make
/// extra POSTs beyond the tested scope.
fn inner_max_retries(config: &LitellmConfig) -> u32 {
    if let Some(value) = config.model_kwargs.get("max_retries") {
        let parsed = match value {
            Value::Number(n) => n.as_u64().map(|n| n.min(u64::from(u32::MAX)) as u32),
            Value::String(s) => s.parse::<u32>().ok(),
            _ => None,
        };
        if let Some(retries) = parsed {
            return retries;
        }
    }
    if is_openai_liter_route(config) {
        OPENAI_SDK_DEFAULT_MAX_RETRIES
    } else {
        0
    }
}

fn is_openai_liter_route(config: &LitellmConfig) -> bool {
    if !config.model_name.starts_with("openai/") {
        if config.model_name.contains('/') || config.providers.is_some() {
            return false;
        }
        let provider = registered_bare_provider(&config.model_name)
            .or_else(|| catalog_bare_provider(&config.model_name));
        if provider.as_deref() != Some("openai") {
            return false;
        }
    }
    !matches!(
        config.model_kwargs.get("custom_llm_provider"),
        Some(Value::String(provider)) if !provider.is_empty() && provider != "openai"
    )
}

/// mini/litellm raises this before any provider request when a model name names
/// no provider. Keep the provider exception class (`BadRequestError`) so the
/// existing retry loop treats it exactly like litellm's retryable failure.
fn missing_provider_message(model: &str) -> String {
    format!(
        "litellm.BadRequestError: LLM Provider NOT provided. Pass in the LLM provider you are trying to call. You passed model={model}\n Pass model as E.g. For 'Huggingface' inference endpoints pass in `completion(model='huggingface/starcoder',..)` Learn more: https://docs.litellm.ai/docs/providers"
    )
}

/// Whether litellm would infer a provider from this bare model name.
///
/// Exact catalog rows are the source of truth. The remaining clauses are the
/// narrow exceptions in litellm's `get_llm_provider`: the OpenAI wildcard and
/// its explicit fine-tune/image prefixes, plus the documented bare-id routing
/// generalization for new Anthropic Claude names. Prefixes (`openai/`,
/// `anthropic/`, `gemini/`, …) never reach this bare-name branch.
fn litellm_infers_bare_provider(model: &str) -> bool {
    if model == "*"
        || model.contains("ft:gpt-3.5-turbo")
        || model.contains("ft:gpt-4")
        || model.starts_with("gpt-image")
    {
        return true;
    }

    static CLAUDE_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^claude-[a-z]+-\d+(?:[-.]\d+)?(?:-\d{8})?$")
            .expect("litellm claude routing regex")
    });
    if CLAUDE_ID.is_match(model) {
        return true;
    }

    catalog_bare_provider(model).is_some()
}

/// D286: litellm resolves a provider from the model name (or an explicit
/// `custom_llm_provider`) before sending. An unknown bare name is a
/// `BadRequestError` even when `api_base` points at an OpenAI-compatible host.
fn validate_provider_routing(config: &LitellmConfig) -> Result<()> {
    // Only bare names (no `/`) are in scope. Prefixed names keep liter-llm's
    // existing prefix/custom-provider routing.
    if config.model_name.contains('/') {
        return Ok(());
    }
    if config
        .model_kwargs
        .get("custom_llm_provider")
        .and_then(|v| v.as_str())
        .is_some_and(|provider| !provider.is_empty())
    {
        return Ok(());
    }
    if config.providers.as_ref().is_some_and(|providers| {
        providers.iter().any(|provider| {
            provider
                .model_prefixes
                .iter()
                .any(|prefix| !prefix.is_empty() && config.model_name.starts_with(prefix.as_str()))
        })
    }) {
        return Ok(());
    }
    if registered_bare_provider(&config.model_name)
        .as_deref()
        .is_some_and(litellm_provider_infers_bare)
    {
        return Ok(());
    }
    if litellm_infers_bare_provider(&config.model_name) {
        return Ok(());
    }
    Err(BashcrabError::api(
        "BadRequestError",
        missing_provider_message(&config.model_name),
    ))
}

/// The built-in provider key for a model whose routing is still the provider
/// named by its `provider/` prefix. Bare model names stay on liter-llm's normal
/// default routing, and a custom provider (including a generic
/// `custom_llm_provider` override) owns its own credential instead of receiving
/// an unrelated built-in key.
fn provider_env_var_for_model(config: &LitellmConfig) -> Option<&'static str> {
    let (prefix, _) = config.model_name.split_once('/')?;
    let env_var = match prefix {
        "openai" => "OPENAI_API_KEY",
        "anthropic" => "ANTHROPIC_API_KEY",
        _ => return None,
    };
    if let Some(Value::String(custom)) = config.model_kwargs.get("custom_llm_provider") {
        if !custom.is_empty() && custom != prefix {
            return None;
        }
    }
    if config.providers.as_ref().is_some_and(|providers| {
        providers.iter().any(|provider| {
            provider.model_prefixes.iter().any(|model_prefix| {
                !model_prefix.is_empty() && config.model_name.starts_with(model_prefix.as_str())
            })
        })
    }) {
        return None;
    }
    Some(env_var)
}

/// D026: a bare origin such as `http://127.0.0.1:8000` has no endpoint path.
/// Anthropic's default root already includes `/v1`, so add it before liter-llm
/// appends `/messages`. A URL with an explicit path is left untouched.
fn anthropic_bare_origin_base(base_url: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(base_url).ok()?;
    if url.path() != "/"
        || !matches!(url.scheme(), "http" | "https")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.set_path("/v1");
    Some(url.to_string())
}

fn maybe_load_registry(path: Option<&Path>) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    register_model_registry_file(path).map_err(BashcrabError::Config)?;
    Ok(())
}

fn map_liter_error(err: LiterLlmError, model: &str) -> BashcrabError {
    let provider = match model.split_once('/').map(|(p, _)| p) {
        Some("openrouter") => "Openrouter",
        Some("deepseek") => "Deepseek",
        Some("anthropic") => "Anthropic",
        Some("gemini") => "Gemini",
        _ => "OpenAI",
    };
    let api = |class: &str, message: &str| {
        BashcrabError::api(
            class,
            format!("litellm.{class}: {provider}Exception - {message}"),
        )
    };
    // Mini LiteLLM repeats the class inside the provider's inner message for
    // these HTTP classes (`litellm.NotFoundError: NotFoundError: OpenAI…`).
    let api_duplicated_class = |class: &str, message: &str| {
        BashcrabError::api(
            class,
            format!("litellm.{class}: {class}: {provider}Exception - {message}"),
        )
    };
    match &err {
        LiterLlmError::Authentication {
            status: 403,
            message,
            ..
        } if provider == "Openrouter" => BashcrabError::api(
            "APIError",
            format!("litellm.APIError: APIError: OpenrouterException - {message}"),
        ),
        LiterLlmError::Authentication {
            status: 403,
            message,
            ..
        } => api("PermissionDeniedError", message),
        LiterLlmError::Authentication { message, .. } => {
            let prefix = if matches!(provider, "OpenAI" | "Openrouter") {
                "AuthenticationError: "
            } else {
                ""
            };
            let message =
                format!("litellm.AuthenticationError: {prefix}{provider}Exception - {message}");
            BashcrabError::api(
                "AuthenticationError",
                format!(
                    "{message} You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."
                ),
            )
        }
        LiterLlmError::ContextWindowExceeded { message, .. } => BashcrabError::api(
            "ContextWindowExceededError",
            // ContextWindowExceededError subclasses BadRequestError in mini, so
            // both class prefixes remain in `str(e)`.
            format!(
                "litellm.ContextWindowExceededError: litellm.BadRequestError: ContextWindowExceededError: {provider}Exception - {message}"
            ),
        ),
        LiterLlmError::NotFound { message, .. } => {
            api_duplicated_class("NotFoundError", message)
        }
        LiterLlmError::BadRequest {
            message, status, ..
        } => match status {
            422 if provider == "Openrouter" => BashcrabError::api(
                "BadRequestError",
                format!(
                    "litellm.BadRequestError: BadRequestError: OpenrouterException - {message}"
                ),
            ),
            _ => api("BadRequestError", message),
        },
        LiterLlmError::RateLimited { message, .. } => {
            api_duplicated_class("RateLimitError", message)
        }
        LiterLlmError::ServerError {
            status, message, ..
        }
        | LiterLlmError::ServiceUnavailable {
            status, message, ..
        } => {
            let class = if *status == 503 {
                "ServiceUnavailableError"
            } else {
                "InternalServerError"
            };
            api_duplicated_class(class, message)
        }
        LiterLlmError::Timeout => BashcrabError::api("Timeout", "Request timed out"),
        LiterLlmError::Network { message } => {
            BashcrabError::api("APIConnectionError", message.clone())
        }
        other => BashcrabError::api("APIError", other.to_string()),
    }
}

fn to_fatal(err: BashcrabError) -> AgentFlowError {
    let (status, msg) = match &err {
        BashcrabError::Auth(s) => ("AuthenticationError", s.clone()),
        BashcrabError::Api { class, message } => (class.as_str(), message.clone()),
        BashcrabError::Other(s) if s == "interrupted" => ("KeyboardInterrupt", String::new()),
        // Mini's OpenAI SDK surfaces transport failures as connection/timeout
        // errors after retries, so keep those class names.
        BashcrabError::Http(e) if e.is_timeout() => {
            ("APITimeoutError", "Request timed out.".to_string())
        }
        BashcrabError::Http(_) => ("APIConnectionError", "Connection error.".to_string()),
        other => ("Exception", other.to_string()),
    };
    AgentFlowError::fatal(status, msg.clone(), msg)
}

/// LiteLLM's ModelResponse.model_dump() has different optional fields from
/// liter-llm's wire DTO. Keep the same representation on success and FormatError.
fn chat_response_dump(response: &ChatCompletionResponse, raw_response: Option<&Value>) -> Value {
    let mut dump = json!(response);
    if let Some(choices) = dump["choices"].as_array_mut() {
        for (index, choice) in choices.iter_mut().enumerate() {
            let Some(fields) = choice.as_object_mut() else {
                continue;
            };
            if fields.get("logprobs") == Some(&Value::Null) {
                fields.remove("logprobs");
            }
            fields
                .entry("provider_specific_fields")
                .or_insert_with(|| json!({}));
            if let Some(message) = fields.get_mut("message").and_then(Value::as_object_mut) {
                if let Some(raw_message) = raw_response
                    .and_then(|raw| raw.get("choices"))
                    .and_then(|choices| choices.get(index))
                    .and_then(|choice| choice.get("message"))
                {
                    for key in ["reasoning_content", "reasoning", "reasoning_details"] {
                        if let Some(value) = raw_message.get(key) {
                            message.insert(key.into(), value.clone());
                        }
                    }
                    // DeepSeek-compatible endpoints expect this spelling even
                    // when a gateway returns OpenRouter's `reasoning` alias.
                    if !message.contains_key("reasoning_content") {
                        if let Some(reasoning) =
                            raw_message.get("reasoning").filter(|v| v.is_string())
                        {
                            message.insert("reasoning_content".into(), reasoning.clone());
                        }
                    }
                }
                if message.get("refusal") == Some(&Value::Null) {
                    message.remove("refusal");
                }
                for key in ["content", "tool_calls", "function_call"] {
                    message.entry(key).or_insert(Value::Null);
                }
            }
        }
    }
    if let Some(usage) = dump.get_mut("usage").and_then(Value::as_object_mut) {
        if let Some(amount) = raw_response.and_then(|r| r.pointer("/usage/cost")) {
            usage.insert("cost".into(), amount.clone());
        }
        for key in ["prompt_tokens_details", "completion_tokens_details"] {
            usage.entry(key).or_insert(Value::Null);
        }
    }
    dump
}

fn now_secs() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[async_trait]
impl Model for LitellmModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let message = match self.config.api_style {
            ApiStyle::ChatCompletions => self.query_chat(messages).await?,
            ApiStyle::Responses => self.query_responses(messages).await?,
        };
        let cost = message.extra.cost.unwrap_or(0.0);
        {
            let mut c = self.cost.lock().await;
            *c += cost;
        }
        self.n_calls.fetch_add(1, Ordering::Relaxed);
        if let Err(msg) = global_model_stats().add(cost) {
            return Err(AgentFlowError::fatal("GlobalModelStats", msg.clone(), msg));
        }
        Ok(message)
    }

    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        if self.config.api_style == ApiStyle::Responses {
            return format_response_observation_messages(
                actions,
                outputs,
                &self.config.observation_template,
                template_vars,
            )
            .map_err(Into::into);
        }

        if self.config.action_mode == ActionMode::ToolCalling
            || actions.iter().any(|a| a.tool_call_id.is_some())
        {
            let mut msgs = format_toolcall_observation_messages(
                actions,
                outputs,
                &self.config.observation_template,
                template_vars,
            )?;
            if !self.config.multimodal_regex.is_empty() {
                for m in &mut msgs {
                    let mut v = m.to_api_value();
                    v = expand_multimodal_content(v, &self.config.multimodal_regex)
                        .map_err(BashcrabError::Model)?;
                    if let Some(c) = v.get("content") {
                        m.content = MessageContent::from_value(c);
                    }
                }
            }
            return Ok(msgs);
        }

        let mut env = strict_env();
        env.add_template("observation", &self.config.observation_template)?;
        let tmpl = env.get_template("observation")?;

        let mut results = Vec::with_capacity(outputs.len());
        for output in outputs {
            let mut obj = serde_json::Map::new();
            for (k, v) in template_vars {
                obj.insert(k.clone(), v.clone());
            }
            obj.insert("output".into(), serde_json::to_value(output)?);
            let content = tmpl.render(Value::Object(obj))?;
            let mut msg = Message {
                role: "user".into(),
                content: Some(MessageContent::Text(content)),
                extra: MessageExtra {
                    raw_output: Some(output.output.clone()),
                    returncode: Some(output.returncode),
                    timestamp: Some(now_secs()),
                    exception_info: if output.exception_info.is_empty() {
                        None
                    } else {
                        Some(output.exception_info.clone())
                    },
                    other: output.extra.clone(),
                    ..MessageExtra::default()
                },
                rest: HashMap::new(),
            };
            if !self.config.multimodal_regex.is_empty() {
                let mut v = msg.to_api_value();
                v = expand_multimodal_content(v, &self.config.multimodal_regex)
                    .map_err(BashcrabError::Model)?;
                if let Some(c) = v.get("content") {
                    msg.content = MessageContent::from_value(c);
                }
            }
            results.push(msg);
        }
        Ok(results)
    }

    fn format_message(&self, role: &str, content: &str) -> Message {
        if self.config.api_style == ApiStyle::Responses {
            return format_response_message(role, content);
        }
        format_chat_message(role, content, &self.config.multimodal_regex)
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let c = &self.config;
        let mut map = HashMap::from([
            ("model_name".into(), json!(c.model_name)),
            ("model_kwargs".into(), json!(c.model_kwargs)),
            (
                "litellm_model_registry".into(),
                json!(c.litellm_model_registry),
            ),
            ("set_cache_control".into(), json!(c.set_cache_control)),
            ("cost_tracking".into(), json!(c.cost_tracking)),
            (
                "format_error_template".into(),
                json!(c.format_error_template),
            ),
            ("observation_template".into(), json!(c.observation_template)),
            ("multimodal_regex".into(), json!(c.multimodal_regex)),
        ]);
        if c.action_mode == ActionMode::TextBased {
            map.insert("action_regex".into(), json!(c.action_regex));
        }
        map
    }

    fn serialize_info(&self) -> Value {
        let model_type = match (self.config.api_style, self.config.action_mode) {
            (ApiStyle::Responses, _) => {
                "minisweagent.models.litellm_response_model.LitellmResponseModel"
            }
            (_, ActionMode::TextBased) => {
                "minisweagent.models.litellm_textbased_model.LitellmTextbasedModel"
            }
            _ => "minisweagent.models.litellm_model.LitellmModel",
        };
        json!({
            "model": self.get_template_vars(),
            "model_type": model_type,
        })
    }

    fn cost(&self) -> f64 {
        self.cost.try_lock().map(|c| *c).unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::retry::is_retryable;

    #[test]
    fn reasoning_bridge_keeps_compatible_history_and_explicit_overrides() {
        for name in ["openrouter/openai/gpt-4o", "openai/gpt-4o"] {
            let mut config = LitellmConfig {
                model_name: name.into(),
                api_key: Some("synthetic-only".into()),
                litellm_model_registry: None,
                ..Default::default()
            };
            let model = LitellmModel::new(config.clone()).unwrap();
            let plain = model
                .chat_request(vec![json!({"role":"assistant", "content":"plain"})])
                .unwrap();
            assert!(
                plain.extra_body.is_none(),
                "plain history needs no override"
            );
            let history = vec![json!({"role":"assistant", "content":null, "reasoning_details":[]})];
            let request = model.chat_request(history.clone()).unwrap();
            assert_eq!(
                request.extra_body.unwrap()["messages"][0]["reasoning_details"],
                json!([])
            );
            config.model_kwargs.insert(
                "messages".into(),
                json!([{"role":"user", "content":"explicit"}]),
            );
            let model = LitellmModel::new(config).unwrap();
            assert_eq!(
                model.chat_request(history).unwrap().extra_body.unwrap()["messages"],
                json!([{"role":"user", "content":"explicit"}])
            );
        }
    }

    #[test]
    fn reasoning_override_does_not_replace_native_provider_transforms() {
        let history = vec![json!({"role":"assistant", "content":null,
            "reasoning_content":"prior reasoning", "reasoning_details":[]})];
        for name in [
            "anthropic/claude-sonnet-4",
            "gemini/gemini-2.5-pro",
            "bedrock/anthropic.claude",
            "ollama/llama3",
        ] {
            for base_url in [None, Some("http://localhost:1234".to_string())] {
                let model = LitellmModel::new(LitellmConfig {
                    model_name: name.into(),
                    base_url,
                    api_key: Some("synthetic".into()),
                    litellm_model_registry: None,
                    ..Default::default()
                })
                .unwrap();
                assert!(
                    model
                        .chat_request(history.clone())
                        .unwrap()
                        .extra_body
                        .is_none(),
                    "{name}"
                );
            }
        }
        let mut config = LitellmConfig {
            model_name: "gateway/model".into(),
            litellm_model_registry: None,
            ..Default::default()
        };
        config.push_provider("gateway", "http://localhost:1234", vec!["gateway/".into()]);
        assert!(LitellmModel::new(config)
            .unwrap()
            .chat_request(history)
            .unwrap()
            .extra_body
            .is_some());
    }

    #[test]
    fn d385_registered_price_table_overrides_catalog() {
        crate::model::cost_registry::register_model_registry_json(
            r#"{"d385-override/example":{"input_cost_per_token":3e-6,"output_cost_per_token":9e-6}}"#,
        )
        .unwrap();
        let cost = resolve_usage_usd(None, None, "d385-override/example", 1_000, 0, |_| {
            Some(999.0)
        });
        assert!((cost.unwrap() - 1_000.0 * 3e-6).abs() < 1e-12);
        let explicit =
            resolve_usage_usd(Some(1.0), Some(1.0), "d385-override/example", 2, 0, |_| {
                Some(999.0)
            });
        assert!((explicit.unwrap() - 2.0).abs() < 1e-12);
        let unknown = resolve_usage_usd(None, None, "not-in-table-or-catalog", 10, 10, |_| None);
        assert_eq!(unknown, None);
    }

    /// D385: token-only usage for a known model must bill from the price
    /// catalog instead of aborting with "cost must be > 0.0".
    #[test]
    fn d385_token_only_cost_matches_catalog_prices() {
        let m = LitellmModel::new(LitellmConfig {
            model_name: "gpt-4o".into(),
            api_key: Some("test-key".into()),
            ..Default::default()
        })
        .unwrap();
        let usage = Usage {
            prompt_tokens: 10,
            completion_tokens: 5,
            total_tokens: 15,
            ..Default::default()
        };
        // gpt-4o: 2.5e-6 in / 1e-5 out → 10*2.5e-6 + 5*1e-5 = 7.5e-5.
        let cost = m.cost_from_usage(Some(&usage)).unwrap();
        assert!((cost - 0.000075).abs() < 1e-12, "gpt-4o cost {cost}");

        let m = LitellmModel::new(LitellmConfig {
            model_name: "deepseek/deepseek-chat".into(),
            api_key: Some("test-key".into()),
            ..Default::default()
        })
        .unwrap();
        let cost = m.cost_from_usage(Some(&usage)).unwrap();
        assert!(
            (cost - 0.0000049).abs() < 1e-12,
            "deepseek-chat cost {cost}"
        );
    }

    /// A model absent from every price source keeps mini's `RuntimeError` class
    /// and wording (D385/D398) rather than a generic model error.
    #[test]
    fn d385_unknown_model_raises_runtime_error_class() {
        let m = LitellmModel::new(LitellmConfig {
            model_name: "bashcrab/definitely-not-a-model".into(),
            api_key: Some("test-key".into()),
            ..Default::default()
        })
        .unwrap();
        let usage = Usage {
            prompt_tokens: 1,
            completion_tokens: 1,
            total_tokens: 2,
            ..Default::default()
        };
        let err = m.cost_from_usage(Some(&usage)).unwrap_err();
        match err {
            BashcrabError::Api { class, message } => {
                assert_eq!(class, "RuntimeError");
                assert!(
                    message.starts_with(
                        "Error calculating cost for model bashcrab/definitely-not-a-model: litellm.BadRequestError: LLM Provider NOT provided."
                    ),
                    "message: {message}"
                );
            }
            other => panic!("expected RuntimeError API error, got {other:?}"),
        }
    }

    /// D375: an unset `api_key` stays empty so liter-llm reads the routed
    /// provider's env var (`OPENAI_API_KEY` for `openai/…`), never a different
    /// provider's key.
    #[test]
    fn d375_missing_api_key_defers_to_liter_env_loading() {
        let cfg = LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            ..Default::default()
        };
        assert_eq!(resolve_api_key(&cfg), "");
        let cfg = LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            api_key: Some("explicit".into()),
            ..Default::default()
        };
        assert_eq!(resolve_api_key(&cfg), "explicit");
        let mut kwargs = HashMap::new();
        kwargs.insert("api_key".into(), Value::String("from-kwargs".into()));
        let cfg = LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            model_kwargs: kwargs,
            ..Default::default()
        };
        assert_eq!(resolve_api_key(&cfg), "from-kwargs");
    }

    /// D274: `openrouter/<model>` registers the litellm OpenRouter route (its
    /// prefix is stripped and it posts to openrouter.ai) instead of being sent
    /// unchanged as a bogus model id.
    #[test]
    fn d274_openrouter_prefix_registers_litellm_route() {
        let model = LitellmModel::new(LitellmConfig {
            model_name: "openrouter/anthropic/claude-sonnet-4.5".into(),
            api_key: Some("or-key".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            ..Default::default()
        })
        .expect("litellm model");
        let cfg = model.config();
        let providers = cfg.providers.as_ref().expect("openrouter route");
        let route = providers
            .iter()
            .find(|p| p.name == "openrouter")
            .expect("openrouter provider entry");
        assert_eq!(route.base_url, openrouter_api_base());
        assert_eq!(route.model_prefixes, vec!["openrouter/".to_string()]);
        // The model id stays prefixed; liter-llm strips it from the request body.
        assert_eq!(cfg.model_name, "openrouter/anthropic/claude-sonnet-4.5");
    }

    /// A user-supplied `base_url` or custom `openrouter` provider wins over the
    /// built-in route (private gateways / mock servers).
    #[test]
    fn d274_user_base_url_skips_builtin_openrouter_route() {
        let model = LitellmModel::new(LitellmConfig {
            model_name: "openrouter/anthropic/claude-sonnet-4.5".into(),
            base_url: Some("http://127.0.0.1:9/v1".into()),
            api_key: Some("k".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            ..Default::default()
        })
        .expect("litellm model");
        assert!(
            model.config().providers.is_none(),
            "base_url must not gain a built-in openrouter route"
        );
    }

    /// D379: HTTP 400 maps to `BadRequestError` (retryable, mini litellm class)
    /// and auth errors keep the installed-command hint (D396/D409).
    #[test]
    fn d379_bad_request_maps_to_mini_exception_class() {
        let err = map_liter_error(
            LiterLlmError::BadRequest {
                message: "bad".into(),
                status: 400,
                upstream: None,
            },
            "openai/gpt-4o",
        );
        assert!(matches!(&err, BashcrabError::Api { class, .. } if class == "BadRequestError"));
        assert!(is_retryable(&err), "HTTP 400 must be retried like mini");

        let err = map_liter_error(
            LiterLlmError::Authentication {
                message: "no key".into(),
                status: 401,
                upstream: None,
            },
            "openai/gpt-4o",
        );
        match err {
            BashcrabError::Api { class, message } => {
                assert_eq!(class, "AuthenticationError");
                assert!(message.contains("bashcrab-extra config set KEY VALUE"));
            }
            other => panic!("expected AuthenticationError, got {other:?}"),
        }
    }

    #[test]
    fn inner_retries_are_openai_only_unless_explicitly_overridden() {
        let openai = LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            ..Default::default()
        };
        assert_eq!(inner_max_retries(&openai), 2);
        assert_eq!(
            inner_max_retries(&LitellmConfig {
                model_name: "gpt-4o".into(),
                ..Default::default()
            }),
            2
        );

        let mut override_zero = openai.clone();
        override_zero
            .model_kwargs
            .insert("max_retries".into(), json!(0));
        assert_eq!(inner_max_retries(&override_zero), 0);

        let mut override_five = openai.clone();
        override_five
            .model_kwargs
            .insert("max_retries".into(), json!(5));
        assert_eq!(inner_max_retries(&override_five), 5);

        for model in ["anthropic/claude-sonnet-4", "openrouter/openai/gpt-4o"] {
            let cfg = LitellmConfig {
                model_name: model.into(),
                ..Default::default()
            };
            assert_eq!(inner_max_retries(&cfg), 0, "{model} keeps SDK retries off");
        }

        let mut custom = openai;
        custom
            .model_kwargs
            .insert("custom_llm_provider".into(), json!("custom"));
        assert_eq!(inner_max_retries(&custom), 0);
    }

    #[test]
    fn default_is_toolcalling_chat() {
        let c = LitellmConfig::default();
        assert_eq!(c.action_mode, ActionMode::ToolCalling);
        assert_eq!(c.api_style, ApiStyle::ChatCompletions);
        assert!(c.base_url.is_none());
    }

    /// #34: the OpenRouter base is the env override when present, otherwise the
    /// native default; blank values never override it.
    #[test]
    fn openrouter_base_prefers_nonblank_env_then_native_default() {
        assert_eq!(
            openrouter_api_base_from(None),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(
            openrouter_api_base_from(Some("  ".into())),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(
            openrouter_api_base_from(Some("http://127.0.0.1:9/v1/".into())),
            "http://127.0.0.1:9/v1"
        );
    }

    /// #34: a standalone custom provider is scoped to safe cases. OpenRouter is
    /// synthesized only for non-`openrouter/` models, `custom` needs a base,
    /// same-provider overrides stay native, and everything else fails closed.
    #[test]
    fn custom_provider_without_base_routes_only_safe_cases() {
        let routing = |model: &str, provider: &str, base: Option<&str>| {
            let mut cfg = LitellmConfig {
                model_name: model.into(),
                base_url: base.map(str::to_string),
                ..Default::default()
            };
            cfg.model_kwargs
                .insert("custom_llm_provider".into(), json!(provider));
            custom_provider_routing(&cfg)
        };

        assert_eq!(
            routing("openai/gpt-4o", "openrouter", None),
            Some(CustomProviderRouting::OpenRouter)
        );
        assert_eq!(
            routing("anthropic/claude-sonnet-4", "openrouter", None),
            Some(CustomProviderRouting::OpenRouter)
        );
        assert_eq!(
            routing("openrouter/anthropic/claude-sonnet-4", "openrouter", None),
            Some(CustomProviderRouting::Native)
        );
        assert_eq!(
            routing("openai/gpt-4o", "custom", None),
            Some(CustomProviderRouting::MissingCustomBase)
        );
        assert_eq!(
            routing("openai/gpt-4o", "deepseek", None),
            Some(CustomProviderRouting::Unsupported)
        );
        assert_eq!(
            routing("openai/gpt-4o", "openai", None),
            Some(CustomProviderRouting::Native)
        );
        assert_eq!(
            routing("openai/gpt-4o", "openrouter", Some("http://127.0.0.1:9/v1")),
            None,
            "explicit base wins over the override"
        );
    }

    /// The override must not rewrite the config that trajectory serialization
    /// exposes; it is resolved only when liter-llm's client is built.
    #[test]
    fn custom_provider_override_preserves_serialized_config() {
        let mut cfg = LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            api_key: Some("explicit-openrouter".into()),
            cost_tracking: CostTracking::IgnoreErrors,
            ..Default::default()
        };
        cfg.model_kwargs
            .insert("custom_llm_provider".into(), json!("openrouter"));
        let model = LitellmModel::new(cfg).expect("litellm model");
        let info = model.serialize_info();
        assert_eq!(info["model"]["model_name"], json!("openai/gpt-4o"));
        assert_eq!(
            info["model"]["model_kwargs"]["custom_llm_provider"],
            json!("openrouter")
        );
        assert!(model.config().base_url.is_none());
    }

    #[test]
    fn d278_api_base_kwargs_promoted_and_stripped_from_body() {
        let mut kwargs = HashMap::new();
        kwargs.insert(
            "api_base".into(),
            Value::String("https://proxy.example/v1".into()),
        );
        kwargs.insert("custom_llm_provider".into(), Value::String("openai".into()));
        kwargs.insert("temperature".into(), Value::from(0.0));
        let m = LitellmModel::new(LitellmConfig {
            model_name: "openai/gpt-4o".into(),
            api_key: Some("sk".into()),
            model_kwargs: kwargs,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            m.config().base_url.as_deref(),
            Some("https://proxy.example/v1")
        );
        assert_eq!(m.custom_llm_provider(), Some("openai"));
        let body = m.merge_kwargs_into_extra_body().unwrap();
        assert!(body.get("api_base").is_none());
        assert!(body.get("custom_llm_provider").is_none());
        assert_eq!(body.get("temperature"), Some(&Value::from(0.0)));
    }
}
