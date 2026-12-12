//! Oracle: mini `tests/models/test_anthropic_utils.py`.
//! G12 — reorder thinking / redacted_thinking before text blocks.

use bashcrab::model::reorder_anthropic_thinking_blocks;
use serde_json::json;

#[test]
fn no_thinking_unchanged() {
    let msgs = vec![json!({
        "role": "assistant",
        "content": [{"type": "text", "text": "hello"}]
    })];
    let out = reorder_anthropic_thinking_blocks(msgs.clone());
    assert_eq!(out, msgs);
}

#[test]
fn thinking_already_first_unchanged() {
    let msgs = vec![json!({
        "role": "assistant",
        "content": [
            {"type": "thinking", "thinking": "..."},
            {"type": "text", "text": "hello"},
        ]
    })];
    let out = reorder_anthropic_thinking_blocks(msgs.clone());
    assert_eq!(out, msgs);
}

#[test]
fn thinking_after_text_reordered() {
    let msgs = vec![json!({
        "role": "assistant",
        "content": [
            {"type": "text", "text": "hello"},
            {"type": "thinking", "thinking": "..."},
        ]
    })];
    let out = reorder_anthropic_thinking_blocks(msgs);
    assert_eq!(out[0]["content"][0]["type"], "thinking");
    assert_eq!(out[0]["content"][1]["type"], "text");
}

#[test]
fn multiple_thinking_and_redacted_before_text() {
    let msgs = vec![json!({
        "role": "assistant",
        "content": [
            {"type": "text", "text": "a"},
            {"type": "thinking", "thinking": "1"},
            {"type": "text", "text": "b"},
            {"type": "redacted_thinking"},
        ]
    })];
    let out = reorder_anthropic_thinking_blocks(msgs);
    let types: Vec<&str> = out[0]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["type"].as_str().unwrap())
        .collect();
    assert_eq!(types, vec!["thinking", "redacted_thinking", "text", "text"]);
}

#[test]
fn string_content_passthrough() {
    let msgs = vec![json!({"role": "user", "content": "plain"})];
    let out = reorder_anthropic_thinking_blocks(msgs.clone());
    assert_eq!(out, msgs);
}
