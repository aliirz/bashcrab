//! OpenAI-compatible chat completions client (OpenRouter-first).

use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::anthropic_utils::reorder_anthropic_thinking_blocks;
use crate::model::cache_control::{auto_cache_control_for_model, set_cache_control};
use crate::model::global_stats::global_model_stats;
use crate::model::multimodal::expand_multimodal_content;
use crate::model::parse::{parse_actions, DEFAULT_ACTION_REGEX};
use crate::model::toolcall::{
    bash_tool, default_toolcall_format_error_template, format_toolcall_observation_messages,
    parse_toolcall_actions, ToolCallRef,
};
use crate::model::{Action, CommandOutput, Message, MessageExtra, Model};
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
const DEFAULT_MAX_RETRIES: u32 = 10;

/// How to handle missing / zero cost from the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CostTracking {
    #[default]
    Default,
    IgnoreErrors,
}

/// How actions are extracted from model responses (G10).
///
/// Mini v2 default is native tool-calling (`openrouter`). Text fences are
/// `openrouter_textbased`.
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
    pub fn from_model_class(class: Option<&str>) -> std::result::Result<Self, String> {
        match class.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("openrouter") | Some("OpenRouterModel") => Ok(Self::ToolCalling),
            Some("openrouter_textbased")
            | Some("OpenRouterTextbasedModel")
            | Some("litellm_textbased") => Ok(Self::TextBased),
            Some(other) => Err(format!(
                "unknown model_class '{other}' (available: openrouter, openrouter_textbased)"
            )),
        }
    }
}

/// Configuration for [`OpenRouterModel`].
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
    /// Base backoff between retries in milliseconds (doubles each attempt, capped).
    #[serde(default = "default_initial_backoff_ms")]
    pub initial_backoff_ms: u64,
    /// Optional $/token pricing when the provider omits usage.cost (G07).
    #[serde(default)]
    pub input_cost_per_token: Option<f64>,
    #[serde(default)]
    pub output_cost_per_token: Option<f64>,
    /// G10: tool-calling (default) vs text fences.
    #[serde(default)]
    pub action_mode: ActionMode,
    /// G13: `default_end` or unset/null.
    #[serde(default)]
    pub set_cache_control: Option<String>,
    /// G14: empty string disables multimodal expansion.
    #[serde(default)]
    pub multimodal_regex: String,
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
    // Serde default when field omitted; OpenRouterConfig::default uses tool-call template.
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
            model_name: "anthropic/claude-sonnet-4".into(),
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
            // G10: mini v2 default is native tool-calling.
            action_mode: ActionMode::ToolCalling,
            set_cache_control: None,
            multimodal_regex: String::new(),
        }
    }
}

/// OpenRouter / OpenAI-compatible chat completions model.
pub struct OpenRouterModel {
    config: OpenRouterConfig,
    client: reqwest::Client,
    cost: Arc<Mutex<f64>>,
    n_calls: AtomicU64,
}

impl OpenRouterModel {
    pub fn new(config: OpenRouterConfig) -> Result<Self> {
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

    fn api_key(&self) -> Result<String> {
        if let Some(k) = &self.config.api_key {
            if !k.is_empty() {
                return Ok(k.clone());
            }
        }
        std::env::var("OPENROUTER_API_KEY").map_err(|_| {
            BashcrabError::Auth(
                "OPENROUTER_API_KEY not set. Export it or put api_key in the model config.".into(),
            )
        })
    }

    fn chat_url(&self) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        format!("{base}/chat/completions")
    }

    /// Strip `extra` before sending to the API (mini does the same).
    fn prepare_messages(&self, messages: &[Message]) -> Result<Vec<Value>> {
        let mut prepared = Vec::new();
        for m in messages.iter().filter(|m| m.role != "exit") {
            let mut obj = json!({
                "role": m.role,
                "content": m.content_str(),
            });
            if let Value::Object(map) = &mut obj {
                for (k, v) in &m.rest {
                    map.insert(k.clone(), v.clone());
                }
            }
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

    async fn request_once(&self, messages: &[Value]) -> Result<Value> {
        let key = self.api_key()?;
        let mut body = json!({
            "model": self.config.model_name,
            "messages": messages,
            "usage": { "include": true },
        });
        if let Value::Object(map) = &mut body {
            if self.config.action_mode == ActionMode::ToolCalling {
                map.insert("tools".into(), json!([bash_tool()]));
            }
            for (k, v) in &self.config.model_kwargs {
                // drop_params is a litellm concept; skip it for raw HTTP
                if k == "drop_params" {
                    continue;
                }
                map.insert(k.clone(), v.clone());
            }
        }

        let resp = self
            .client
            .post(self.chat_url())
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .header("HTTP-Referer", "https://github.com/aliirz/bashcrab")
            .header("X-Title", "bashcrab")
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        let text = resp.text().await?;

        let code = status.as_u16();
        // G02: 401/403/404 and context-window errors abort immediately (no retry).
        if code == 401 || code == 403 {
            return Err(BashcrabError::Auth(format!(
                "Authentication failed ({status}): {text}"
            )));
        }
        if code == 404 {
            return Err(BashcrabError::Model(format!("NotFound ({status}): {text}")));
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
        if code == 429 || status.is_server_error() {
            return Err(BashcrabError::Model(format!(
                "retryable HTTP {status}: {text}"
            )));
        }
        if !status.is_success() {
            // Other 4xx: abort (do not retry), matching mini's non-retryable client errors.
            return Err(BashcrabError::Model(format!("HTTP {status}: {text}")));
        }

        serde_json::from_str(&text)
            .map_err(|e| BashcrabError::Model(format!("invalid JSON response: {e}; body={text}")))
    }

    fn is_retryable(err: &BashcrabError) -> bool {
        match err {
            BashcrabError::Auth(_) => false,
            BashcrabError::Other(s) if s == "interrupted" => false,
            BashcrabError::Model(s) => {
                let l = s.to_lowercase();
                l.contains("retryable")
                    || l.contains("429")
                    || l.contains("500")
                    || l.contains("502")
                    || l.contains("503")
                    || l.contains("504")
            }
            BashcrabError::Http(_) => true,
            _ => false,
        }
    }

    async fn request_with_retries(&self, messages: &[Value]) -> Result<Value> {
        let max_retries = std::env::var("MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(self.config.max_retries);
        let mut attempt = 0u32;
        loop {
            // Allow Ctrl-C to abort between retries.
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
                            // G34: mini floors ~4s when using default backoff; tests may set a lower initial_backoff_ms.
                            let floor = if self.config.initial_backoff_ms >= 500 {
                                4_000
                            } else {
                                self.config.initial_backoff_ms
                            };
                            let backoff_ms = self
                                .config
                                .initial_backoff_ms
                                .saturating_mul(1u64 << (attempt - 1).min(5))
                                .min(60_000)
                                .max(floor);
                            warn!(attempt, backoff_ms, error = %e, "model request failed; retrying");
                            tokio::select! {
                                _ = tokio::signal::ctrl_c() => {
                                    return Err(BashcrabError::Other("interrupted".into()));
                                }
                                _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                            }
                        }
                    }
                }
            }
        }
    }

    fn extract_cost(&self, response: &Value) -> Result<f64> {
        let mut cost = response
            .pointer("/usage/cost")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if cost <= 0.0 {
            if let (Some(in_p), Some(out_p)) = (
                self.config.input_cost_per_token,
                self.config.output_cost_per_token,
            ) {
                let prompt = response
                    .pointer("/usage/prompt_tokens")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let completion = response
                    .pointer("/usage/completion_tokens")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                cost = prompt * in_p + completion * out_p;
            }
        }
        if cost <= 0.0 && self.config.cost_tracking == CostTracking::Default {
            return Err(BashcrabError::Model(format!(
                "Error calculating cost for model {}: cost must be > 0.0, got {cost}, usage={:?}. \
                 Set cost_tracking: ignore_errors in config or MSWEA_COST_TRACKING=ignore_errors \
                 for free/local models.",
                self.config.model_name,
                response.get("usage")
            )));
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
}

#[async_trait]
impl Model for OpenRouterModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let prepared = self.prepare_messages(messages).map_err(Self::to_fatal)?;
        let response = self
            .request_with_retries(&prepared)
            .await
            .map_err(Self::to_fatal)?;

        let cost = match self.extract_cost(&response) {
            Ok(c) => c,
            Err(e) if self.config.cost_tracking == CostTracking::IgnoreErrors => {
                warn!(error = %e, "cost extraction failed; using 0 (ignore_errors)");
                0.0
            }
            Err(e) => return Err(Self::to_fatal(e)),
        };
        {
            let mut c = self.cost.lock().await;
            *c += cost;
        }
        self.n_calls.fetch_add(1, Ordering::Relaxed);
        if let Err(msg) = global_model_stats().add(cost) {
            return Err(AgentFlowError::fatal("GlobalModelStats", msg.clone(), msg));
        }

        let choice = response
            .pointer("/choices/0")
            .cloned()
            .unwrap_or(Value::Null);
        let provider_message = choice.get("message").cloned().unwrap_or(Value::Null);
        let content = provider_message
            .get("content")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null | Value::Array(_) => String::new(),
                other => other.to_string(),
            })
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
                &content,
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
                        m.extra.response = Some(response.clone());
                        m.extra.cost = Some(cost);
                    }
                }
                return Err(err);
            }
        };

        debug!(n_actions = actions.len(), cost, "model query ok");

        // G12: keep full provider message fields (tool_calls, reasoning, …) in `rest`.
        let mut rest = HashMap::new();
        if let Value::Object(map) = &provider_message {
            for (k, v) in map {
                if k == "role" || k == "content" {
                    continue;
                }
                rest.insert(k.clone(), v.clone());
            }
        }

        Ok(Message {
            role: "assistant".into(),
            content: Some(content),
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

    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        if self.config.action_mode == ActionMode::ToolCalling
            || actions.iter().any(|a| a.tool_call_id.is_some())
        {
            return format_toolcall_observation_messages(
                actions,
                outputs,
                &self.config.observation_template,
                template_vars,
            )
            .map_err(Into::into);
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

            results.push(Message {
                role: "user".into(),
                content: Some(content),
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
            });
        }
        Ok(results)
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
        let model_type = match self.config.action_mode {
            ActionMode::ToolCalling => "bashcrab::model::OpenRouterModel",
            ActionMode::TextBased => "bashcrab::model::OpenRouterTextbasedModel",
        };
        json!({
            "model": self.config,
            "model_type": model_type,
        })
    }

    fn cost(&self) -> f64 {
        // Best-effort non-async read; may be slightly stale.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_loads() {
        let c = OpenRouterConfig::default();
        assert!(c.action_regex.contains("mswea_bash_command"));
    }
}
