//! Anthropic message shaping helpers (mini `anthropic_utils.py`, G12).

use serde_json::{json, Value};

fn is_thinking_block(block: &Value) -> bool {
    block
        .get("type")
        .and_then(|t| t.as_str())
        .is_some_and(|t| t == "thinking" || t == "redacted_thinking")
}

/// Reorder thinking blocks so they come before other blocks in assistant messages.
///
/// Anthropic requires thinking blocks before text. If a message has only thinking
/// blocks, append an empty text block.
pub fn reorder_anthropic_thinking_blocks(messages: Vec<Value>) -> Vec<Value> {
    messages
        .into_iter()
        .map(|msg| {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("");
            let Some(content) = msg.get("content").and_then(|c| c.as_array()) else {
                return msg;
            };
            if role != "assistant" {
                return msg;
            }
            let thinking: Vec<Value> = content
                .iter()
                .filter(|b| is_thinking_block(b))
                .cloned()
                .collect();
            if thinking.is_empty() {
                return msg;
            }
            let other: Vec<Value> = content
                .iter()
                .filter(|b| !is_thinking_block(b))
                .cloned()
                .collect();
            let mut new_content = thinking;
            if other.is_empty() {
                new_content.push(json!({"type": "text", "text": ""}));
            } else {
                new_content.extend(other);
            }
            let mut out = msg;
            if let Some(obj) = out.as_object_mut() {
                obj.insert("content".into(), Value::Array(new_content));
            }
            out
        })
        .collect()
}

/// Build a Responses-API style input message item (G11).
#[allow(dead_code)]
pub fn responses_input_message(role: &str, text: &str) -> Value {
    json!({
        "type": "message",
        "role": role,
        "content": [{"type": "input_text", "text": text}]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_before_text() {
        let msgs = vec![json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "hi"},
                {"type": "thinking", "thinking": "hmm"},
            ]
        })];
        let out = reorder_anthropic_thinking_blocks(msgs);
        assert_eq!(out[0]["content"][0]["type"], "thinking");
        assert_eq!(out[0]["content"][1]["type"], "text");
    }

    #[test]
    fn only_thinking_adds_empty_text() {
        let msgs = vec![json!({
            "role": "assistant",
            "content": [{"type": "thinking", "thinking": "..."}]
        })];
        let out = reorder_anthropic_thinking_blocks(msgs);
        assert_eq!(out[0]["content"].as_array().unwrap().len(), 2);
        assert_eq!(out[0]["content"][1], json!({"type": "text", "text": ""}));
    }

    #[test]
    fn user_and_string_unchanged() {
        let msgs = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "hi"}]}),
            json!({"role": "assistant", "content": "hello"}),
        ];
        let out = reorder_anthropic_thinking_blocks(msgs.clone());
        assert_eq!(out, msgs);
    }
}
