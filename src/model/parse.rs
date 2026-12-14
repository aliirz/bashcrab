//! Parse fenced bash actions from model text (mini-swe-agent textbased path).

use crate::error::AgentFlowError;
use crate::model::{Action, Message, MessageExtra};
use crate::template::strict_env;
use minijinja::context;
use regex::Regex;
use std::sync::OnceLock;

/// Default action fence regex used by mini-swe-agent textbased models.
pub const DEFAULT_ACTION_REGEX: &str = r"(?s)```mswea_bash_command\s*\n(.*?)\n```";

fn action_regex(pattern: &str) -> Result<Regex, regex::Error> {
    // G05: mini uses re.DOTALL; always enable dot-matches-newline.
    let pat = if pattern.contains("(?s)") {
        pattern.to_string()
    } else {
        format!("(?s){pattern}")
    };
    Regex::new(&pat)
}

/// Parse exactly one bash action from model content.
///
/// Raises a format-error message (via [`AgentFlowError::Format`]) when the
/// count is not exactly one — matching mini's `parse_regex_actions`.
pub fn parse_actions(
    content: &str,
    action_regex_pattern: &str,
    format_error_template: &str,
    finish_reason: Option<&str>,
    cost: f64,
) -> Result<Vec<Action>, AgentFlowError> {
    let re = action_regex(action_regex_pattern)
        .map_err(|e| AgentFlowError::format(Message::user(format!("Invalid action_regex: {e}"))))?;

    let actions: Vec<String> = re
        .captures_iter(content)
        .filter_map(|c| c.get(1).map(|m| m.as_str().trim().to_string()))
        .collect();

    if actions.len() != 1 {
        let error_msg = format!("Expected exactly 1 action, found {}.", actions.len());
        let rendered =
            render_format_error(format_error_template, &actions, &error_msg, finish_reason)
                .unwrap_or_else(|_| error_msg.clone());

        let mut msg = Message::user(rendered);
        msg.extra = MessageExtra {
            interrupt_type: Some("FormatError".into()),
            n_actions: Some(actions.len()),
            model_response: Some(content.to_string()),
            cost: Some(cost),
            ..MessageExtra::default()
        };
        return Err(AgentFlowError::Format {
            messages: vec![msg],
        });
    }

    let command = actions.into_iter().next().unwrap();
    let timeout = command
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("# timeout:"))
        .map(|value| value.trim().parse::<u64>())
        .transpose()
        .map_err(|_| {
            AgentFlowError::format(Message::user(
                "Timeout annotation must be a non-negative integer number of seconds.",
            ))
        })?;
    Ok(vec![Action {
        command,
        tool_call_id: None,
        timeout,
    }])
}

fn render_format_error(
    template: &str,
    actions: &[String],
    error: &str,
    finish_reason: Option<&str>,
) -> Result<String, minijinja::Error> {
    let mut env = strict_env();
    env.add_template("format_error", template)?;
    let tmpl = env.get_template("format_error")?;
    let ctx = context! {
        actions => actions,
        error => error,
        finish_reason => finish_reason.unwrap_or(""),
    };
    tmpl.render(ctx)
}

/// Default format-error template matching mini_textbased.yaml (simplified fallback).
pub fn default_format_error_template() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            r#"{% if finish_reason is defined and finish_reason in ["length", "tool_calls"] -%}
Your previous response reached the output token limit (finish_reason={{ finish_reason }}) before you produced a complete action, so it was cut off. Respond more concisely and provide exactly one action in the required format. If you need to think more, do so briefly.
{%- else -%}
Format error:

<error>
{{error}}
</error>

Here is general guidance on how to format your response:

Please always provide EXACTLY ONE action in triple backticks, found {{actions|length}} actions.

Please format your action in triple backticks as shown in <response_example>.

<response_example>
Here are some thoughts about why you want to perform the action.

```mswea_bash_command
<action>
```
</response_example>

If you have completed your assignment, please consult the first message about how to
submit your solution (you will not be able to continue working on this task after that).
{%- endif %}"#
                .to_string()
        })
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_action() {
        let content = "THOUGHT: list files\n\n```mswea_bash_command\nls -la\n```\n";
        let actions = parse_actions(
            content,
            DEFAULT_ACTION_REGEX,
            default_format_error_template(),
            None,
            0.0,
        )
        .unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, "ls -la");
    }

    #[test]
    fn rejects_zero_actions() {
        let err = parse_actions(
            "no fence here",
            DEFAULT_ACTION_REGEX,
            default_format_error_template(),
            None,
            0.01,
        )
        .unwrap_err();
        match err {
            AgentFlowError::Format { messages } => {
                assert!(messages[0].content_str().contains("Format error"));
                assert_eq!(messages[0].extra.cost, Some(0.01));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn rejects_multiple_actions() {
        let content = "```mswea_bash_command\necho a\n```\n```mswea_bash_command\necho b\n```";
        let err = parse_actions(
            content,
            DEFAULT_ACTION_REGEX,
            default_format_error_template(),
            None,
            0.0,
        )
        .unwrap_err();
        assert!(matches!(err, AgentFlowError::Format { .. }));
        assert!(err.messages()[0].content_str().contains("found 2 actions"));
    }

    #[test]
    fn length_finish_reason_message() {
        let err = parse_actions(
            "truncated thought without fence",
            DEFAULT_ACTION_REGEX,
            default_format_error_template(),
            Some("length"),
            0.0,
        )
        .unwrap_err();
        assert!(err.messages()[0]
            .content_str()
            .contains("output token limit"));
    }

    #[test]
    fn multiline_command() {
        let content = "```mswea_bash_command\ncat <<'EOF' > f.txt\nhello\nEOF\n```";
        let actions = parse_actions(
            content,
            DEFAULT_ACTION_REGEX,
            default_format_error_template(),
            None,
            0.0,
        )
        .unwrap();
        assert!(actions[0].command.contains("hello"));
    }

    #[test]
    fn g05_xml_regex_matches_multiline_without_inline_dotall() {
        // mini swebench_xml.yaml pattern — no (?s) in the YAML itself.
        let pattern = r"<mswea_bash_command>(.*?)</mswea_bash_command>";
        let content = "<mswea_bash_command>cat <<'EOF' > f.txt\nline1\nline2\nline3\nline4\nline5\nEOF</mswea_bash_command>";
        let actions =
            parse_actions(content, pattern, default_format_error_template(), None, 0.0).unwrap();
        assert!(actions[0].command.contains("line5"));
    }

    #[test]
    fn g05_unsupported_lookaround_is_clear_error() {
        let err = parse_actions(
            "x",
            r"(?<=foo)bar",
            default_format_error_template(),
            None,
            0.0,
        )
        .unwrap_err();
        let msg = err.messages()[0].content_str().to_string();
        assert!(
            msg.contains("Invalid action_regex") || msg.contains("regex"),
            "got: {msg}"
        );
    }
}
