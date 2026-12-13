//! Pure mini-compatible slash-command / confirm-prompt interpretation (G19).
//!
//! Kept I/O-free so unit tests can cover every branch without stdin.

use crate::agent::InteractiveMode;

/// Result of handling a line that may be a mode slash command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashOutcome {
    /// Mode switched; `line` is the slash token (`/y`, `/c`, `/u`).
    Switched {
        mode: InteractiveMode,
        line: String,
        message: String,
    },
    /// Already in that mode — caller should re-prompt.
    AlreadyInMode { message: String },
    /// Not a mode slash — pass through as normal input.
    Passthrough(String),
    /// `/h` help — re-prompt after showing help.
    Help,
    /// `/m` → enter multiline capture.
    Multiline,
    /// `/model` → open the shared model picker, then keep the current prompt.
    ModelPicker,
}

pub const MODE_SLASHES: &[(&str, InteractiveMode)] = &[
    ("/u", InteractiveMode::Human),
    ("/c", InteractiveMode::Confirm),
    ("/y", InteractiveMode::Yolo),
];

pub fn mode_slash_target(line: &str) -> Option<InteractiveMode> {
    MODE_SLASHES
        .iter()
        .find(|(tok, _)| *tok == line)
        .map(|(_, m)| *m)
}

/// Handle `/y` `/c` `/u` `/h` `/m` like mini's `_prompt_and_handle_slash_commands`.
pub fn handle_slash_line(current: InteractiveMode, line: &str) -> SlashOutcome {
    let line = line.trim();
    match line {
        "/h" => SlashOutcome::Help,
        "/m" => SlashOutcome::Multiline,
        "/model" => SlashOutcome::ModelPicker,
        other => {
            if let Some(target) = mode_slash_target(other) {
                if current == target {
                    return SlashOutcome::AlreadyInMode {
                        message: format!("Already in {} mode.", mode_word(target)),
                    };
                }
                return SlashOutcome::Switched {
                    mode: target,
                    line: other.to_string(),
                    message: format!("Switched to {} mode.", mode_word(target)),
                };
            }
            SlashOutcome::Passthrough(other.to_string())
        }
    }
}

fn mode_word(mode: InteractiveMode) -> &'static str {
    match mode {
        InteractiveMode::Confirm => "confirm",
        InteractiveMode::Yolo => "yolo",
        InteractiveMode::Human => "human",
        InteractiveMode::Step => "step",
    }
}

/// Mini help text from `_prompt_and_handle_slash_commands` (`/h`).
pub fn help_text(current: InteractiveMode) -> String {
    format!(
        "Current mode: {}\n\
         /y to switch to yolo mode (execute LM commands without confirmation)\n\
         /c to switch to confirmation mode (ask for confirmation before executing LM commands)\n\
         /u to switch to human mode (execute commands issued by the user)\n\
         /m to enter multiline comment\n\
         /model to choose a model for the next request",
        mode_word(current)
    )
}

/// Decision after a confirm-mode prompt line (post slash handling).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmLineDecision {
    /// Enter or `/y` (after optional mode switch to yolo).
    Approve { switch_to_yolo: bool },
    /// `/u` — skip execution, switch human.
    SwitchHuman,
    /// Any other text — reject with this user message (exact; agent wraps once).
    Reject(String),
    /// Re-prompt (AlreadyInMode / Help handled by caller looping).
    Reprompt,
}

/// Interpret confirm-prompt input after [`handle_slash_line`].
///
/// Mini: `"" | "/y"` approve; `"/u"` switch human; else reject with text.
pub fn interpret_confirm_line(
    current: InteractiveMode,
    raw: &str,
) -> (InteractiveMode, ConfirmLineDecision, Option<String>) {
    match handle_slash_line(current, raw) {
        SlashOutcome::Help => (
            current,
            ConfirmLineDecision::Reprompt,
            Some(help_text(current)),
        ),
        SlashOutcome::Multiline => {
            // Caller should gather multiline then re-call with the body.
            (current, ConfirmLineDecision::Reprompt, Some("/m".into()))
        }
        SlashOutcome::ModelPicker => {
            // Caller owns the async picker; keep the same pending action alive.
            (current, ConfirmLineDecision::Reprompt, None)
        }
        SlashOutcome::AlreadyInMode { message } => {
            (current, ConfirmLineDecision::Reprompt, Some(message))
        }
        SlashOutcome::Switched {
            mode,
            line,
            message,
        } => {
            // Mini returns the slash token after switching; confirm treats "/y" as
            // approve and "/u" as human-switch.
            match line.as_str() {
                "/y" => (
                    mode,
                    ConfirmLineDecision::Approve {
                        switch_to_yolo: true,
                    },
                    Some(message),
                ),
                "/u" => (mode, ConfirmLineDecision::SwitchHuman, Some(message)),
                // Switching into confirm mid-confirm is unusual; treat as approve.
                "/c" => (
                    mode,
                    ConfirmLineDecision::Approve {
                        switch_to_yolo: false,
                    },
                    Some(message),
                ),
                _ => (mode, ConfirmLineDecision::Reprompt, Some(message)),
            }
        }
        SlashOutcome::Passthrough(text) => {
            if text.is_empty() {
                (
                    current,
                    ConfirmLineDecision::Approve {
                        switch_to_yolo: false,
                    },
                    None,
                )
            } else {
                (current, ConfirmLineDecision::Reject(text), None)
            }
        }
    }
}

/// After slash handling on the Ctrl-C interrupt prompt: empty or a mode slash
/// token → temporary interruption note (mini).
pub fn finalize_interrupt_note(raw_after_slash: &str) -> String {
    let t = raw_after_slash.trim();
    if t.is_empty() || mode_slash_target(t).is_some() {
        TEMPORARY_INTERRUPTION.to_string()
    } else {
        t.to_string()
    }
}

/// Exact rejection message the model sees (mini).
pub fn rejection_message(user_text: &str) -> String {
    format!(
        "Commands not executed. The user rejected your commands with the following message: {user_text}"
    )
}

/// Exact `/u` interrupt message (mini).
pub const SWITCH_HUMAN_MESSAGE: &str = "Commands not executed. Switching to human mode";

/// Exact empty Ctrl-C note (mini).
pub const TEMPORARY_INTERRUPTION: &str = "Temporary interruption caught.";

/// Format interrupt content (mini).
pub fn interrupted_by_user(note: &str) -> String {
    format!("Interrupted by user: {note}")
}

/// Exact human-mode user message content (mini).
pub fn human_command_content(command: &str) -> String {
    format!("User command: \n```bash\n{command}\n```")
}

/// Last-run trajectory filename under the global config dir (exact mini name).
pub const LAST_RUN_TRAJ_NAME: &str = "last_mini_run.traj.json";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_switch_and_already() {
        let o = handle_slash_line(InteractiveMode::Confirm, "/y");
        assert!(matches!(
            o,
            SlashOutcome::Switched {
                mode: InteractiveMode::Yolo,
                ..
            }
        ));
        if let SlashOutcome::Switched { message, .. } = o {
            assert_eq!(message, "Switched to yolo mode.");
        }

        let o = handle_slash_line(InteractiveMode::Confirm, "/c");
        assert!(matches!(o, SlashOutcome::AlreadyInMode { .. }));
        if let SlashOutcome::AlreadyInMode { message } = o {
            assert_eq!(message, "Already in confirm mode.");
        }

        let o = handle_slash_line(InteractiveMode::Yolo, "/y");
        assert!(matches!(o, SlashOutcome::AlreadyInMode { .. }));
        if let SlashOutcome::AlreadyInMode { message } = o {
            assert_eq!(message, "Already in yolo mode.");
        }
    }

    #[test]
    fn confirm_enter_approves() {
        let (mode, d, _) = interpret_confirm_line(InteractiveMode::Confirm, "");
        assert_eq!(mode, InteractiveMode::Confirm);
        assert_eq!(
            d,
            ConfirmLineDecision::Approve {
                switch_to_yolo: false
            }
        );
    }

    #[test]
    fn confirm_slash_y_switches_and_approves() {
        let (mode, d, msg) = interpret_confirm_line(InteractiveMode::Confirm, "/y");
        assert_eq!(mode, InteractiveMode::Yolo);
        assert_eq!(
            d,
            ConfirmLineDecision::Approve {
                switch_to_yolo: true
            }
        );
        assert_eq!(msg.as_deref(), Some("Switched to yolo mode."));
    }

    #[test]
    fn confirm_already_c_reprompts() {
        let (mode, d, msg) = interpret_confirm_line(InteractiveMode::Confirm, "/c");
        assert_eq!(mode, InteractiveMode::Confirm);
        assert_eq!(d, ConfirmLineDecision::Reprompt);
        assert_eq!(msg.as_deref(), Some("Already in confirm mode."));
    }

    #[test]
    fn confirm_reject_text() {
        let (_, d, _) = interpret_confirm_line(InteractiveMode::Confirm, "nope don't");
        assert_eq!(d, ConfirmLineDecision::Reject("nope don't".into()));
        assert_eq!(
            rejection_message("nope don't"),
            "Commands not executed. The user rejected your commands with the following message: nope don't"
        );
    }

    #[test]
    fn confirm_u_switches_human() {
        let (mode, d, msg) = interpret_confirm_line(InteractiveMode::Confirm, "/u");
        assert_eq!(mode, InteractiveMode::Human);
        assert_eq!(d, ConfirmLineDecision::SwitchHuman);
        assert_eq!(msg.as_deref(), Some("Switched to human mode."));
        assert_eq!(
            SWITCH_HUMAN_MESSAGE,
            "Commands not executed. Switching to human mode"
        );
    }

    #[test]
    fn human_command_format_exact() {
        assert_eq!(
            human_command_content("ls -la"),
            "User command: \n```bash\nls -la\n```"
        );
    }

    #[test]
    fn interrupt_empty_or_mode_is_temporary() {
        assert_eq!(finalize_interrupt_note(""), TEMPORARY_INTERRUPTION);
        assert_eq!(finalize_interrupt_note("/y"), TEMPORARY_INTERRUPTION);
        assert_eq!(finalize_interrupt_note("/c"), TEMPORARY_INTERRUPTION);
        assert_eq!(finalize_interrupt_note("look closer"), "look closer");
        assert_eq!(
            interrupted_by_user(TEMPORARY_INTERRUPTION),
            "Interrupted by user: Temporary interruption caught."
        );
    }

    #[test]
    fn help_lists_modes() {
        let h = help_text(InteractiveMode::Confirm);
        assert!(h.contains("Current mode: confirm"));
        assert!(h.contains("/y to switch to yolo"));
        assert!(h.contains("/c to switch to confirmation"));
        assert!(h.contains("/u to switch to human"));
        assert!(h.contains("/m to enter multiline"));
        assert!(h.contains("/model"));
    }

    #[test]
    fn model_picker_is_a_non_accepting_slash() {
        assert_eq!(
            handle_slash_line(InteractiveMode::Confirm, "/model"),
            SlashOutcome::ModelPicker
        );
        let (mode, decision, _) = interpret_confirm_line(InteractiveMode::Confirm, "/model");
        assert_eq!(mode, InteractiveMode::Confirm);
        assert_eq!(decision, ConfirmLineDecision::Reprompt);
    }
}
