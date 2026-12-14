//! OpenAI / OpenRouter Responses API tool-calling helpers (G11).

use crate::error::AgentFlowError;
use crate::model::{Action, CommandOutput, Message, MessageContent, MessageExtra};
use crate::template::strict_env;
use minijinja::context;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Flat Responses API bash tool (no nested `function` key).
pub fn bash_tool_response_api() -> Value {
    json!({
        "type": "function",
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
    })
}

/// Map Responses API `status` / `incomplete_details` to a chat-style finish_reason.
pub fn finish_reason_from_responses_api(response: &Value) -> Option<String> {
    let status = response.get("status").and_then(|s| s.as_str())?;
    if status != "incomplete" {
        return Some(status.to_string());
    }
    let reason = response
        .pointer("/incomplete_details/reason")
        .and_then(|r| r.as_str());
    if reason == Some("max_output_tokens") {
        Some("length".into())
    } else {
        Some(status.to_string())
    }
}

fn format_error_message(error_text: &str, cost: f64) -> Message {
    let mut rest = HashMap::new();
    rest.insert("type".into(), json!("message"));
    Message {
        role: "user".into(),
        content: Some(MessageContent::Blocks(vec![json!({
            "type": "input_text",
            "text": error_text
        })])),
        extra: MessageExtra {
            interrupt_type: Some("FormatError".into()),
            cost: Some(cost),
            ..MessageExtra::default()
        },
        rest,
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

/// Parse `function_call` items from a Responses API `output` array.
pub fn parse_toolcall_actions_response(
    output: &[Value],
    format_error_template: &str,
    finish_reason: Option<&str>,
    cost: f64,
) -> Result<Vec<Action>, AgentFlowError> {
    let tool_calls: Vec<&Value> = output
        .iter()
        .filter(|item| item.get("type").and_then(|t| t.as_str()) == Some("function_call"))
        .collect();

    if tool_calls.is_empty() {
        let error =
            "No tool calls found in the response. Every response MUST include at least one tool call.";
        let rendered = render_format_error(format_error_template, error, false, finish_reason)
            .unwrap_or_else(|_| error.to_string());
        return Err(AgentFlowError::Format {
            messages: vec![format_error_message(&rendered, cost)],
        });
    }

    let mut actions = Vec::with_capacity(tool_calls.len());
    for tool_call in tool_calls {
        let mut error_msg = String::new();
        let args_raw = tool_call
            .get("arguments")
            .map(|a| match a {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "{}".into());
        let args: Result<Value, _> = serde_json::from_str(&args_raw);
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
        let name = tool_call.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if name != "bash" {
            error_msg.push_str(&format!("Unknown tool '{name}'."));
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
            let rendered =
                render_format_error(format_error_template, error_msg.trim(), true, finish_reason)
                    .unwrap_or_else(|_| error_msg.trim().to_string());
            return Err(AgentFlowError::Format {
                messages: vec![format_error_message(&rendered, cost)],
            });
        }
        let call_id = tool_call
            .get("call_id")
            .or_else(|| tool_call.get("id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        actions.push(Action {
            command: command.expect("command present"),
            tool_call_id: call_id,
            timeout,
        });
    }
    Ok(actions)
}

/// Format observations as Responses API `function_call_output` (or user message).
pub fn format_response_observation_messages(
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

        let extra = MessageExtra {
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
        };

        if let Some(id) = &action.tool_call_id {
            let mut rest = HashMap::new();
            rest.insert("type".into(), json!("function_call_output"));
            rest.insert("call_id".into(), Value::String(id.clone()));
            rest.insert("output".into(), Value::String(content));
            results.push(Message {
                role: String::new(),
                content: None,
                extra,
                rest,
            });
        } else {
            let mut rest = HashMap::new();
            rest.insert("type".into(), json!("message"));
            results.push(Message {
                role: "user".into(),
                content: Some(MessageContent::Blocks(vec![json!({
                    "type": "input_text",
                    "text": content
                })])),
                extra,
                rest,
            });
        }
    }
    Ok(results)
}

/// Build a Responses-API-shaped `format_message` payload.
pub fn format_response_message(role: &str, content: &str) -> Message {
    let mut rest = HashMap::new();
    rest.insert("type".into(), json!("message"));
    Message {
        role: role.into(),
        content: Some(MessageContent::Blocks(vec![json!({
            "type": "input_text",
            "text": content
        })])),
        extra: MessageExtra::default(),
        rest,
    }
}

/// Flatten stored response objects into bare output items for a stateless /responses call.
pub fn prepare_responses_input(messages: &[Message]) -> Vec<Value> {
    let mut result = Vec::new();
    for msg in messages.iter().filter(|m| m.role != "exit") {
        let obj = msg.to_api_value();
        if obj.get("object").and_then(|o| o.as_str()) == Some("response") {
            if let Some(items) = obj.get("output").and_then(|o| o.as_array()) {
                for item in items {
                    let mut cleaned = item.clone();
                    if let Some(map) = cleaned.as_object_mut() {
                        map.remove("extra");
                    }
                    result.push(cleaned);
                }
            }
        } else {
            result.push(obj);
        }
    }
    result
}

/// Convert a full Responses API JSON body into a trajectory [`Message`].
pub fn message_from_responses_body(response: Value, actions: Vec<Action>, cost: f64) -> Message {
    let mut rest = HashMap::new();
    let mut role = String::new();
    let mut content = None;
    match response {
        Value::Object(map) => {
            for (k, v) in map {
                match k.as_str() {
                    "role" => {
                        role = v.as_str().unwrap_or("").to_string();
                    }
                    "content" => {
                        content = MessageContent::from_value(&v);
                    }
                    "extra" => {}
                    _ => {
                        rest.insert(k, v);
                    }
                }
            }
        }
        other => {
            rest.insert("raw".into(), other);
        }
    }
    Message {
        role,
        content,
        extra: MessageExtra {
            actions: Some(actions),
            cost: Some(cost),
            timestamp: Some(now_secs()),
            ..MessageExtra::default()
        },
        rest,
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_reason_incomplete_max_tokens() {
        let resp = json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}
        });
        assert_eq!(
            finish_reason_from_responses_api(&resp).as_deref(),
            Some("length")
        );
    }

    #[test]
    fn finish_reason_completed() {
        let resp = json!({"status": "completed"});
        assert_eq!(
            finish_reason_from_responses_api(&resp).as_deref(),
            Some("completed")
        );
        assert_ne!(
            finish_reason_from_responses_api(&resp).as_deref(),
            Some("length")
        );
    }

    #[test]
    fn finish_reason_other_incomplete() {
        let resp = json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "content_filter"}
        });
        assert_ne!(
            finish_reason_from_responses_api(&resp).as_deref(),
            Some("length")
        );
    }

    #[test]
    fn parse_function_call_with_call_id() {
        let output = vec![json!({
            "type": "function_call",
            "call_id": "call_abc",
            "name": "bash",
            "arguments": "{\"command\": \"echo hi\"}"
        })];
        let actions = parse_toolcall_actions_response(&output, "{{ error }}", None, 0.0).unwrap();
        assert_eq!(actions[0].command, "echo hi");
        assert_eq!(actions[0].tool_call_id.as_deref(), Some("call_abc"));
    }

    #[test]
    fn parse_empty_is_format_error_with_blocks() {
        let err = parse_toolcall_actions_response(&[], "{{ error }}", None, 0.01).unwrap_err();
        let msg = &err.messages()[0];
        assert!(matches!(msg.content, Some(MessageContent::Blocks(_))));
        assert!(msg.content_str().contains("No tool calls found"));
    }

    #[test]
    fn format_message_shape() {
        let msg = format_response_message("user", "hello");
        assert_eq!(
            msg.rest.get("type").and_then(|v| v.as_str()),
            Some("message")
        );
        match &msg.content {
            Some(MessageContent::Blocks(b)) => {
                assert_eq!(b[0]["type"], "input_text");
                assert_eq!(b[0]["text"], "hello");
            }
            _ => panic!("expected blocks"),
        }
    }

    #[test]
    fn flatten_response_objects() {
        let mut rest = HashMap::new();
        rest.insert("object".into(), json!("response"));
        rest.insert(
            "output".into(),
            json!([{
                "type": "function_call",
                "call_id": "c1",
                "name": "bash",
                "arguments": "{}",
                "extra": {"x": 1}
            }]),
        );
        let msgs = vec![
            format_response_message("user", "hi"),
            Message {
                role: String::new(),
                content: None,
                extra: MessageExtra {
                    actions: Some(vec![]),
                    ..Default::default()
                },
                rest,
            },
        ];
        let input = prepare_responses_input(&msgs);
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["type"], "message");
        assert_eq!(input[1]["type"], "function_call");
        assert!(input[1].get("extra").is_none());
    }

    #[test]
    fn observation_function_call_output() {
        let actions = vec![Action {
            command: "ls".into(),
            tool_call_id: Some("call_1".into()),
            timeout: None,
        }];
        let outputs = vec![CommandOutput {
            output: "ok".into(),
            returncode: 0,
            ..Default::default()
        }];
        let msgs = format_response_observation_messages(
            &actions,
            &outputs,
            "{{ output.output }}",
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(
            msgs[0].rest.get("type").and_then(|v| v.as_str()),
            Some("function_call_output")
        );
        assert_eq!(
            msgs[0].rest.get("call_id").and_then(|v| v.as_str()),
            Some("call_1")
        );
        assert_eq!(
            msgs[0].rest.get("output").and_then(|v| v.as_str()),
            Some("ok")
        );
    }
}
