//! Native tool-calling action parse / observation format (mini v2 default, G10).

use crate::error::AgentFlowError;
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra};
use crate::template::strict_env;
use minijinja::context;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Exact `BASH_TOOL` schema from mini `models/utils/actions_toolcall.py`.
pub fn bash_tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "bash",
            "description": "Execute a bash command",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The bash command to execute",
                    },
                    "timeout": {"type": "integer", "description": "Command timeout in seconds (default 120, capped by the agent)", "minimum": 1}
                },
                "required": ["command"],
            },
        },
    })
}

/// A single provider tool_call object (chat completions shape).
#[derive(Debug, Clone)]
pub struct ToolCallRef {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

impl ToolCallRef {
    /// Parse from OpenAI-compatible `message.tool_calls[]` JSON.
    pub fn from_value(v: &Value) -> Option<Self> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let name = v
            .pointer("/function/name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let arguments = v
            .pointer("/function/arguments")
            .map(|a| match a {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        Some(Self {
            id,
            name,
            arguments,
        })
    }
}

/// Parse tool calls into actions. Raises FormatError with mini's exact texts.
pub fn parse_toolcall_actions(
    tool_calls: &[ToolCallRef],
    format_error_template: &str,
    finish_reason: Option<&str>,
    cost: f64,
) -> Result<Vec<Action>, AgentFlowError> {
    if tool_calls.is_empty() {
        let error =
            "No tool calls found in the response. Every response MUST include at least one tool call.";
        return Err(format_err(
            format_error_template,
            error,
            false,
            finish_reason,
            cost,
        ));
    }

    let mut actions = Vec::with_capacity(tool_calls.len());
    for tc in tool_calls {
        let mut error_msg = String::new();
        let args: Result<Value, _> = serde_json::from_str(&tc.arguments);
        let command = match &args {
            Ok(Value::Object(map)) => match map.get("command").and_then(|c| c.as_str()) {
                Some(cmd) => Some(cmd.to_string()),
                None => {
                    error_msg.push_str("Missing 'command' argument in bash tool call.");
                    None
                }
            },
            Ok(_) => {
                error_msg.push_str("Missing 'command' argument in bash tool call.");
                None
            }
            Err(e) => {
                error_msg.push_str(&format!("Error parsing tool call arguments: {e}."));
                None
            }
        };
        if tc.name != "bash" {
            error_msg.push_str(&format!("Unknown tool '{}'.", tc.name));
        }
        let timeout = match args.as_ref().ok().and_then(|v| v.get("timeout")) {
            None => None,
            Some(value) => match value.as_u64() {
                Some(seconds) => Some(seconds),
                None => {
                    error_msg
                        .push_str("'timeout' must be a non-negative integer number of seconds.");
                    None
                }
            },
        };
        if !error_msg.is_empty() {
            return Err(format_err(
                format_error_template,
                error_msg.trim(),
                true,
                finish_reason,
                cost,
            ));
        }
        actions.push(Action {
            command: command.expect("command present when no error"),
            tool_call_id: Some(tc.id.clone()),
            timeout,
        });
    }
    Ok(actions)
}

fn format_err(
    template: &str,
    error: &str,
    has_tool_calls: bool,
    finish_reason: Option<&str>,
    cost: f64,
) -> AgentFlowError {
    let rendered = render_format_error(template, error, has_tool_calls, finish_reason)
        .unwrap_or_else(|_| error.to_string());
    let mut msg = Message::user(rendered);
    msg.extra = MessageExtra {
        interrupt_type: Some("FormatError".into()),
        cost: Some(cost),
        ..MessageExtra::default()
    };
    AgentFlowError::Format {
        messages: vec![msg],
    }
}

fn render_format_error(
    template: &str,
    error: &str,
    has_tool_calls: bool,
    finish_reason: Option<&str>,
) -> Result<String, minijinja::Error> {
    let mut env = strict_env();
    env.add_template("format_error", template)?;
    let tmpl = env.get_template("format_error")?;
    let ctx = context! {
        error => error,
        actions => Vec::<String>::new(),
        has_tool_calls => has_tool_calls,
        finish_reason => finish_reason.unwrap_or(""),
    };
    tmpl.render(ctx)
}

/// Format execution outputs into tool (or user) observation messages.
pub fn format_toolcall_observation_messages(
    actions: &[Action],
    outputs: &[CommandOutput],
    observation_template: &str,
    template_vars: &HashMap<String, Value>,
) -> Result<Vec<Message>, minijinja::Error> {
    let not_executed = CommandOutput {
        output: String::new(),
        returncode: -1,
        exception_info: "action was not executed".into(),
        extra: HashMap::new(),
    };
    let mut owned: Vec<CommandOutput> = outputs.to_vec();
    while owned.len() < actions.len() {
        owned.push(not_executed.clone());
    }

    let mut env = strict_env();
    env.add_template("observation", observation_template)?;
    let tmpl = env.get_template("observation")?;

    let mut results = Vec::with_capacity(actions.len());
    for (action, output) in actions.iter().zip(owned.iter()) {
        let mut obj = serde_json::Map::new();
        for (k, v) in template_vars {
            obj.insert(k.clone(), v.clone());
        }
        obj.insert(
            "output".into(),
            serde_json::to_value(output).unwrap_or(Value::Null),
        );
        let content = tmpl.render(Value::Object(obj))?;

        let mut rest = HashMap::new();
        let role = if let Some(id) = &action.tool_call_id {
            rest.insert("tool_call_id".into(), Value::String(id.clone()));
            "tool"
        } else {
            "user"
        };

        results.push(Message {
            role: role.into(),
            content: Some(MessageContent::Text(content)),
            extra: MessageExtra {
                raw_output: Some(output.output.clone()),
                returncode: Some(output.returncode),
                timestamp: Some(now_secs()),
                exception_info: if output.exception_info.is_empty() {
                    None
                } else {
                    Some(output.exception_info.clone())
                },
                other: output.extra.clone(),
                ..MessageExtra::default()
            },
            rest,
        });
    }
    Ok(results)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Default tool-calling format_error_template (mini.yaml).
pub fn default_toolcall_format_error_template() -> &'static str {
    r#"{% if finish_reason is defined and (finish_reason == "length" or (finish_reason == "tool_calls" and not has_tool_calls)) -%}
Your previous response reached the output token limit (finish_reason={{ finish_reason }}) before you produced a tool call, so it was cut off. Respond more concisely and finish with exactly one bash tool call. If you need to think more, do so briefly.
{%- else -%}
Tool call error:

<error>
{{error}}
</error>

Here is general guidance on how to submit correct toolcalls:

Every response needs to use the 'bash' tool at least once to execute commands.

Call the bash tool with your command as the argument:
- Tool: bash
- Arguments: {"command": "your_command_here"}

If you want to end the task, please issue the following command: `echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`
without any other command.
{%- endif %}"#
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_template() -> &'static str {
        "{{ error }}"
    }

    #[test]
    fn empty_tool_calls_raises() {
        let err = parse_toolcall_actions(&[], simple_template(), None, 0.0).unwrap_err();
        assert!(err.messages()[0]
            .content_str()
            .contains("No tool calls found"));
    }

    #[test]
    fn valid_bash_tool_call() {
        let tc = ToolCallRef {
            id: "call_123".into(),
            name: "bash".into(),
            arguments: r#"{"command": "echo hello"}"#.into(),
        };
        let actions = parse_toolcall_actions(&[tc], simple_template(), None, 0.0).unwrap();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, "echo hello");
        assert_eq!(actions[0].tool_call_id.as_deref(), Some("call_123"));
    }

    #[test]
    fn multiple_valid_tool_calls() {
        let calls: Vec<_> = (0..3)
            .map(|i| ToolCallRef {
                id: format!("call_{i}"),
                name: "bash".into(),
                arguments: format!(r#"{{"command": "cmd{i}"}}"#),
            })
            .collect();
        let actions = parse_toolcall_actions(&calls, simple_template(), None, 0.0).unwrap();
        assert_eq!(actions.len(), 3);
        assert_eq!(actions[2].command, "cmd2");
    }

    #[test]
    fn unknown_tool() {
        let tc = ToolCallRef {
            id: "c1".into(),
            name: "unknown_tool".into(),
            arguments: r#"{"command": "test"}"#.into(),
        };
        let err = parse_toolcall_actions(&[tc], simple_template(), None, 0.0).unwrap_err();
        assert!(err.messages()[0]
            .content_str()
            .contains("Unknown tool 'unknown_tool'"));
    }

    #[test]
    fn invalid_json() {
        let tc = ToolCallRef {
            id: "c1".into(),
            name: "bash".into(),
            arguments: "not valid json".into(),
        };
        let err = parse_toolcall_actions(&[tc], simple_template(), None, 0.0).unwrap_err();
        assert!(err.messages()[0]
            .content_str()
            .contains("Error parsing tool call arguments"));
    }

    #[test]
    fn missing_command() {
        let tc = ToolCallRef {
            id: "c1".into(),
            name: "bash".into(),
            arguments: r#"{"other_arg": "value"}"#.into(),
        };
        let err = parse_toolcall_actions(&[tc], simple_template(), None, 0.0).unwrap_err();
        assert!(err.messages()[0]
            .content_str()
            .contains("Missing 'command' argument"));
    }

    #[test]
    fn finish_reason_length_in_template() {
        let template = "{% if finish_reason == 'length' %}cut off{% else %}{{ error }}{% endif %}";
        let err = parse_toolcall_actions(&[], template, Some("length"), 0.0).unwrap_err();
        assert_eq!(err.messages()[0].content_str(), "cut off");
    }

    #[test]
    fn observation_padding_and_tool_role() {
        let actions = vec![
            Action {
                command: "a".into(),
                tool_call_id: Some("c1".into()),
                timeout: None,
            },
            Action {
                command: "b".into(),
                tool_call_id: Some("c2".into()),
                timeout: None,
            },
        ];
        let outputs = vec![CommandOutput {
            output: "out1".into(),
            returncode: 0,
            ..Default::default()
        }];
        let msgs = format_toolcall_observation_messages(
            &actions,
            &outputs,
            "{{ output.output }}",
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "tool");
        assert_eq!(
            msgs[0].rest.get("tool_call_id").and_then(|v| v.as_str()),
            Some("c1")
        );
        assert_eq!(msgs[0].content_str(), "out1");
        assert_eq!(msgs[1].extra.returncode, Some(-1));
        assert_eq!(
            msgs[1].extra.exception_info.as_deref(),
            Some("action was not executed")
        );
    }

    #[test]
    fn bash_tool_structure() {
        let t = bash_tool();
        assert_eq!(t["type"], "function");
        assert_eq!(t["function"]["name"], "bash");
        assert!(t["function"]["parameters"]["properties"]["command"].is_object());
    }
}
