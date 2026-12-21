//! Model layer: chat completions clients and action parsing.

mod anthropic_utils;
mod cache_control;
mod chatgpt;
mod conversation;
mod cost_registry;
mod factory;
mod global_stats;
mod litellm;
mod multimodal;
mod openrouter;
mod parse;
mod response_api;
mod retry;
mod roulette;
mod test_models;
mod toolcall;
mod transport;

pub use anthropic_utils::reorder_anthropic_thinking_blocks;

pub use cache_control::{auto_cache_control_for_model, set_cache_control};
pub use factory::{build_model, ModelBuildOpts, ModelClass};
pub use global_stats::{global_model_stats, GlobalModelStats};
pub use litellm::{LitellmConfig, LitellmModel, LitellmResponseModel, LitellmTextbasedModel};
pub use multimodal::expand_multimodal_content;
pub use openrouter::{
    ActionMode, ApiStyle, CostTracking, OpenRouterConfig, OpenRouterModel, ProviderKind,
};
// Message / MessageExtra / MessageContent are defined in this module.
pub use parse::{default_format_error_template, parse_actions, DEFAULT_ACTION_REGEX};
pub use response_api::{
    bash_tool_response_api, finish_reason_from_responses_api, parse_toolcall_actions_response,
};
pub use retry::{
    backoff_duration, is_retryable, retry_model_request, retry_stop_after_attempt,
    wait_exponential_secs,
};
pub use roulette::{InterleavingModel, RouletteModel};
pub use test_models::DeterministicModel;
pub use toolcall::{
    bash_tool, default_toolcall_format_error_template, format_toolcall_observation_messages,
    parse_toolcall_actions, ToolCallRef,
};

use crate::error::{AgentFlowError, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;

/// Message `content` as either a plain string or a list of content blocks (G12).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Blocks(Vec<Value>),
}

impl From<String> for MessageContent {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}

impl From<&str> for MessageContent {
    fn from(s: &str) -> Self {
        Self::Text(s.into())
    }
}

impl MessageContent {
    pub fn from_value(v: &Value) -> Option<Self> {
        match v {
            Value::Null => None,
            Value::String(s) => Some(Self::Text(s.clone())),
            Value::Array(a) => Some(Self::Blocks(a.clone())),
            other => Some(Self::Text(other.to_string())),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(s) => Value::String(s.clone()),
            Self::Blocks(b) => Value::Array(b.clone()),
        }
    }

    pub fn as_cow(&self) -> Cow<'_, str> {
        match self {
            Self::Text(s) => Cow::Borrowed(s),
            Self::Blocks(blocks) => Cow::Owned(blocks_to_display_text(blocks)),
        }
    }
}

fn blocks_to_display_text(blocks: &[Value]) -> String {
    let mut texts = Vec::new();
    for item in blocks {
        if !item.is_object() {
            continue;
        }
        let ty = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if ty == "tool_use" {
            if let Some(input) = item.get("input") {
                if let Some(cmd) = input.get("command").and_then(|c| c.as_str()) {
                    texts.push(format!("```\n{cmd}\n```"));
                } else {
                    texts.push(format!("```\n{input}\n```"));
                }
            }
        } else if ty == "tool_result" {
            if let Some(c) = item.get("content").and_then(|c| c.as_str()) {
                texts.push(c.to_string());
            }
        } else if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
            texts.push(t.to_string());
        }
    }
    texts.join("\n\n")
}

/// A single chat message in the linear agent history.
///
/// Compatible with mini-swe-agent / OpenAI chat format, plus an `extra` field
/// for harness metadata. Responses API turns may use `rest` for `object`/`output`
/// /`type`/`call_id` and leave `role` empty.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub role: String,
    /// Always serialised, including `null` (mini keeps `content: null` for
    /// tool-calling assistant turns).
    #[serde(default)]
    pub content: Option<MessageContent>,
    #[serde(default, skip_serializing_if = "MessageExtra::is_empty")]
    pub extra: MessageExtra,
    /// Passthrough for provider-specific fields (tool_calls, object, output, …).
    #[serde(flatten)]
    pub rest: HashMap<String, Value>,
}

impl Message {
    pub fn system(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn user(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn assistant(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "assistant".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn exit(
        content: impl Into<MessageContent>,
        submission: impl Into<String>,
        exit_status: impl Into<String>,
    ) -> Self {
        Self {
            role: "exit".into(),
            content: Some(content.into()),
            extra: MessageExtra {
                exit_status: Some(exit_status.into()),
                submission: Some(submission.into()),
                ..MessageExtra::default()
            },
            rest: HashMap::new(),
        }
    }

    /// Display / template helper: string content or joined text from blocks.
    pub fn content_str(&self) -> Cow<'_, str> {
        match &self.content {
            Some(c) => c.as_cow(),
            None => {
                // Responses API function_call_output stores text under rest.output
                if let Some(Value::String(s)) = self.rest.get("output") {
                    Cow::Borrowed(s)
                } else if let Some(Value::Array(output)) = self.rest.get("output") {
                    Cow::Owned(extract_response_output_text(output))
                } else {
                    Cow::Borrowed("")
                }
            }
        }
    }

    /// Human-readable message, including Chat Completions / Responses tool calls.
    /// Keep this display projection separate from stored/API message content.
    pub fn get_content_string(&self) -> String {
        let mut parts = Vec::new();
        let content = self.content_str();
        if !content.is_empty() {
            parts.push(content.into_owned());
        }
        if let Some(Value::Array(calls)) = self.rest.get("tool_calls") {
            for call in calls {
                if let Some(arguments) = call.pointer("/function/arguments") {
                    parts.push(tool_arguments_display_text(arguments));
                }
            }
        }
        if self.rest.get("type").and_then(Value::as_str) == Some("function_call") {
            if let Some(arguments) = self.rest.get("arguments") {
                parts.push(tool_arguments_display_text(arguments));
            }
        }
        parts.join("\n\n")
    }

    /// Serialize for API (strip harness `extra`).
    pub fn to_api_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        if !self.role.is_empty() {
            map.insert("role".into(), Value::String(self.role.clone()));
        }
        map.insert(
            "content".into(),
            self.content
                .as_ref()
                .map(MessageContent::to_value)
                .unwrap_or(Value::Null),
        );
        for (k, v) in &self.rest {
            map.insert(k.clone(), v.clone());
        }
        Value::Object(map)
    }
}

/// Replay identical plaintext reasoning once. Keep signed, encrypted, unknown,
/// or different reasoning blocks intact; never trim earlier turns from history.
pub(crate) fn deduplicate_reasoning(message: &mut Value) {
    if message["role"] != "assistant" {
        return;
    }
    let Some(map) = message.as_object_mut() else {
        return;
    };
    let text = map
        .get("reasoning_content")
        .and_then(Value::as_str)
        .or_else(|| map.get("reasoning").and_then(Value::as_str))
        .map(str::to_owned);
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return;
    };
    if map.get("reasoning_content").is_none_or(Value::is_null) {
        map.insert("reasoning_content".into(), Value::String(text.clone()));
    } else if !map["reasoning_content"].is_string() {
        return;
    }
    if map.get("reasoning").and_then(Value::as_str) == Some(&text) {
        map.remove("reasoning");
    }
    let redundant = map
        .get("reasoning_details")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            !blocks.is_empty()
                && blocks.iter().all(|block| {
                    block["type"] == "reasoning.text"
                        && block["format"] == "unknown"
                        && block["text"].is_string()
                        && block.as_object().is_some_and(|fields| {
                            fields.keys().all(|key| {
                                matches!(key.as_str(), "type" | "format" | "index" | "text")
                            })
                        })
                })
                && blocks
                    .iter()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<String>()
                    == text
        });
    if redundant {
        map.remove("reasoning_details");
    }
}

fn tool_arguments_display_text(arguments: &Value) -> String {
    let parsed = arguments
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let arguments = parsed.as_ref().unwrap_or(arguments);
    let text = arguments
        .get("command")
        .and_then(Value::as_str)
        .or_else(|| arguments.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| arguments.to_string());
    format!("```\n{text}\n```")
}

fn extract_response_output_text(output: &[Value]) -> String {
    let mut texts = Vec::new();
    for item in output {
        let ty = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if ty == "message" {
            if let Some(content) = item.get("content").and_then(|c| c.as_array()) {
                for c in content {
                    if let Some(t) = c.get("text").and_then(|t| t.as_str()) {
                        texts.push(t.to_string());
                    }
                }
            }
        } else if ty == "function_call" {
            if let Some(args) = item.get("arguments").and_then(|a| a.as_str()) {
                if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(args) {
                    if let Some(cmd) = m.get("command").and_then(|c| c.as_str()) {
                        texts.push(format!("```\n{cmd}\n```"));
                    }
                }
            }
        }
    }
    texts.join("\n\n")
}

/// Harness metadata attached to messages (mini-swe-agent `extra` field).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<Action>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returncode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception_info: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_actions: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception_str: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceback: Option<String>,
    #[serde(flatten)]
    pub other: HashMap<String, Value>,
}

impl MessageExtra {
    pub fn is_empty(&self) -> bool {
        self.actions.is_none()
            && self.cost.is_none()
            && self.timestamp.is_none()
            && self.response.is_none()
            && self.returncode.is_none()
            && self.raw_output.is_none()
            && self.exception_info.is_none()
            && self.exit_status.is_none()
            && self.submission.is_none()
            && self.interrupt_type.is_none()
            && self.n_actions.is_none()
            && self.model_response.is_none()
            && self.exception_str.is_none()
            && self.traceback.is_none()
            && self.other.is_empty()
    }
}

/// A parsed bash action to execute.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Action {
    pub command: String,
    /// Present for native tool-calling (G10); omitted for text fences / human cmds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Requested command timeout in seconds; the agent applies its configured cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

/// Result of executing a command in an environment.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CommandOutput {
    pub output: String,
    pub returncode: i32,
    #[serde(default)]
    pub exception_info: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

/// Abstraction over a chat model backend.
#[async_trait]
pub trait Model: Send + Sync {
    /// Query the model with the full message history.
    ///
    /// On success, returns an assistant [`Message`] with parsed `extra.actions`.
    /// On format errors, returns [`AgentFlowError::Format`].
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError>;

    /// Accept a complete prose answer in the interactive coding conversation.
    async fn query_conversation(
        &self,
        messages: &[Message],
    ) -> std::result::Result<Message, AgentFlowError> {
        match self.query(messages).await {
            Err(error @ AgentFlowError::Format { .. }) => conversation::reply(&error).ok_or(error),
            result => result,
        }
    }

    /// Render observation messages from execution outputs.
    ///
    /// `actions` come from the assistant message (`extra.actions`) so tool-calling
    /// models can emit `role=tool` observations with `tool_call_id` (G10).
    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>>;

    /// Format a system/user/etc. message (identity for text-based models).
    fn format_message(&self, role: &str, content: &str) -> Message {
        Message {
            role: role.into(),
            content: Some(MessageContent::Text(content.into())),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    /// Template variables contributed by the model config.
    fn get_template_vars(&self) -> HashMap<String, Value>;

    /// Serialize model config for trajectory `info.config`.
    fn serialize_info(&self) -> Value;

    fn is_chatgpt_plan(&self) -> bool {
        false
    }

    /// Cumulative cost tracked by this model instance (if any).
    fn cost(&self) -> f64 {
        0.0
    }
}

/// Helper used by multimodal format_message paths.
pub(crate) fn message_from_expanded_value(v: Value) -> Message {
    let mut role = String::new();
    let mut content = None;
    let mut rest = HashMap::new();
    if let Value::Object(map) = v {
        for (k, val) in map {
            match k.as_str() {
                "role" => role = val.as_str().unwrap_or("").to_string(),
                "content" => content = MessageContent::from_value(&val),
                "extra" => {}
                _ => {
                    rest.insert(k, val);
                }
            }
        }
    }
    Message {
        role,
        content,
        extra: MessageExtra::default(),
        rest,
    }
}

/// Build `{role, content}` then optionally expand multimodal markers.
pub(crate) fn format_chat_message(role: &str, content: &str, multimodal_regex: &str) -> Message {
    let msg = json!({"role": role, "content": content});
    let msg = if multimodal_regex.is_empty() {
        msg
    } else {
        expand_multimodal_content(msg, multimodal_regex)
            .unwrap_or_else(|_| json!({"role": role, "content": content}))
    };
    message_from_expanded_value(msg)
}

/// Keep accounting/finish metadata without duplicating the assistant payload
/// already stored on the trajectory message. Format errors keep their raw reply.
pub(crate) fn chat_response_metadata(mut response: Value) -> Value {
    if let Some(choices) = response.get_mut("choices").and_then(Value::as_array_mut) {
        for choice in choices {
            if let Some(choice) = choice.as_object_mut() {
                choice.remove("message");
            }
        }
    }
    response
}
