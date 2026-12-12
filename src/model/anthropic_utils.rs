//! Anthropic message shaping helpers (G12).

use serde_json::{json, Value};

/// Reorder thinking/redacted_thinking blocks before text in message content arrays.
///
/// Mirrors mini `models/utils/anthropic_utils.py`.
pub fn reorder_anthropic_thinking_blocks(messages: Vec<Value>) -> Vec<Value> {
    messages
        .into_iter()
        .map(|mut msg| {
            let Some(arr) = msg.get_mut("content").and_then(|c| c.as_array_mut()) else {
                return msg;
            };
            let mut thinking = Vec::new();
            let mut rest = Vec::new();
            for part in arr.drain(..) {
                let ty = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if ty == "thinking" || ty == "redacted_thinking" {
                    thinking.push(part);
                } else {
                    rest.push(part);
                }
            }
            thinking.append(&mut rest);
            *arr = thinking;
            msg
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
}
