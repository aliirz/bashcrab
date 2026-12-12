//! Display helpers for risk assessments in the TUI.

use crate::agent::RiskAssessment;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

/// Border / accent color for a risk assessment.
#[allow(dead_code)] // used by future Cockpit view and card theming helpers
pub fn risk_style(risk: &RiskAssessment) -> Style {
    if risk.requires_typed_confirm {
        Style::default().fg(Color::Rgb(239, 68, 68))
    } else if risk.kinds.is_empty() {
        Style::default().fg(Color::Rgb(140, 140, 150))
    } else {
        Style::default().fg(Color::Rgb(245, 158, 11))
    }
}

#[allow(dead_code)]
pub fn risk_span(risk: &RiskAssessment) -> Span<'static> {
    let text = if risk.kinds.is_empty() {
        "looks safe".to_string()
    } else {
        risk.summary.clone()
    };
    Span::styled(text, risk_style(risk))
}
