//! Recover complete prose replies rejected by the action-only parsers.
use super::{Message, MessageContent};
use crate::error::AgentFlowError;
use serde_json::Value;

pub(super) fn reply(error: &AgentFlowError) -> Option<Message> {
    let source = error.messages().first()?;
    if source.extra.n_actions.is_some_and(|n| n != 0) {
        return None;
    }
    let response = source.extra.response.as_ref()?;
    let mut message = if let Some(choice) = response.pointer("/choices/0") {
        if !matches!(
            choice.get("finish_reason").and_then(Value::as_str),
            Some("stop")
        ) {
            return None;
        }
        let raw = choice.get("message")?;
        if raw
            .get("tool_calls")
            .is_some_and(|v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()))
            || raw.get("function_call").is_some_and(|v| !v.is_null())
        {
            return None;
        }
        let mut message: Message = serde_json::from_value(raw.clone()).ok()?;
        message.extra.response = Some(super::chat_response_metadata(response.clone()));
        message
    } else if response.get("status").and_then(Value::as_str) == Some("completed") {
        let output = response.get("output")?.as_array()?;
        if output.iter().any(|item| {
            !matches!(
                item.get("type").and_then(Value::as_str),
                Some("message" | "reasoning")
            )
        }) {
            return None;
        }
        super::response_api::message_from_responses_body(
            response.clone(),
            vec![],
            source.extra.cost.unwrap_or_default(),
        )
    } else {
        return None;
    };
    let text = message.content_str();
    // An inline, closed reference to the fence name is documentation, not
    // an attempted action. Keep rejecting actual and unfinished action blocks.
    if text.trim().is_empty()
        || text
            .split("```mswea_bash_command")
            .skip(1)
            .any(|tail| !tail.starts_with("```"))
    {
        return None;
    }
    if let Some(MessageContent::Blocks(blocks)) = &message.content {
        if blocks
            .iter()
            .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        {
            return None;
        }
    }
    message.extra.cost = source.extra.cost;
    message.extra.actions = Some(vec![]);
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn error(content: Value, finish: &str, calls: Value) -> AgentFlowError {
        let mut message = Message::user("No tool calls found");
        message.extra.cost = Some(0.2);
        message.extra.response = Some(json!({"choices":[{"finish_reason":finish,"message":{
            "role":"assistant", "content": content, "tool_calls":calls,
            "reasoning_content":"prior reasoning"
        }}]}));
        AgentFlowError::format(message)
    }

    #[test]
    fn complete_prose_preserves_reasoning_and_cost_once() {
        let message = reply(&error(json!("Here is the answer."), "stop", Value::Null)).unwrap();
        assert_eq!(message.role, "assistant");
        assert_eq!(message.extra.cost, Some(0.2));
        assert_eq!(message.rest["reasoning_content"], "prior reasoning");
        assert!(message.extra.response.unwrap()["choices"][0]
            .get("message")
            .is_none());
    }

    #[test]
    fn documentation_can_name_the_fence_inline() {
        let text = "Use fenced ```mswea_bash_command``` in text mode.";
        let answer = reply(&error(json!(text), "stop", Value::Null)).unwrap();
        assert_eq!(answer.content_str(), text);
        assert!(answer.extra.actions.unwrap().is_empty());
        assert!(reply(&error(
            json!(format!("{text}\n```mswea_bash_command\necho x\n```")),
            "stop",
            Value::Null
        ))
        .is_none());
    }

    #[test]
    fn invalid_or_incomplete_output_is_not_a_turn() {
        for content in [
            Value::Null,
            json!("  "),
            json!("```mswea_bash_command\nbroken"),
        ] {
            assert!(reply(&error(content, "stop", Value::Null)).is_none());
        }
        assert!(reply(&error(json!("cut off"), "length", Value::Null)).is_none());
        assert!(reply(&error(
            json!("bad call"),
            "stop",
            json!([{"function":{"arguments":"broken"}}])
        ))
        .is_none());
        assert!(reply(&AgentFlowError::fatal("RuntimeError", "provider down", "")).is_none());
    }
}
