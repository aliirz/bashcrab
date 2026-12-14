//! bashcrab — 100% Rust port of [mini-swe-agent](https://mini-swe-agent.com/) v2.4.6.
//!
//! UI exception: Ledger TUI / risk line / typed-`y` gate. Interactive behaviour still
//! matches mini (modes, slash commands, messages, Ctrl+C). See `PORT_MAP.md`.

pub mod agent;
pub mod batch;
pub mod config;
pub mod config_provider;
pub use config_provider::{ConfigProvider, Configured};
pub mod env;
pub mod error;
pub mod global_config;
pub mod inspector;
pub mod interactive_prompt;
pub mod model;
pub mod model_picker;
pub mod programbench;
pub mod prompt_user;
pub mod swebench;
pub mod template;
pub mod trajectory;
pub mod tui;
pub mod utils;

pub use agent::{AgentConfig, DefaultAgent, InteractiveAgent, InteractiveMode};
pub use config::{
    get_config_path, resolve_agent_class, resolve_model_name, validate_class_flags, AppConfig,
};
pub use env::{DockerEnvironment, Environment, LocalEnvironment};
pub use error::{AgentFlowError, BashcrabError};
pub use global_config::{
    global_config_dir, global_config_file, load_global_dotenv, reload_global_dotenv,
    KNOWN_GLOBAL_ENV_KEYS,
};
pub use inspector::{
    discover_trajectory_files, error_loading_status, load_trajectory_messages, messages_to_steps,
};
pub use model::{
    build_model, global_model_stats, ActionMode, ApiStyle, CostTracking, LitellmConfig,
    LitellmModel, LitellmResponseModel, LitellmTextbasedModel, Message, MessageContent,
    MessageExtra, Model, ModelClass, OpenRouterModel, ProviderKind,
};
pub use trajectory::Trajectory;

/// Crate version string (also written into trajectories).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Upstream mini-swe-agent version this port targets.
pub const MINI_VERSION: &str = "2.4.6";

/// Trajectory format identifier compatible with mini-swe-agent inspector tooling.
pub const TRAJECTORY_FORMAT: &str = "mini-swe-agent-1.1";

/// Completion sentinel recognized in command output (mini-swe-agent convention).
pub const COMPLETION_SENTINEL: &str = "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT";
