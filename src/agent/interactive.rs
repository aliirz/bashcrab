//! Interactive mode helpers (confirm / yolo / step / human).

use serde::{Deserialize, Serialize};

/// Interaction mode — mirrors mini's human/confirm/yolo, plus step-by-step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InteractiveMode {
    /// Ask before each non-whitelisted command.
    #[default]
    Confirm,
    /// Confirm every step explicitly (alias emphasis for TUI "STEP" pill).
    Step,
    /// Execute without confirmation.
    Yolo,
    /// User types bash commands; model is not queried until mode switches.
    Human,
}

impl InteractiveMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Confirm => Self::Step,
            Self::Step => Self::Yolo,
            Self::Yolo => Self::Human,
            Self::Human => Self::Confirm,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "CONFIRM",
            Self::Step => "STEP",
            Self::Yolo => "YOLO",
            Self::Human => "HUMAN",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "yolo" | "y" => Self::Yolo,
            "step" | "s" => Self::Step,
            "human" | "u" => Self::Human,
            _ => Self::Confirm,
        }
    }
}

impl From<&str> for InteractiveMode {
    fn from(s: &str) -> Self {
        Self::parse(s)
    }
}

impl From<String> for InteractiveMode {
    fn from(s: String) -> Self {
        Self::parse(&s)
    }
}

/// Thin wrapper name kept for API parity with mini's InteractiveAgent.
///
/// In bashcrab, interactivity is provided by [`crate::agent::UiSink`]
/// implementations (PlainUi / TUI), so this type mainly documents intent.
pub struct InteractiveAgent;
