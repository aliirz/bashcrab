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
use crate::model::cost_registry::{price_table_cost, register_model_registry_file};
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
    bash_tool, default_toolcall_format_error_template, format_toolcall_observation_messages,
    parse_toolcall_actions, ToolCallRef,
};
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra, Model};
use crate::template::strict_env;
use async_trait::async_trait;
use liter_llm::cost::{completion_cost, usage_cost};
use liter_llm::types::{
    ChatCompletionRequest, ChatCompletionResponse, ChatCompletionTool, CreateResponseRequest,
    FinishReason, ResponseObject, ResponseTool, Usage,
};
use liter_llm::{
    create_client_from_json, DefaultClient, LiterLlmError, LlmClient, LlmConfig, LlmProviderConfig,
    ResponseClient,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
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
) -> f64 {
    if let (Some(input), Some(output)) = (config_input, config_output) {
        return prompt_tokens as f64 * input + completion_tokens as f64 * output;
    }
    for candidate in cost_candidates(model) {
        if let Some(cost) = price_table_cost(candidate, prompt_tokens, completion_tokens) {
            return cost;
        }
    }
    for candidate in cost_candidates(model) {
        if let Some(cost) = catalog(candidate) {
            return cost;
        }
    }
    0.0
}

fn default_observation() -> String {
    r#"{% if output.exception_info -%}
<exception>{{output.exception_info}}</exception>
{% endif -%}
<returncode>{{output.returncode}}</returncode>
{% if output.output | length < 10000 -%}
<output>
{{ output.output -}}
</output>
{%- else -%}
<warning>
The output of your last command was too long.
Please try a different command that produces less output.
If you're looking at a file you can try use head, tail or sed to view a smaller number of lines selectively.
If you're using grep or find and it produced too much output, you can use a more selective search pattern.
If you really need to see something from the full command's output, you can redirect output to a file and then search in that file.
</warning>
{%- set elided_chars = output.output | length - 10000 -%}
<output_head>
{{ output.output[:5000] }}
</output_head>
<elided_chars>
{{ elided_chars }} characters elided
</elided_chars>
<output_tail>
{{ output.output[-5000:] }}
</output_tail>
{%- endif -%}"#
        .to_string()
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
    DEFAULT_ACTION_REGEX.to_string()
}
fn default_format_error() -> String {
    default_toolcall_format_error_template().to_string()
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
            format_error_template: default_toolcall_format_error_template().to_string(),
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
    client: DefaultClient,
    cost: Arc<Mutex<f64>>,
    n_calls: AtomicU64,
}

/// Mini `LitellmTextbasedModel` (same client; [`ActionMode::TextBased`]).
pub type LitellmTextbasedModel = LitellmModel;

/// Mini `LitellmResponseModel` (same client; [`ApiStyle::Responses`]).
pub type LitellmResponseModel = LitellmModel;

impl LitellmModel {
    pub fn new(mut config: LitellmConfig) -> Result<Self> {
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
        // D274: liter-llm has no built-in OpenRouter provider. Mini's litellm
        // routes `openrouter/<model>` to openrouter.ai/api/v1, strips the prefix
        // and signs with OPENROUTER_API_KEY. Register that route unless the user
        // pointed at a gateway of their own or supplied their own openrouter entry.
        if config.model_name.starts_with("openrouter/")
            && config.base_url.is_none()
            && !config
                .providers
                .as_ref()
                .is_some_and(|p| p.iter().any(|e| e.name == "openrouter"))
        {
            if config.api_key.as_deref().map(str::is_empty).unwrap_or(true) {
                match std::env::var("OPENROUTER_API_KEY") {
                    Ok(key) if !key.is_empty() => config.api_key = Some(key),
                    // Mini's OpenAI SDK raises this before any request is sent.
                    _ => {
                        return Err(BashcrabError::api(
                            "AuthenticationError",
                            "The api_key client option must be set either by passing api_key to \
                             the client or by setting the OPENROUTER_API_KEY environment \
                             variable. You can permanently set your API key with \
                             `bashcrab-extra config set OPENROUTER_API_KEY YOUR_KEY`.",
                        ));
                    }
                }
            }
            config.push_provider(
                "openrouter",
                "https://openrouter.ai/api/v1",
                vec!["openrouter/".into()],
            );
        }
        maybe_load_registry(config.litellm_model_registry.as_deref())?;
        let client = build_liter_client(&config)?;
        Ok(Self {
            config,
            client,
            cost: Arc::new(Mutex::new(0.0)),
            n_calls: AtomicU64::new(0),
        })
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

    fn to_liter_messages(values: Vec<Value>) -> Result<Vec<liter_llm::types::Message>> {
        values
            .into_iter()
            .map(|v| {
                serde_json::from_value(v).map_err(|e| {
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
            if k == "drop_params" || k == "api_base" || k == "api_key" || k == "custom_llm_provider"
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

    async fn chat_once(
        &self,
        messages: Vec<liter_llm::types::Message>,
    ) -> Result<ChatCompletionResponse> {
        let req = ChatCompletionRequest {
            model: self.config.model_name.clone(),
            messages,
            tools: self.bash_tools()?,
            extra_body: self.merge_kwargs_into_extra_body(),
            ..Default::default()
        };
        self.client.chat(req).await.map_err(map_liter_error)
    }

    async fn responses_once(&self, input: Value) -> Result<(ResponseObject, Value)> {
        let req = CreateResponseRequest {
            model: self.config.model_name.clone(),
            input,
            tools: self.response_tools()?,
            extra_body: self.merge_kwargs_into_extra_body(),
            ..Default::default()
        };
        let obj = self
            .client
            .create_response(req)
            .await
            .map_err(map_liter_error)?;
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
        messages: Vec<liter_llm::types::Message>,
    ) -> Result<ChatCompletionResponse> {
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
        let mut cost = 0.0;
        if let Some(u) = usage {
            cost = self.usage_usd(&cost_model, u.prompt_tokens, u.completion_tokens, |m| {
                usage_cost(m, u)
            });
        }
        self.enforce_cost(cost, usage.map(|u| json!(u)))
    }

    fn cost_from_response_usage(
        &self,
        usage: Option<&liter_llm::types::ResponseUsage>,
    ) -> Result<f64> {
        let cost_model = self.cost_model_name().to_string();
        let mut cost = 0.0;
        if let Some(u) = usage {
            cost = self.usage_usd(&cost_model, u.input_tokens, u.output_tokens, |m| {
                completion_cost(m, u.input_tokens, u.output_tokens)
            });
        }
        self.enforce_cost(cost, usage.map(|u| json!(u)))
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
    ) -> f64 {
        resolve_usage_usd(
            self.config.input_cost_per_token,
            self.config.output_cost_per_token,
            model,
            prompt_tokens,
            completion_tokens,
            catalog,
        )
    }

    fn enforce_cost(&self, cost: f64, _usage: Option<Value>) -> Result<f64> {
        if cost <= 0.0 && self.config.cost_tracking == CostTracking::Default {
            // Exact mini `LitellmModel._calculate_cost` wording (D385/D398);
            // mini raises `RuntimeError`, which becomes the exit status.
            let msg = format!(
                "Error calculating cost for model {}: Cost must be > 0.0, got {}, perhaps it's not registered? You can ignore this issue from your config file with cost_tracking: 'ignore_errors' or globally with export MSWEA_COST_TRACKING='ignore_errors'. Alternatively check the 'Cost tracking' section in the documentation at https://klieret.short.gy/mini-local-models.  Still stuck? Please open a github issue at https://github.com/SWE-agent/mini-swe-agent/issues/new/choose!",
                self.config.model_name,
                py_float(cost)
            );
            return Err(BashcrabError::api("RuntimeError", msg));
        }
        Ok(cost.max(0.0))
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
        let liter_msgs = Self::to_liter_messages(prepared).map_err(to_fatal)?;
        let response = self.chat_with_retries(liter_msgs).await.map_err(to_fatal)?;

        let cost = self.finalize_cost_result(self.cost_from_usage(response.usage.as_ref()))?;

        let choice = response.choices.first();
        let provider_message = choice.map(|c| &c.message);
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

        let finish_reason = choice
            .and_then(|c| c.finish_reason.as_ref())
            .map(|f| match f {
                FinishReason::Stop => "stop".to_string(),
                FinishReason::Length => "length".to_string(),
                FinishReason::ToolCalls => "tool_calls".to_string(),
                FinishReason::ContentFilter => "content_filter".to_string(),
                FinishReason::Other => "other".to_string(),
            });

        let response_value = serde_json::to_value(&response).unwrap_or(Value::Null);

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
        if let Some(m) = provider_message {
            if let Ok(Value::Object(map)) = serde_json::to_value(m) {
                for (k, v) in map {
                    if k == "role" || k == "content" {
                        continue;
                    }
                    if !v.is_null() {
                        rest.insert(k, v);
                    }
                }
            }
        }

        Ok(Message {
            role: "assistant".into(),
            content,
            extra: MessageExtra {
                actions: Some(actions),
                cost: Some(cost),
                timestamp: Some(now_secs()),
                response: Some(response_value),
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

fn build_liter_client(config: &LitellmConfig) -> Result<DefaultClient> {
    let api_key = resolve_api_key(config);
    // Retries are owned by `retry_model_request` (mini tenacity), not liter-llm,
    // so the attempt count and backoff match mini exactly. `load_env` lets
    // liter-llm pick the provider-specific key (`OPENAI_API_KEY`,
    // `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, …) when none was configured.
    let mut llm = LlmConfig {
        api_key: Some(api_key),
        timeout_secs: Some(config.timeout_secs),
        max_retries: Some(0),
        model_hint: Some(config.model_name.clone()),
        load_env: Some(true),
        providers: config.providers.clone(),
        ..Default::default()
    };
    if let Some(url) = &config.base_url {
        if !url.is_empty() {
            llm.base_url = Some(url.clone());
        }
    }

    let json = serde_json::to_string(&llm)
        .map_err(|e| BashcrabError::Config(format!("liter-llm config serialize: {e}")))?;
    create_client_from_json(&json).map_err(|e| match e {
        LiterLlmError::Authentication { message, .. } => BashcrabError::api(
            "AuthenticationError",
            format!(
                "{message} You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."
            ),
        ),
        other => BashcrabError::Config(format!("liter-llm client: {other}")),
    })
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

fn map_liter_error(err: LiterLlmError) -> BashcrabError {
    match &err {
        LiterLlmError::Authentication { message, .. } => {
            // Mini appends this hint to `AuthenticationError.message` (D396/D409).
            BashcrabError::api(
                "AuthenticationError",
                format!(
                    "{message} You can permanently set your API key with `bashcrab-extra config set KEY VALUE`."
                ),
            )
        }
        LiterLlmError::ContextWindowExceeded { message, .. } => {
            BashcrabError::api("ContextWindowExceededError", message.clone())
        }
        LiterLlmError::NotFound { message, .. } => {
            BashcrabError::api("NotFoundError", message.clone())
        }
        LiterLlmError::BadRequest {
            message, status, ..
        } => match status {
            422 => BashcrabError::api("UnsupportedParamsError", message.clone()),
            403 => BashcrabError::api("PermissionDeniedError", message.clone()),
            _ => BashcrabError::api("BadRequestError", message.clone()),
        },
        LiterLlmError::RateLimited { .. } => {
            BashcrabError::api("RateLimitError", "Rate limit exceeded")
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
            BashcrabError::api(class, message.clone())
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
        let mut map = HashMap::new();
        map.insert(
            "model_name".into(),
            Value::String(self.config.model_name.clone()),
        );
        map.insert(
            "action_regex".into(),
            Value::String(self.config.action_regex.clone()),
        );
        map
    }

    fn serialize_info(&self) -> Value {
        let model_type = match (self.config.api_style, self.config.action_mode) {
            (ApiStyle::Responses, _) => "bashcrab::model::LitellmResponseModel",
            (_, ActionMode::TextBased) => "bashcrab::model::LitellmTextbasedModel",
            _ => "bashcrab::model::LitellmModel",
        };
        json!({
            "model": self.config,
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
    fn d385_registered_price_table_overrides_catalog() {
        crate::model::cost_registry::register_model_registry_json(
            r#"{"d385-override/example":{"input_cost_per_token":3e-6,"output_cost_per_token":9e-6}}"#,
        )
        .unwrap();
        let cost = resolve_usage_usd(None, None, "d385-override/example", 1_000, 0, |_| {
            Some(999.0)
        });
        assert!((cost - 1_000.0 * 3e-6).abs() < 1e-12);
        let explicit =
            resolve_usage_usd(Some(1.0), Some(1.0), "d385-override/example", 2, 0, |_| {
                Some(999.0)
            });
        assert!((explicit - 2.0).abs() < 1e-12);
        let unknown = resolve_usage_usd(None, None, "not-in-table-or-catalog", 10, 10, |_| None);
        assert_eq!(unknown, 0.0);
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
        assert!(cost > 0.0, "deepseek-chat cost {cost}");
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
                        "Error calculating cost for model bashcrab/definitely-not-a-model: Cost must be > 0.0, got 0.0, perhaps it's not registered?"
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
        assert_eq!(route.base_url, "https://openrouter.ai/api/v1");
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
        let err = map_liter_error(LiterLlmError::BadRequest {
            message: "bad".into(),
            status: 400,
            upstream: None,
        });
        assert!(matches!(&err, BashcrabError::Api { class, .. } if class == "BadRequestError"));
        assert!(is_retryable(&err), "HTTP 400 must be retried like mini");

        let err = map_liter_error(LiterLlmError::Authentication {
            message: "no key".into(),
            status: 401,
            upstream: None,
        });
        match err {
            BashcrabError::Api { class, message } => {
                assert_eq!(class, "AuthenticationError");
                assert!(message.contains("bashcrab-extra config set KEY VALUE"));
            }
            other => panic!("expected AuthenticationError, got {other:?}"),
        }
    }

    #[test]
    fn default_is_toolcalling_chat() {
        let c = LitellmConfig::default();
        assert_eq!(c.action_mode, ActionMode::ToolCalling);
        assert_eq!(c.api_style, ApiStyle::ChatCompletions);
        assert!(c.base_url.is_none());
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
