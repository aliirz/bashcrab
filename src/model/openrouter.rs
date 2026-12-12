//! OpenAI-compatible chat completions client (OpenRouter-first).

use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::parse::{default_format_error_template, parse_actions, DEFAULT_ACTION_REGEX};
use crate::model::{CommandOutput, Message, MessageExtra, Model};
use async_trait::async_trait;
use minijinja::Environment as JinjaEnv;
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
    default_format_error_template().to_string()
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
            format_error_template: default_format_error(),
            observation_template: default_observation(),
            cost_tracking: default_cost_tracking(),
            max_retries: default_max_retries(),
            timeout_secs: default_timeout_secs(),
            initial_backoff_ms: default_initial_backoff_ms(),
            input_cost_per_token: None,
            output_cost_per_token: None,
        }
    }
}

/// OpenRouter / OpenAI-compatible chat completions model (text-based actions).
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
    fn prepare_messages(messages: &[Message]) -> Vec<Value> {
        messages
            .iter()
            .filter(|m| m.role != "exit")
            .map(|m| {
                let mut obj = json!({
                    "role": m.role,
                    "content": m.content_str(),
                });
                if let Value::Object(map) = &mut obj {
                    for (k, v) in &m.rest {
                        map.insert(k.clone(), v.clone());
                    }
                }
                obj
            })
            .collect()
    }

    async fn request_once(&self, messages: &[Value]) -> Result<Value> {
        let key = self.api_key()?;
        let mut body = json!({
            "model": self.config.model_name,
            "messages": messages,
            "usage": { "include": true },
        });
        if let Value::Object(map) = &mut body {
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
        // G02 / G34: abort immediately on non-retryable client errors.
        if code == 401 || code == 403 {
            return Err(BashcrabError::Auth(format!(
                "Authentication failed ({status}): {text}"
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
        if code == 408 || code == 429 || status.is_server_error() {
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
            BashcrabError::Model(s) if s.contains("ClientError") => ("ClientError", s.clone()),
            other => ("ModelError", other.to_string()),
        };
        AgentFlowError::fatal(status, msg.clone(), msg)
    }
}

#[async_trait]
impl Model for OpenRouterModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let prepared = Self::prepare_messages(messages);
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

        let choice = response
            .pointer("/choices/0")
            .cloned()
            .unwrap_or(Value::Null);
        let provider_message = choice.get("message").cloned().unwrap_or(Value::Null);
        // mini: `content = message.content or ""` — null becomes empty (G12 / grok reasoning-only).
        let content = match provider_message.get("content") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(""),
            Some(other) => other.as_str().unwrap_or("").to_string(),
        };
        let finish_reason = choice
            .get("finish_reason")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        // Preserve provider fields (reasoning_content, etc.) for round-trip (G12).
        let mut rest = HashMap::new();
        if let Value::Object(map) = &provider_message {
            for (k, v) in map {
                if k == "role" || k == "content" {
                    continue;
                }
                rest.insert(k.clone(), v.clone());
            }
        }

        let assistant_skeleton = Message {
            role: "assistant".into(),
            content: Some(content.clone()),
            extra: MessageExtra {
                cost: Some(cost),
                timestamp: Some(now_secs()),
                response: Some(response.clone()),
                ..MessageExtra::default()
            },
            rest: rest.clone(),
        };

        let actions = match parse_actions(
            &content,
            &self.config.action_regex,
            &self.config.format_error_template,
            finish_reason.as_deref(),
            cost,
        ) {
            Ok(a) => a,
            Err(err) => {
                // Keep the raw assistant message in history before the format-error user msg.
                let mut msgs = vec![assistant_skeleton];
                if let AgentFlowError::Format { messages } = err {
                    for mut m in messages {
                        m.extra.response = Some(response.clone());
                        m.extra.cost = Some(cost);
                        msgs.push(m);
                    }
                }
                return Err(AgentFlowError::Format { messages: msgs });
            }
        };

        debug!(n_actions = actions.len(), cost, "model query ok");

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
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        let mut env = JinjaEnv::new();
        // mini uses output.output[:5000] slicing — enable via custom? minijinja supports slicing on strings
        env.add_template("observation", &self.config.observation_template)?;
        let tmpl = env.get_template("observation")?;

        let mut results = Vec::with_capacity(outputs.len());
        for output in outputs {
            // Observation templates primarily use `output.*`; merge extra vars too.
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
        json!({
            "model": self.config,
            "model_type": "bashcrab::model::OpenRouterModel",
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
