//! bashcrab — 100% Rust port of [mini-swe-agent](https://mini-swe-agent.com/) v2.4.6.
//!
//! UI exception: Ledger TUI / risk line / typed-`y` gate. Interactive behaviour still
//! matches mini (modes, slash commands, messages, Ctrl+C). See `PORT_MAP.md`.

pub mod agent;
pub mod batch;
pub mod config;
pub mod env;
pub mod error;
pub mod model;
pub mod template;
pub mod trajectory;
pub mod tui;

pub use agent::{AgentConfig, DefaultAgent, InteractiveAgent, InteractiveMode};
pub use config::AppConfig;
pub use env::{DockerEnvironment, Environment, LocalEnvironment};
pub use error::{AgentFlowError, BashcrabError};
pub use model::{
    build_model, ActionMode, ApiStyle, Message, MessageContent, MessageExtra, Model, ModelClass,
    OpenRouterModel, ProviderKind,
};
pub use trajectory::Trajectory;

/// Crate version string (also written into trajectories).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Trajectory format identifier compatible with mini-swe-agent inspector tooling.
pub const TRAJECTORY_FORMAT: &str = "mini-swe-agent-1.1";

/// Completion sentinel recognized in command output (mini-swe-agent convention).
pub const COMPLETION_SENTINEL: &str = "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT";
