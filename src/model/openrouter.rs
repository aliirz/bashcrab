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
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model_kwargs: HashMap<String, Value>,
    #[serde(default = "default_action_regex")]
    pub action_regex: String,
    #[serde(default = "default_format_error")]
    pub format_error_template: String,
    #[serde(default = "default_observation")]
    pub observation_template: String,
    #[serde(default)]
    pub cost_tracking: CostTracking,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Base backoff between retries in milliseconds (doubles each attempt, capped).
    #[serde(default = "default_initial_backoff_ms")]
    pub initial_backoff_ms: u64,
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
            model_name: "anthropic/claude-sonnet-4".into(),
            base_url: default_base_url(),
            api_key: None,
            model_kwargs: HashMap::new(),
            action_regex: default_action_regex(),
            format_error_template: default_format_error(),
            observation_template: default_observation(),
            cost_tracking: CostTracking::Default,
            max_retries: default_max_retries(),
            timeout_secs: default_timeout_secs(),
            initial_backoff_ms: default_initial_backoff_ms(),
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

        if status.as_u16() == 401 {
            return Err(BashcrabError::Auth(format!(
                "Authentication failed ({status}): {text}"
            )));
        }
        if status.as_u16() == 429 || status.is_server_error() {
            return Err(BashcrabError::Model(format!(
                "retryable HTTP {status}: {text}"
            )));
        }
        if !status.is_success() {
            return Err(BashcrabError::Model(format!("HTTP {status}: {text}")));
        }

        serde_json::from_str(&text)
            .map_err(|e| BashcrabError::Model(format!("invalid JSON response: {e}; body={text}")))
    }

    async fn request_with_retries(&self, messages: &[Value]) -> Result<Value> {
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
                        Err(BashcrabError::Auth(e)) => return Err(BashcrabError::Auth(e)),
                        Err(e) if attempt + 1 >= self.config.max_retries => return Err(e),
                        Err(e) => {
                            attempt += 1;
                            let backoff_ms = self
                                .config
                                .initial_backoff_ms
                                .saturating_mul(1u64 << (attempt - 1).min(5))
                                .min(60_000);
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
        let cost = response
            .pointer("/usage/cost")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if cost <= 0.0 && self.config.cost_tracking == CostTracking::Default {
            // Also accept prompt+completion tokens without dollar cost for non-OpenRouter.
            let has_tokens = response
                .pointer("/usage/total_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                > 0;
            if has_tokens {
                // OpenAI-compatible servers often omit cost; treat as zero when tokens present.
                return Ok(0.0);
            }
            return Err(BashcrabError::Model(format!(
                "No valid cost information from API for model {}: usage={:?}. \
                 Set cost_tracking: ignore_errors in config for free/local models.",
                self.config.model_name,
                response.get("usage")
            )));
        }
        Ok(cost.max(0.0))
    }
}

#[async_trait]
impl Model for OpenRouterModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let prepared = Self::prepare_messages(messages);
        let response = self
            .request_with_retries(&prepared)
            .await
            .map_err(|e| AgentFlowError::user_interruption(e.to_string(), "ModelError"))?;

        let cost = self.extract_cost(&response).unwrap_or_else(|e| {
            warn!(error = %e, "cost extraction failed; using 0");
            0.0
        });
        {
            let mut c = self.cost.lock().await;
            *c += cost;
        }
        self.n_calls.fetch_add(1, Ordering::Relaxed);
        if let Err(msg) = crate::model::stats::global_model_stats().add(cost) {
            return Err(AgentFlowError::limits_exceeded_msg(msg));
        }

        let choice = response
            .pointer("/choices/0")
            .cloned()
            .unwrap_or(Value::Null);
        let content = choice
            .pointer("/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let finish_reason = choice
            .get("finish_reason")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let actions = match parse_actions(
            &content,
            &self.config.action_regex,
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
            rest: HashMap::new(),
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
