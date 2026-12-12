//! Deterministic test models (mini `test_models.py`, G33).

use crate::error::{AgentFlowError, Result};
use crate::model::parse::{parse_actions, DEFAULT_ACTION_REGEX};
use crate::model::response_api::{
    format_response_message, format_response_observation_messages, message_from_responses_body,
    parse_toolcall_actions_response,
};
use crate::model::toolcall::{
    format_toolcall_observation_messages, parse_toolcall_actions, ToolCallRef,
};
use crate::model::{
    format_chat_message, Action, CommandOutput, Message, MessageContent, MessageExtra, Model,
};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tracing::warn;

/// Style of deterministic outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeterministicKind {
    Text,
    Toolcall,
    ResponseApi,
}

/// Sequenced canned responses for tests (`model_class: deterministic`).
pub struct DeterministicModel {
    outputs: Vec<Value>,
    index: AtomicUsize,
    kind: DeterministicKind,
    cost_per_call: f64,
    observation_template: String,
    multimodal_regex: String,
    cost: Mutex<f64>,
    model_name: String,
}

impl DeterministicModel {
    pub fn new(outputs: Vec<Value>) -> Self {
        Self::with_kind(outputs, DeterministicKind::Text)
    }

    pub fn toolcall(outputs: Vec<Value>) -> Self {
        Self::with_kind(outputs, DeterministicKind::Toolcall)
    }

    pub fn response_api(outputs: Vec<Value>) -> Self {
        Self::with_kind(outputs, DeterministicKind::ResponseApi)
    }

    fn with_kind(outputs: Vec<Value>, kind: DeterministicKind) -> Self {
        Self {
            outputs,
            index: AtomicUsize::new(0),
            kind,
            cost_per_call: 1.0,
            observation_template: "{% if output.exception_info %}<exception>{{output.exception_info}}</exception>\n{% endif %}<returncode>{{output.returncode}}</returncode>\n<output>\n{{output.output}}</output>".into(),
            multimodal_regex: String::new(),
            cost: Mutex::new(0.0),
            model_name: match kind {
                DeterministicKind::Text => "deterministic",
                DeterministicKind::Toolcall => "deterministic_toolcall",
                DeterministicKind::ResponseApi => "deterministic_response_api_toolcall",
            }
            .into(),
        }
    }

    fn next_output(&self) -> std::result::Result<Value, AgentFlowError> {
        let i = self.index.fetch_add(1, Ordering::SeqCst);
        self.outputs.get(i).cloned().ok_or_else(|| {
            AgentFlowError::fatal(
                "ModelError",
                format!("DeterministicModel: no more outputs (index {i})"),
                format!("DeterministicModel: no more outputs (index {i})"),
            )
        })
    }

    /// Process special test actions. Returns `Ok(true)` to retry the query,
    /// `Ok(false)` to continue, or `Err` for an explicit `raise` action (D413).
    async fn process_special(
        actions: &[Action],
        raw_actions: Option<&Value>,
    ) -> std::result::Result<bool, AgentFlowError> {
        // Mini: `if "raise" in action: raise action["raise"]` (D413).
        if let Some(Value::Array(arr)) = raw_actions {
            for item in arr {
                if let Some(raise_val) = item.get("raise") {
                    return Err(raise_action_to_error(raise_val));
                }
            }
        }
        for action in actions {
            let cmd = &action.command;
            if let Some(rest) = cmd.strip_prefix("/sleep ") {
                if let Ok(secs) = rest.trim().parse::<f64>() {
                    tokio::time::sleep(std::time::Duration::from_secs_f64(secs)).await;
                    return Ok(true);
                }
            }
            if let Some(rest) = cmd.strip_prefix("/warning") {
                warn!("{}", rest);
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Map a mini `{"raise": ...}` test action to [`AgentFlowError`] (D413).
///
/// Mini does `raise action["raise"]`. JSON encodes that as:
/// - `"FormatError"` / known class name → typed flow error
/// - any other string → Fatal `TestRaise` with that message (parity fixture)
/// - `{"type"|"exception_type", "message"?}` → typed or Fatal by class name
fn raise_action_to_error(raise_val: &Value) -> AgentFlowError {
    if let Some(s) = raise_val.as_str() {
        return match s {
            "FormatError" => AgentFlowError::Format { messages: vec![] },
            "LimitsExceeded" => AgentFlowError::limits_exceeded(),
            "TimeExceeded" => AgentFlowError::time_exceeded(),
            other => AgentFlowError::fatal("TestRaise", other, other),
        };
    }
    let kind = raise_val
        .get("type")
        .and_then(|t| t.as_str())
        .or_else(|| raise_val.get("exception_type").and_then(|t| t.as_str()))
        .unwrap_or("Exception");
    let message = raise_val
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    match kind {
        "FormatError" => AgentFlowError::Format {
            messages: if message.is_empty() {
                vec![]
            } else {
                vec![crate::model::Message::user(message)]
            },
        },
        "LimitsExceeded" => AgentFlowError::limits_exceeded(),
        "TimeExceeded" => AgentFlowError::time_exceeded(),
        other => AgentFlowError::fatal(
            other,
            if message.is_empty() {
                format!("raised: {raise_val}")
            } else {
                message.clone()
            },
            if message.is_empty() {
                format!("raised: {raise_val}")
            } else {
                message
            },
        ),
    }
}

#[async_trait]
impl Model for DeterministicModel {
    async fn query(&self, _messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        loop {
            let output = self.next_output()?;
            let raw_actions = output.pointer("/extra/actions").cloned();
            // Raise stubs first (mini `_process_test_actions`).
            if Self::process_special(&[], raw_actions.as_ref()).await? {
                continue;
            }
            // Filter out raise-only stubs so Action deserialize does not fail.
            let mut actions = raw_actions
                .as_ref()
                .and_then(|a| a.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|v| v.get("raise").is_none())
                        .filter_map(|v| serde_json::from_value::<Action>(v.clone()).ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            if actions.is_empty() {
                match self.kind {
                    DeterministicKind::Toolcall => {
                        let tool_calls: Vec<ToolCallRef> = output
                            .get("tool_calls")
                            .and_then(|v| v.as_array())
                            .map(|arr| arr.iter().filter_map(ToolCallRef::from_value).collect())
                            .unwrap_or_default();
                        actions = parse_toolcall_actions(
                            &tool_calls,
                            "{{ error }}",
                            None,
                            self.cost_per_call,
                        )?;
                    }
                    DeterministicKind::ResponseApi => {
                        let out = output
                            .get("output")
                            .and_then(|o| o.as_array())
                            .cloned()
                            .unwrap_or_default();
                        actions = parse_toolcall_actions_response(
                            &out,
                            "{{ error }}",
                            None,
                            self.cost_per_call,
                        )?;
                    }
                    DeterministicKind::Text => {
                        let content = output.get("content").and_then(|c| c.as_str()).unwrap_or("");
                        if !content.is_empty() {
                            if let Ok(a) = parse_actions(
                                content,
                                DEFAULT_ACTION_REGEX,
                                "{{ error }}",
                                None,
                                self.cost_per_call,
                            ) {
                                actions = a;
                            }
                        }
                    }
                }
            }

            if Self::process_special(&actions, raw_actions.as_ref()).await? {
                continue;
            }

            {
                let mut c = self.cost.lock().await;
                *c += self.cost_per_call;
            }
            let _ = crate::model::global_model_stats().add(self.cost_per_call);

            return Ok(match self.kind {
                DeterministicKind::ResponseApi => {
                    message_from_responses_body(output, actions, self.cost_per_call)
                }
                _ => {
                    let content =
                        MessageContent::from_value(output.get("content").unwrap_or(&Value::Null));
                    let mut rest = HashMap::new();
                    if let Value::Object(map) = &output {
                        for (k, v) in map {
                            if k == "role" || k == "content" || k == "extra" {
                                continue;
                            }
                            rest.insert(k.clone(), v.clone());
                        }
                    }
                    Message {
                        role: output
                            .get("role")
                            .and_then(|r| r.as_str())
                            .unwrap_or("assistant")
                            .into(),
                        content,
                        extra: MessageExtra {
                            actions: Some(actions),
                            cost: Some(self.cost_per_call),
                            timestamp: Some(now_secs()),
                            ..MessageExtra::default()
                        },
                        rest,
                    }
                }
            });
        }
    }

    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        match self.kind {
            DeterministicKind::ResponseApi => format_response_observation_messages(
                actions,
                outputs,
                &self.observation_template,
                template_vars,
            )
            .map_err(Into::into),
            DeterministicKind::Toolcall => format_toolcall_observation_messages(
                actions,
                outputs,
                &self.observation_template,
                template_vars,
            )
            .map_err(Into::into),
            DeterministicKind::Text => {
                let mut results = Vec::new();
                for output in outputs {
                    results.push(Message {
                        role: "user".into(),
                        content: Some(MessageContent::Text(format!(
                            "<returncode>{}</returncode>\n<output>\n{}</output>",
                            output.returncode, output.output
                        ))),
                        extra: MessageExtra {
                            raw_output: Some(output.output.clone()),
                            returncode: Some(output.returncode),
                            timestamp: Some(now_secs()),
                            ..MessageExtra::default()
                        },
                        rest: HashMap::new(),
                    });
                }
                Ok(results)
            }
        }
    }

    fn format_message(&self, role: &str, content: &str) -> Message {
        match self.kind {
            DeterministicKind::ResponseApi => format_response_message(role, content),
            _ => format_chat_message(role, content, &self.multimodal_regex),
        }
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        map.insert("model_name".into(), json!(self.model_name));
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "model": {
                "model_name": self.model_name,
                "outputs_len": self.outputs.len(),
            },
            "model_type": "minisweagent.models.test_models.DeterministicModel",
        })
    }

    fn cost(&self) -> f64 {
        self.cost.try_lock().map(|c| *c).unwrap_or(0.0)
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

    #[tokio::test]
    async fn sequential_outputs() {
        let model = DeterministicModel::new(vec![
            json!({
                "role": "assistant",
                "content": "one",
                "extra": {"actions": [{"command": "echo 1"}]}
            }),
            json!({
                "role": "assistant",
                "content": "two",
                "extra": {"actions": [{"command": "echo 2"}]}
            }),
        ]);
        let m1 = model.query(&[]).await.unwrap();
        let m2 = model.query(&[]).await.unwrap();
        assert_eq!(m1.extra.actions.as_ref().unwrap()[0].command, "echo 1");
        assert_eq!(m2.extra.actions.as_ref().unwrap()[0].command, "echo 2");
        assert!((model.cost() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn response_format_message() {
        let model = DeterministicModel::response_api(vec![]);
        let msg = model.format_message("user", "hi");
        assert_eq!(
            msg.rest.get("type").and_then(|v| v.as_str()),
            Some("message")
        );
    }

    #[tokio::test]
    async fn raise_action_propagates_format_error() {
        // mini: DeterministicModel(outputs=[make_output("", [{"raise": FormatError()}])])
        let model = DeterministicModel::new(vec![json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"raise": "FormatError"}]}
        })]);
        let err = model.query(&[]).await.expect_err("raise must fail");
        assert!(
            matches!(err, AgentFlowError::Format { .. }),
            "expected FormatError, got {err:?}"
        );
    }

    #[tokio::test]
    async fn raise_action_with_type_object() {
        let model = DeterministicModel::new(vec![json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"raise": {"type": "FormatError", "message": "bad"}}]}
        })]);
        let err = model.query(&[]).await.expect_err("raise must fail");
        assert!(matches!(err, AgentFlowError::Format { .. }));
    }

    #[tokio::test]
    async fn raise_action_plain_string_is_test_raise() {
        let model = DeterministicModel::new(vec![json!({
            "role": "assistant",
            "content": "",
            "extra": {"actions": [{"raise": "boom-from-test"}]}
        })]);
        let err = model.query(&[]).await.expect_err("raise must fail");
        match err {
            AgentFlowError::Fatal { messages, .. } => {
                assert_eq!(messages[0].extra.exit_status.as_deref(), Some("TestRaise"));
                assert_eq!(
                    messages[0].extra.exception_str.as_deref(),
                    Some("boom-from-test")
                );
            }
            other => panic!("expected Fatal TestRaise, got {other:?}"),
        }
    }
}
