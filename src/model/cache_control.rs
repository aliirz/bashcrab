//! Anthropic-style prompt cache markers (mini `cache_control.py`, G13).

use serde_json::{json, Value};

/// Apply `default_end` cache control: clear earlier marks, set ephemeral on last message.
pub fn set_cache_control(messages: Vec<Value>, mode: Option<&str>) -> Result<Vec<Value>, String> {
    let Some(mode) = mode else {
        return Ok(messages);
    };
    if mode != "default_end" {
        return Err(format!("Invalid mode: {mode}"));
    }
    let mut messages = messages;
    let len = messages.len();
    for (i, entry) in messages.iter_mut().enumerate() {
        clear_cache_control(entry);
        if i + 1 == len {
            apply_cache_control(entry);
        }
    }
    Ok(messages)
}

fn clear_cache_control(entry: &mut Value) {
    if let Some(obj) = entry.as_object_mut() {
        if let Some(Value::Array(arr)) = obj.get_mut("content") {
            if let Some(Value::Object(first)) = arr.first_mut() {
                first.remove("cache_control");
            }
        }
        obj.remove("cache_control");
    }
}

fn apply_cache_control(entry: &mut Value) {
    let Some(obj) = entry.as_object_mut() else {
        return;
    };
    let role = obj
        .get("role")
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .to_string();

    match obj.get("content") {
        None | Some(Value::Null) => {
            obj.insert("cache_control".into(), json!({"type": "ephemeral"}));
        }
        Some(Value::String(text)) => {
            let text = text.clone();
            obj.insert(
                "content".into(),
                json!([{
                    "type": "text",
                    "text": text,
                    "cache_control": {"type": "ephemeral"}
                }]),
            );
        }
        Some(Value::Array(_)) => {
            if let Some(Value::Array(arr)) = obj.get_mut("content") {
                if let Some(Value::Object(first)) = arr.first_mut() {
                    first.insert("cache_control".into(), json!({"type": "ephemeral"}));
                }
            }
            if role == "tool" {
                // mini workaround: move cache_control to message level for tool role
                if let Some(Value::Array(arr)) = obj.get_mut("content") {
                    if let Some(Value::Object(first)) = arr.first_mut() {
                        first.remove("cache_control");
                    }
                }
                obj.insert("cache_control".into(), json!({"type": "ephemeral"}));
            }
        }
        _ => {}
    }
}

/// Auto-enable `default_end` for Claude-family model names when unset.
pub fn auto_cache_control_for_model(model_name: &str, configured: Option<&str>) -> Option<String> {
    if configured.is_some() {
        return configured.map(|s| s.to_string());
    }
    let lower = model_name.to_lowercase();
    if ["anthropic", "sonnet", "opus", "claude"]
        .iter()
        .any(|s| lower.contains(s))
    {
        Some("default_end".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_end_marks_last_only() {
        let msgs = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "user", "content": "hi"}),
        ];
        let out = set_cache_control(msgs, Some("default_end")).unwrap();
        assert!(out[0].pointer("/content/0/cache_control").is_none());
        assert_eq!(
            out[1]["content"][0]["cache_control"],
            json!({"type": "ephemeral"})
        );
    }

    #[test]
    fn tool_role_puts_cache_on_message() {
        let msgs = vec![json!({
            "role": "tool",
            "content": [{"type": "text", "text": "out"}]
        })];
        let out = set_cache_control(msgs, Some("default_end")).unwrap();
        assert_eq!(out[0]["cache_control"], json!({"type": "ephemeral"}));
        assert!(out[0]["content"][0].get("cache_control").is_none());
    }

    #[test]
    fn auto_for_claude() {
        assert_eq!(
            auto_cache_control_for_model("anthropic/claude-sonnet-4", None).as_deref(),
            Some("default_end")
        );
        assert_eq!(auto_cache_control_for_model("openai/gpt-4o", None), None);
    }
}
