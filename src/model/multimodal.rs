//! Expand `<MSWEA_MULTIMODAL_CONTENT>` markers into OpenAI content parts (G14).

use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

const DEFAULT_PATTERN: &str = concat!(
    r"(?s)<MSWEA_MULTIMODAL_CONTENT>\s*",
    r"<CONTENT_TYPE>(.*?)</CONTENT_TYPE>\s*",
    r"(.*?)",
    r"</MSWEA_MULTIMODAL_CONTENT>"
);

/// Expand multimodal markers in a message object. Empty `pattern` disables.
pub fn expand_multimodal_content(mut msg: Value, pattern: &str) -> Result<Value, String> {
    if pattern.is_empty() {
        return Ok(msg);
    }
    let re = if pattern == "default" || pattern == DEFAULT_PATTERN {
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| Regex::new(DEFAULT_PATTERN).expect("multimodal regex"))
            .clone()
    } else {
        Regex::new(pattern).map_err(|e| format!("invalid multimodal_regex: {e}"))?
    };

    let Some(content) = msg
        .get("content")
        .and_then(|c| c.as_str())
        .map(str::to_string)
    else {
        return Ok(msg);
    };
    if !re.is_match(&content) {
        return Ok(msg);
    }

    let mut parts: Vec<Value> = Vec::new();
    let mut last = 0usize;
    for caps in re.captures_iter(&content) {
        let m = caps.get(0).unwrap();
        if m.start() > last {
            let text = &content[last..m.start()];
            if !text.is_empty() {
                parts.push(json!({"type": "text", "text": text}));
            }
        }
        let ctype = caps
            .get(1)
            .map(|x| x.as_str().trim())
            .unwrap_or("image_url");
        let payload = caps.get(2).map(|x| x.as_str().trim()).unwrap_or("");
        if ctype == "image_url" {
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": payload }
            }));
        } else {
            parts.push(json!({"type": "text", "text": payload}));
        }
        last = m.end();
    }
    if last < content.len() {
        let text = &content[last..];
        if !text.is_empty() {
            parts.push(json!({"type": "text", "text": text}));
        }
    }
    if let Some(obj) = msg.as_object_mut() {
        obj.insert("content".into(), Value::Array(parts));
    }
    Ok(msg)
}

#[allow(dead_code)]
pub fn default_multimodal_pattern() -> &'static str {
    DEFAULT_PATTERN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_image_url() {
        let msg = json!({
            "role": "user",
            "content": "see <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>https://ex/a.png</MSWEA_MULTIMODAL_CONTENT> ok"
        });
        let out = expand_multimodal_content(msg, "default").unwrap();
        let parts = out["content"].as_array().unwrap();
        assert!(parts.iter().any(|p| p["type"] == "image_url"));
        assert!(parts.iter().any(|p| p["type"] == "text"));
    }

    #[test]
    fn empty_pattern_noop() {
        let msg = json!({"role":"user","content":"<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>u</MSWEA_MULTIMODAL_CONTENT>"});
        let out = expand_multimodal_content(msg.clone(), "").unwrap();
        assert_eq!(out, msg);
    }
}
