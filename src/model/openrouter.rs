//! OpenAI-compatible chat completions + Responses API clients (OpenRouter-first).

use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::anthropic_utils::reorder_anthropic_thinking_blocks;
use crate::model::cache_control::{auto_cache_control_for_model, set_cache_control};
use crate::model::cost_registry::{lookup_registry_prices, register_model_registry_file};
use crate::model::format_chat_message;
use crate::model::global_stats::global_model_stats;
use crate::model::multimodal::expand_multimodal_content;
use crate::model::parse::{parse_actions, DEFAULT_ACTION_REGEX};
use crate::model::response_api::{
    bash_tool_response_api, finish_reason_from_responses_api, format_response_message,
    format_response_observation_messages, message_from_responses_body,
    parse_toolcall_actions_response, prepare_responses_input,
};
use crate::model::retry::{backoff_duration, retry_stop_after_attempt};
use crate::model::toolcall::{
    bash_tool, default_toolcall_format_error_template, format_toolcall_observation_messages,
    parse_toolcall_actions, ToolCallRef,
};
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra, Model};
use crate::template::strict_env;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{debug, warn};

const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
const PORTKEY_BASE_URL: &str = "https://api.portkey.ai/v1";
const REQUESTY_BASE_URL: &str = "https://router.requesty.ai/v1";
const DEFAULT_MAX_RETRIES: u32 = 10;

/// How to handle missing / zero cost from the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CostTracking {
    #[default]
    Default,
    IgnoreErrors,
}

/// Chat Completions vs Responses API (G11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApiStyle {
    #[default]
    ChatCompletions,
    Responses,
}

/// HTTP auth / header flavour (G32).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    OpenRouter,
    Portkey,
    Requesty,
    /// Generic OpenAI-compatible (LiteLLM proxy, hosted_vllm, etc.).
    Generic,
}

/// How actions are extracted from model responses (G10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ActionMode {
    /// Send `tools=[BASH_TOOL]` and parse `message.tool_calls` (mini default).
    #[default]
    ToolCalling,
    /// Parse fenced bash blocks via `action_regex`.
    TextBased,
}

impl ActionMode {
    /// Map chat-style model classes to action mode. Prefer [`crate::model::ModelClass`] for full routing.
    pub fn from_model_class(class: Option<&str>) -> std::result::Result<Self, String> {
        match class.map(str::trim).filter(|s| !s.is_empty()) {
            None
            | Some("openrouter")
            | Some("OpenRouterModel")
            | Some("litellm")
            | Some("LitellmModel")
            | Some("portkey")
            | Some("PortkeyModel")
            | Some("requesty")
            | Some("RequestyModel")
            | Some("openrouter_response")
            | Some("OpenRouterResponseModel")
            | Some("litellm_response")
            | Some("LitellmResponseModel")
            | Some("portkey_response")
            | Some("PortkeyResponseAPIModel") => Ok(Self::ToolCalling),
            Some("openrouter_textbased")
            | Some("OpenRouterTextbasedModel")
            | Some("litellm_textbased")
            | Some("LitellmTextbasedModel")
            | Some("deterministic")
            | Some("DeterministicModel")
            | Some("roulette")
            | Some("RouletteModel")
            | Some("interleaving")
            | Some("InterleavingModel") => Ok(Self::TextBased),
            Some(other) => Err(format!(
                "unknown model_class '{other}' (available: openrouter, openrouter_textbased, \
                 openrouter_response, litellm, litellm_textbased, litellm_response, \
                 portkey, portkey_response, requesty, deterministic, roulette, interleaving)"
            )),
        }
    }
}

/// Configuration for [`OpenRouterModel`] and provider siblings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenRouterConfig {
    pub model_name: String,
    #[serde(default = "default_base_url")]
    pub base_url: String,
    /// Never serialised into trajectories (G06).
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
    /// Base backoff between retries in milliseconds (tests may set low; prod uses G34).
    #[serde(default = "default_initial_backoff_ms")]
    pub initial_backoff_ms: u64,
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
    #[serde(default)]
    pub provider: ProviderKind,
    /// Portkey provider hint when no virtual key (e.g. `openai`, `anthropic`).
    #[serde(default)]
    pub portkey_provider: Option<String>,
    /// LiteLLM-compatible cost registry path (Portkey / local models).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub litellm_model_registry: Option<std::path::PathBuf>,
    /// Override model id used only for cost lookup.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub litellm_model_name_override: String,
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

fn default_base_url() -> String {
    DEFAULT_BASE_URL.to_string()
}
fn default_action_regex() -> String {
    DEFAULT_ACTION_REGEX.to_string()
}
fn default_format_error() -> String {
    default_toolcall_format_error_template().to_string()
}
fn default_max_retries() -> u32 {
    DEFAULT_MAX_RETRIES
}
fn default_timeout_secs() -> u64 {
    60
}
fn default_initial_backoff_ms() -> u64 {
    500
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

impl Default for OpenRouterConfig {
    fn default() -> Self {
        Self {
            model_name: "anthropic/claude-sonnet-4.5".into(),
            base_url: default_base_url(),
            api_key: None,
            model_kwargs: HashMap::new(),
            action_regex: default_action_regex(),
            format_error_template: default_toolcall_format_error_template().to_string(),
            observation_template: default_observation(),
            cost_tracking: default_cost_tracking(),
            max_retries: default_max_retries(),
            timeout_secs: default_timeout_secs(),
            initial_backoff_ms: default_initial_backoff_ms(),
            input_cost_per_token: None,
            output_cost_per_token: None,
            action_mode: ActionMode::ToolCalling,
            set_cache_control: None,
            multimodal_regex: String::new(),
            api_style: ApiStyle::ChatCompletions,
            provider: ProviderKind::OpenRouter,
            portkey_provider: None,
            litellm_model_registry: std::env::var("LITELLM_MODEL_REGISTRY_PATH")
                .ok()
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from),
            litellm_model_name_override: String::new(),
        }
    }
}

/// OpenRouter / OpenAI-compatible / Portkey / Requesty model client.
pub struct OpenRouterModel {
    config: OpenRouterConfig,
    client: reqwest::Client,
    cost: Arc<Mutex<f64>>,
    n_calls: AtomicU64,
}

impl OpenRouterModel {
    pub fn new(config: OpenRouterConfig) -> Result<Self> {
        if let Some(path) = config.litellm_model_registry.as_deref() {
            if path.is_file() {
                register_model_registry_file(path).map_err(BashcrabError::Config)?;
            }
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_secs))
            .build()
            .map_err(BashcrabError::Http)?;
        Ok(Self {
            config,
            client,
            cost: Arc::new(Mutex::new(0.0)),
            n_calls: AtomicU64::new(0),
        })
    }

    pub fn config(&self) -> &OpenRouterConfig {
        &self.config
    }

    fn api_key(&self) -> Result<String> {
        if let Some(k) = &self.config.api_key {
            if !k.is_empty() {
                return Ok(k.clone());
            }
        }
        match self.config.provider {
            ProviderKind::Portkey => std::env::var("PORTKEY_API_KEY").map_err(|_| {
                BashcrabError::Auth(
                    "Portkey API key is required. Set it via the PORTKEY_API_KEY environment variable. You can permanently set it with `mini-extra config set PORTKEY_API_KEY YOUR_KEY`."
                        .into(),
                )
            }),
            ProviderKind::Requesty => std::env::var("REQUESTY_API_KEY").map_err(|_| {
                BashcrabError::Auth(
                    "REQUESTY_API_KEY not set. Export it or put api_key in the model config. You can permanently set your API key with `mini-extra config set REQUESTY_API_KEY YOUR_KEY`.".into(),
                )
            }),
            ProviderKind::OpenRouter | ProviderKind::Generic => std::env::var("OPENROUTER_API_KEY")
                .or_else(|_| std::env::var("OPENAI_API_KEY"))
                .map_err(|_| {
                    BashcrabError::Auth(
                        "OPENROUTER_API_KEY not set. Export it or put api_key in the model config. You can permanently set your API key with `mini-extra config set OPENROUTER_API_KEY YOUR_KEY`."
                            .into(),
                    )
                }),
        }
    }

    fn endpoint_url(&self) -> String {
        // D278: model_kwargs.api_base overrides configured base_url.
        let base = self
            .config
            .model_kwargs
            .get("api_base")
            .and_then(|v| v.as_str())
            .unwrap_or(self.config.base_url.as_str())
            .trim_end_matches('/');
        if base.ends_with("/chat/completions") || base.ends_with("/responses") {
            return base.to_string();
        }
        match self.config.api_style {
            ApiStyle::ChatCompletions => format!("{base}/chat/completions"),
            ApiStyle::Responses => format!("{base}/responses"),
        }
    }

    /// Effective OpenAI-compatible base after `model_kwargs.api_base` (D278).
    pub fn effective_base_url(&self) -> String {
        self.config
            .model_kwargs
            .get("api_base")
            .and_then(|v| v.as_str())
            .unwrap_or(self.config.base_url.as_str())
            .trim_end_matches('/')
            .to_string()
    }

    /// `custom_llm_provider` from model_kwargs when present (D278).
    pub fn custom_llm_provider(&self) -> Option<&str> {
        self.config
            .model_kwargs
            .get("custom_llm_provider")
            .and_then(|v| v.as_str())
    }

    fn apply_auth_headers(
        &self,
        mut req: reqwest::RequestBuilder,
        key: &str,
    ) -> reqwest::RequestBuilder {
        match self.config.provider {
            ProviderKind::Portkey => {
                req = req.header("x-portkey-api-key", key);
                if let Ok(vk) = std::env::var("PORTKEY_VIRTUAL_KEY") {
                    if !vk.is_empty() {
                        req = req.header("x-portkey-virtual-key", vk);
                    }
                } else if let Some(p) = &self.config.portkey_provider {
                    req = req.header("x-portkey-provider", p);
                }
                req.header("Authorization", format!("Bearer {key}"))
            }
            ProviderKind::Requesty => req
                .header("Authorization", format!("Bearer {key}"))
                .header(
                    "HTTP-Referer",
                    "https://github.com/SWE-agent/mini-swe-agent",
                )
                .header("X-Title", "mini-swe-agent"),
            ProviderKind::OpenRouter => req
                .header("Authorization", format!("Bearer {key}"))
                .header(
                    "HTTP-Referer",
                    "https://github.com/SWE-agent/mini-swe-agent",
                )
                .header("X-Title", "mini-swe-agent"),
            ProviderKind::Generic => req.header("Authorization", format!("Bearer {key}")),
        }
    }

    /// Strip `extra`, expand multimodal on prepare path, reorder thinking, cache control.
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
        // G13: auto cache control for Claude-family when unset.
        let mode = auto_cache_control_for_model(
            &self.config.model_name,
            self.config.set_cache_control.as_deref(),
        );
        set_cache_control(prepared, mode.as_deref()).map_err(BashcrabError::Model)
    }

    async fn request_once(&self, input: &[Value]) -> Result<Value> {
        let key = self.api_key()?;
        let mut body = match self.config.api_style {
            ApiStyle::ChatCompletions => {
                let mut body = json!({
                    "model": self.config.model_name,
                    "messages": input,
                });
                if self.config.provider == ProviderKind::OpenRouter {
                    if let Value::Object(map) = &mut body {
                        map.insert("usage".into(), json!({ "include": true }));
                    }
                }
                if let Value::Object(map) = &mut body {
                    if self.config.action_mode == ActionMode::ToolCalling {
                        map.insert("tools".into(), json!([bash_tool()]));
                    }
                }
                body
            }
            ApiStyle::Responses => {
                json!({
                    "model": self.config.model_name,
                    "input": input,
                    "tools": [bash_tool_response_api()],
                })
            }
        };
        if let Value::Object(map) = &mut body {
            for (k, v) in &self.config.model_kwargs {
                // D278: routing knobs, not body fields.
                if k == "drop_params" || k == "api_base" || k == "custom_llm_provider" {
                    continue;
                }
                map.insert(k.clone(), v.clone());
            }
        }

        let req = self
            .client
            .post(self.endpoint_url())
            .header("Content-Type", "application/json");
        let req = self.apply_auth_headers(req, &key);
        let resp = req.json(&body).send().await?;

        let status = resp.status();
        let text = resp.text().await?;
        let code = status.as_u16();

        // G02 / G34: abort immediately on non-retryable client errors
        // (align with parity-live #10: 400/401/403/404/422 never retry).
        if code == 401 || code == 403 {
            let hint = match self.config.provider {
                ProviderKind::Portkey => {
                    " You can permanently set your API key with `mini-extra config set PORTKEY_API_KEY YOUR_KEY`."
                }
                ProviderKind::Requesty => {
                    " You can permanently set your API key with `mini-extra config set REQUESTY_API_KEY YOUR_KEY`."
                }
                ProviderKind::OpenRouter => {
                    " You can permanently set your API key with `mini-extra config set OPENROUTER_API_KEY YOUR_KEY`."
                }
                ProviderKind::Generic => {
                    " You can permanently set your API key with `mini-extra config set KEY VALUE`."
                }
            };
            return Err(BashcrabError::Auth(format!(
                "Authentication failed. {hint}"
            )));
        }
        let lower = text.to_lowercase();
        if lower.contains("context length")
            || lower.contains("context_length")
            || lower.contains("maximum context")
            || lower.contains("context window")
        {
            return Err(BashcrabError::Model(format!(
                "ContextWindowExceeded ({status}): {text}"
            )));
        }
        // Retry only 408, 429, and 5xx (plus transport errors in is_retryable).
        if code == 429 {
            return Err(BashcrabError::Model(
                "retryable HTTP 429: Rate limit exceeded".into(),
            ));
        }
        if code == 408 || status.is_server_error() {
            return Err(BashcrabError::Model(format!(
                "retryable HTTP {code}: {text}"
            )));
        }
        if code == 404 {
            return Err(BashcrabError::Model(format!("NotFound ({status}): {text}")));
        }
        if matches!(code, 400 | 422) || status.is_client_error() {
            // Invalid model id, bad request, etc. — never retry.
            return Err(BashcrabError::Model(format!(
                "ClientError HTTP {code}: {text}"
            )));
        }
        if !status.is_success() {
            return Err(BashcrabError::Model(format!("HTTP {code}: {text}")));
        }

        serde_json::from_str(&text)
            .map_err(|e| BashcrabError::Model(format!("invalid JSON response: {e}; body={text}")))
    }

    fn is_retryable(err: &BashcrabError) -> bool {
        match err {
            BashcrabError::Auth(_) => false,
            BashcrabError::Other(s) if s == "interrupted" => false,
            BashcrabError::Model(s) => {
                // Only explicit retryable marker (408/429/5xx). Never substring-match bare "400".
                if let Some(code) = Self::http_code_from_error(s) {
                    return matches!(code, 408 | 429 | 500..=599);
                }
                s.to_lowercase().contains("retryable")
            }
            // Transport / network failures are retryable.
            BashcrabError::Http(_) => true,
            _ => false,
        }
    }

    fn http_code_from_error(s: &str) -> Option<u16> {
        // Prefer "retryable HTTP NNN" / "ClientError HTTP NNN" / "HTTP NNN"
        for prefix in [
            "retryable HTTP ",
            "ClientError HTTP ",
            "NotFound (",
            "HTTP ",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(code) = digits.parse() {
                    return Some(code);
                }
            }
        }
        // Fallback: first 3-digit token after "HTTP"
        if let Some(idx) = s.find("HTTP ") {
            let rest = &s[idx + 5..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            return digits.parse().ok();
        }
        None
    }

    async fn request_with_retries(&self, messages: &[Value]) -> Result<Value> {
        let max_retries = retry_stop_after_attempt(self.config.max_retries);
        let mut attempt = 0u32;
        loop {
            tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => {
                    return Err(BashcrabError::Other("interrupted".into()));
                }
                result = self.request_once(messages) => {
                    match result {
                        Ok(v) => return Ok(v),
                        Err(e) if !Self::is_retryable(&e) => return Err(e),
                        Err(e) if attempt + 1 >= max_retries => return Err(e),
                        Err(e) => {
                            attempt += 1;
                            let backoff = backoff_duration(attempt, self.config.initial_backoff_ms);
                            warn!(attempt, ?backoff, error = %e, "model request failed; retrying");
                            tokio::select! {
                                _ = tokio::signal::ctrl_c() => {
                                    return Err(BashcrabError::Other("interrupted".into()));
                                }
                                _ = tokio::time::sleep(backoff) => {}
                            }
                        }
                    }
                }
            }
        }
    }

    fn extract_cost(&self, response: &Value) -> Result<f64> {
        let usage = response.get("usage");
        let mut cost = usage
            .and_then(|u| u.get("cost"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if cost <= 0.0 {
            let prompt = response
                .pointer("/usage/prompt_tokens")
                .or_else(|| response.pointer("/usage/input_tokens"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let completion = response
                .pointer("/usage/completion_tokens")
                .or_else(|| response.pointer("/usage/output_tokens"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let prices = match (
                self.config.input_cost_per_token,
                self.config.output_cost_per_token,
            ) {
                (Some(i), Some(o)) => Some((i, o)),
                _ => {
                    let cost_model = if self.config.litellm_model_name_override.is_empty() {
                        self.config.model_name.as_str()
                    } else {
                        self.config.litellm_model_name_override.as_str()
                    };
                    lookup_registry_prices(cost_model)
                }
            };
            if let Some((in_p, out_p)) = prices {
                cost = prompt * in_p + completion * out_p;
            }
        }
        if cost <= 0.0 && self.config.cost_tracking == CostTracking::Default {
            let msg = match self.config.provider {
                ProviderKind::OpenRouter => format!(
                    "No valid cost information available from OpenRouter API for model {}: \
                     Usage {:?}, cost {cost}. Cost must be > 0.0. Set cost_tracking: 'ignore_errors' \
                     in your config file or export MSWEA_COST_TRACKING='ignore_errors' to ignore cost \
                     tracking errors (for example for free/local models), more information at \
                     https://klieret.short.gy/mini-local-models for more details. Still stuck? Please \
                     open a github issue at https://github.com/SWE-agent/mini-swe-agent/issues/new/choose!",
                    self.config.model_name, usage
                ),
                _ => format!(
                    "Error calculating cost for model {}: cost must be > 0.0, got {cost}, usage={usage:?}, \
                     perhaps it's not registered? You can ignore this issue from your config file with \
                     cost_tracking: 'ignore_errors' or globally with export MSWEA_COST_TRACKING='ignore_errors'. \
                     Alternatively check the 'Cost tracking' section in the documentation at \
                     https://klieret.short.gy/mini-local-models. Still stuck? Please open a github issue at \
                     https://github.com/SWE-agent/mini-swe-agent/issues/new/choose!",
                    self.config.model_name
                ),
            };
            return Err(BashcrabError::Model(msg));
        }
        Ok(cost.max(0.0))
    }

    fn to_fatal(err: BashcrabError) -> AgentFlowError {
        let (status, msg) = match &err {
            BashcrabError::Auth(s) => ("AuthenticationError", s.clone()),
            BashcrabError::Other(s) if s == "interrupted" => ("KeyboardInterrupt", s.clone()),
            BashcrabError::Model(s) if s.contains("ContextWindowExceeded") => {
                ("ContextWindowExceeded", s.clone())
            }
            BashcrabError::Model(s) if s.contains("NotFound") => ("NotFound", s.clone()),
            other => ("ModelError", other.to_string()),
        };
        AgentFlowError::fatal(status, msg.clone(), msg)
    }

    async fn query_chat(
        &self,
        messages: &[Message],
    ) -> std::result::Result<Message, AgentFlowError> {
        let prepared = self
            .prepare_chat_messages(messages)
            .map_err(Self::to_fatal)?;
        let response = self
            .request_with_retries(&prepared)
            .await
            .map_err(Self::to_fatal)?;
        let cost = self.finalize_cost(&response)?;
        let choice = response
            .pointer("/choices/0")
            .cloned()
            .unwrap_or(Value::Null);
        let provider_message = choice.get("message").cloned().unwrap_or(Value::Null);
        let content =
            MessageContent::from_value(provider_message.get("content").unwrap_or(&Value::Null));
        let content_text = content
            .as_ref()
            .map(|c| c.as_cow().into_owned())
            .unwrap_or_default();
        let finish_reason = choice
            .get("finish_reason")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let actions = match self.config.action_mode {
            ActionMode::ToolCalling => {
                let tool_calls: Vec<ToolCallRef> = provider_message
                    .get("tool_calls")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(ToolCallRef::from_value).collect())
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
        let mut rest = HashMap::new();
        if let Value::Object(map) = &provider_message {
            for (k, v) in map {
                if k == "role" || k == "content" {
                    continue;
                }
                rest.insert(k.clone(), v.clone());
            }
        }

        let actions = match actions {
            Ok(a) => a,
            Err(mut err) => {
                // G12 / D462: keep the assistant turn (incl. reasoning fields) in
                // history, and persist the full response on the FormatError message.
                let assistant = Message {
                    role: "assistant".into(),
                    content: content.clone(),
                    extra: MessageExtra {
                        cost: Some(cost),
                        timestamp: Some(now_secs()),
                        response: Some(response.clone()),
                        ..MessageExtra::default()
                    },
                    rest: rest.clone(),
                };
                if let AgentFlowError::Format { messages } = &mut err {
                    if let Some(m) = messages.first_mut() {
                        m.extra.response = Some(response.clone());
                        m.extra.cost = Some(cost);
                    }
                    messages.insert(0, assistant);
                }
                return Err(err);
            }
        };

        debug!(n_actions = actions.len(), cost, "model query ok");

        Ok(Message {
            role: "assistant".into(),
            content,
            extra: MessageExtra {
                actions: Some(actions),
                cost: Some(cost),
                timestamp: Some(now_secs()),
                response: Some(response),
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
        let response = self
            .request_with_retries(&prepared)
            .await
            .map_err(Self::to_fatal)?;
        let cost = self.finalize_cost(&response)?;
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
        debug!(n_actions = actions.len(), cost, "responses query ok");
        Ok(message_from_responses_body(response, actions, cost))
    }

    fn finalize_cost(&self, response: &Value) -> std::result::Result<f64, AgentFlowError> {
        let cost = match self.extract_cost(response) {
            Ok(c) => c,
            Err(e) if self.config.cost_tracking == CostTracking::IgnoreErrors => {
                warn!(error = %e, "cost extraction failed; using 0 (ignore_errors)");
                0.0
            }
            Err(e) => return Err(Self::to_fatal(e)),
        };
        // Record under async lock in query; here we only compute.
        Ok(cost)
    }
}

#[async_trait]
impl Model for OpenRouterModel {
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
        let model_type = match (
            self.config.provider,
            self.config.api_style,
            self.config.action_mode,
        ) {
            (ProviderKind::Portkey, ApiStyle::Responses, _) => {
                "minisweagent.models.portkey_response_model.PortkeyResponseAPIModel"
            }
            (ProviderKind::Portkey, _, _) => "minisweagent.models.portkey_model.PortkeyModel",
            (ProviderKind::Requesty, _, _) => "minisweagent.models.requesty_model.RequestyModel",
            (ProviderKind::Generic, ApiStyle::Responses, _) => {
                "minisweagent.models.litellm_response_model.LitellmResponseModel"
            }
            (ProviderKind::Generic, _, ActionMode::TextBased) => {
                "minisweagent.models.litellm_model.LitellmTextbasedModel"
            }
            (ProviderKind::Generic, _, _) => "minisweagent.models.litellm_model.LitellmModel",
            (_, ApiStyle::Responses, _) => {
                "minisweagent.models.openrouter_response_model.OpenRouterResponseModel"
            }
            (_, _, ActionMode::TextBased) => {
                "minisweagent.models.openrouter_model.OpenRouterTextbasedModel"
            }
            _ => "minisweagent.models.openrouter_model.OpenRouterModel",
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

fn now_secs() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Default base URL for a provider kind.
pub fn default_base_url_for(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::OpenRouter => DEFAULT_BASE_URL,
        ProviderKind::Portkey => PORTKEY_BASE_URL,
        ProviderKind::Requesty => REQUESTY_BASE_URL,
        ProviderKind::Generic => DEFAULT_BASE_URL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_loads() {
        let c = OpenRouterConfig::default();
        assert!(c.action_regex.contains("mswea_bash_command"));
        assert_eq!(c.api_style, ApiStyle::ChatCompletions);
    }
}
