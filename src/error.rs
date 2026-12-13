//! Error types for bashcrab.
//!
//! Agent-flow interrupts mirror mini-swe-agent's exception hierarchy:
//! [`AgentFlowError`] carries one or more messages to append to the history.

use crate::model::Message;
use thiserror::Error;

/// Top-level library error.
#[derive(Debug, Error)]
pub enum BashcrabError {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Http(#[from] reqwest::Error),

    #[error(transparent)]
    Yaml(#[from] serde_yaml::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Template(#[from] minijinja::Error),

    #[error("config error: {0}")]
    Config(String),

    #[error("model error: {0}")]
    Model(String),

    /// A model/provider failure with the mini exception class it maps to.
    /// `class` becomes the trajectory `exit_status`; `message` becomes the
    /// exit message (`str(e)` in mini).
    #[error("{message}")]
    Api { class: String, message: String },

    /// Portkey SDK status/connection failure. The class/message are what
    /// `portkey_ai` raised, and unlike litellm's abort list every SDK failure
    /// here is retried by mini's Portkey tenacity loop.
    #[error("{message}")]
    PortkeyApi { class: String, message: String },

    #[error("environment error: {0}")]
    Environment(String),

    #[error("authentication failed: {0}")]
    Auth(String),

    #[error("{name}: {message}")]
    Uncaught { name: String, message: String },

    #[error("{0}")]
    Other(String),
}

impl BashcrabError {
    /// Build a provider/API error carrying a mini exception class name.
    pub fn api(class: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Api {
            class: class.into(),
            message: message.into(),
        }
    }

    /// Build a retryable Portkey SDK error carrying its exception class name.
    pub fn portkey_api(class: impl Into<String>, message: impl Into<String>) -> Self {
        Self::PortkeyApi {
            class: class.into(),
            message: message.into(),
        }
    }
}

/// Interruptions to the agent loop that carry messages to append.
///
/// Mirrors mini-swe-agent's `InterruptAgentFlow` and subclasses.
#[derive(Debug, Error)]
pub enum AgentFlowError {
    /// Model response was not exactly one bash action.
    #[error("format error")]
    Format { messages: Vec<Message> },

    /// Agent finished via the completion sentinel.
    #[error("submitted")]
    Submitted { messages: Vec<Message> },

    /// Step or cost limit exceeded.
    #[error("limits exceeded")]
    LimitsExceeded { messages: Vec<Message> },

    /// Wall-clock time limit exceeded.
    #[error("time exceeded")]
    TimeExceeded { messages: Vec<Message> },

    /// User interrupted / rejected / added a new task.
    #[error("user interruption")]
    UserInterruption { messages: Vec<Message> },

    /// Fatal error (auth, exhausted retries, template, …): append exit message and stop.
    #[error("fatal agent error")]
    Fatal { messages: Vec<Message> },
}

impl AgentFlowError {
    /// Messages that should be appended to the conversation.
    pub fn messages(&self) -> &[Message] {
        match self {
            Self::Format { messages }
            | Self::Submitted { messages }
            | Self::LimitsExceeded { messages }
            | Self::TimeExceeded { messages }
            | Self::UserInterruption { messages }
            | Self::Fatal { messages } => messages,
        }
    }

    pub fn into_messages(self) -> Vec<Message> {
        match self {
            Self::Format { messages }
            | Self::Submitted { messages }
            | Self::LimitsExceeded { messages }
            | Self::TimeExceeded { messages }
            | Self::UserInterruption { messages }
            | Self::Fatal { messages } => messages,
        }
    }

    /// Whether this error should end the agent loop (after appending messages).
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Submitted { .. }
                | Self::LimitsExceeded { .. }
                | Self::TimeExceeded { .. }
                | Self::Fatal { .. }
        )
    }

    pub fn format(message: Message) -> Self {
        Self::Format {
            messages: vec![message],
        }
    }

    pub fn submitted(message: Message) -> Self {
        Self::Submitted {
            messages: vec![message],
        }
    }

    pub fn limits_exceeded() -> Self {
        Self::LimitsExceeded {
            messages: vec![Message::exit("LimitsExceeded", "", "LimitsExceeded")],
        }
    }

    /// Global cost/call limit with the exact mini-compatible message string.
    pub fn limits_exceeded_msg(message: impl Into<String>) -> Self {
        let message = message.into();
        Self::LimitsExceeded {
            messages: vec![Message::exit(message, "", "LimitsExceeded")],
        }
    }

    pub fn time_exceeded() -> Self {
        Self::TimeExceeded {
            messages: vec![Message::exit("TimeExceeded", "", "TimeExceeded")],
        }
    }

    pub fn user_interruption(
        content: impl Into<String>,
        interrupt_type: impl Into<String>,
    ) -> Self {
        let mut msg = Message::user(content.into());
        msg.extra.interrupt_type = Some(interrupt_type.into());
        Self::UserInterruption {
            messages: vec![msg],
        }
    }

    /// Fatal abort with an exit-role message (G02/G03).
    pub fn fatal(
        exit_status: impl Into<String>,
        exception_str: impl Into<String>,
        traceback: impl Into<String>,
    ) -> Self {
        let exit_status = exit_status.into();
        let exception_str = exception_str.into();
        let traceback = traceback.into();
        let mut msg = Message::exit(exception_str.clone(), "", exit_status);
        msg.extra.exception_str = Some(exception_str);
        msg.extra.traceback = Some(traceback);
        Self::Fatal {
            messages: vec![msg],
        }
    }
}

pub type Result<T> = std::result::Result<T, BashcrabError>;

impl BashcrabError {
    pub fn exception_name(&self) -> &str {
        match self {
            Self::Uncaught { name, .. } => name,
            Self::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => "EOFError",
            Self::Io(_) => "OSError",
            Self::Template(_) => "UndefinedError",
            Self::Auth(_) => "AuthenticationError",
            Self::Config(_) | Self::Environment(_) => "ValueError",
            Self::Json(_) => "JSONDecodeError",
            Self::Yaml(_) => "YAMLError",
            _ => "RuntimeError",
        }
    }
}
