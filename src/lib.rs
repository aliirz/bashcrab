//! bashcrab — a minimal bash-only coding agent harness.
//!
//! Faithful Rust reimplementation of the [mini-swe-agent](https://mini-swe-agent.com/)
//! design: one tool (bash), linear message history, independent subprocesses per step.

pub mod agent;
pub mod batch;
pub mod config;
pub mod env;
pub mod error;
pub mod model;
pub mod programbench;
pub mod swebench;
pub mod trajectory;
pub mod tui;

pub use agent::{AgentConfig, DefaultAgent, InteractiveAgent, InteractiveMode};
pub use config::AppConfig;
pub use env::{
    get_environment, BubblewrapEnvironment, DockerEnvironment, Environment, LocalEnvironment,
    RemoteEnvironment, SingularityEnvironment,
};
pub use error::{AgentFlowError, BashcrabError};
pub use model::{Message, Model, OpenRouterModel};
pub use trajectory::Trajectory;

/// Crate version string (also written into trajectories).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Trajectory format identifier compatible with mini-swe-agent inspector tooling.
pub const TRAJECTORY_FORMAT: &str = "mini-swe-agent-1.1";

/// Completion sentinel recognized in command output (mini-swe-agent convention).
pub const COMPLETION_SENTINEL: &str = "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT";
