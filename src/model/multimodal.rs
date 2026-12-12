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

/// Expand multimodal markers. Empty `pattern` disables (returns content unchanged).
///
/// Matches mini `openai_multimodal.expand_multimodal_content`: non-empty pattern
/// converts string content to a list of parts (even when no markers match).
pub fn expand_multimodal_content(content: Value, pattern: &str) -> Result<Value, String> {
    if pattern.is_empty() {
        return Ok(content);
    }
    let re = if pattern == "default" || pattern == DEFAULT_PATTERN {
        static RE: OnceLock<Regex> = OnceLock::new();
        RE.get_or_init(|| Regex::new(DEFAULT_PATTERN).expect("multimodal regex"))
            .clone()
    } else {
        Regex::new(pattern).map_err(|e| format!("invalid multimodal_regex: {e}"))?
    };
    Ok(expand_with_re(content, &re))
}

fn expand_with_re(content: Value, re: &Regex) -> Value {
    match content {
        Value::String(s) => Value::Array(expand_content_string(&s, re)),
        Value::Array(arr) => Value::Array(
            arr.into_iter()
                .map(|item| expand_with_re(item, re))
                .collect(),
        ),
        Value::Object(mut map) => {
            if let Some(inner) = map.remove("content") {
                map.insert("content".into(), expand_with_re(inner, re));
            }
            Value::Object(map)
        }
        other => Value::String(other.to_string()),
    }
}

fn expand_content_string(content: &str, re: &Regex) -> Vec<Value> {
    let mut parts: Vec<Value> = Vec::new();
    let mut last = 0usize;
    let mut matched = false;
    for caps in re.captures_iter(content) {
        matched = true;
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
        // Mini only emits structured parts for image_url; unknown types are skipped.
        if ctype == "image_url" {
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": payload }
            }));
        }
        last = m.end();
    }
    if !matched {
        return vec![json!({"type": "text", "text": content})];
    }
    if last < content.len() {
        let text = &content[last..];
        if !text.is_empty() {
            parts.push(json!({"type": "text", "text": text}));
        }
    }
    parts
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

    #[test]
    fn non_empty_pattern_wraps_plain_text() {
        let msg = json!({"role": "user", "content": "hello"});
        let out = expand_multimodal_content(msg, "default").unwrap();
        assert_eq!(out["content"], json!([{"type": "text", "text": "hello"}]));
    }
}
