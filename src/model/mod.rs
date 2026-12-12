//! Model layer: chat completions clients and action parsing.

mod anthropic_utils;
mod cache_control;
mod global_stats;
mod multimodal;
mod openrouter;
mod parse;
mod toolcall;

pub use anthropic_utils::reorder_anthropic_thinking_blocks;

pub use cache_control::{auto_cache_control_for_model, set_cache_control};
pub use global_stats::{global_model_stats, GlobalModelStats};
pub use multimodal::expand_multimodal_content;
pub use openrouter::{ActionMode, CostTracking, OpenRouterConfig, OpenRouterModel};
// Re-export for callers / tests.
pub use parse::{default_format_error_template, parse_actions, DEFAULT_ACTION_REGEX};
pub use toolcall::{
    bash_tool, default_toolcall_format_error_template, parse_toolcall_actions, ToolCallRef,
};

use crate::error::{AgentFlowError, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// A single chat message in the linear agent history.
///
/// Compatible with mini-swe-agent / OpenAI chat format, plus an `extra` field
/// for harness metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "MessageExtra::is_empty")]
    pub extra: MessageExtra,
    /// Passthrough for provider-specific fields (tool_calls, etc.).
    #[serde(flatten)]
    pub rest: HashMap<String, Value>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    pub fn exit(
        content: impl Into<String>,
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

    pub fn content_str(&self) -> &str {
        self.content.as_deref().unwrap_or("")
    }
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
            content: Some(content.into()),
            extra: MessageExtra::default(),
            rest: HashMap::new(),
        }
    }

    /// Template variables contributed by the model config.
    fn get_template_vars(&self) -> HashMap<String, Value>;

    /// Serialize model config for trajectory `info.config`.
    fn serialize_info(&self) -> Value;

    /// Cumulative cost tracked by this model instance (if any).
    fn cost(&self) -> f64 {
        0.0
    }
}
