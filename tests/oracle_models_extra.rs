//! Oracle: mini `tests/models/test_content_string.py` (+ multimodal expand).
//! G14 / G25 — content helpers and MSWEA multimodal markers.

use bashcrab::model::{expand_multimodal_content, Message};
use serde_json::json;

#[test]
fn message_content_str_empty_and_present() {
    let empty = Message::user("");
    assert_eq!(empty.content_str(), "");
    let mut none = Message::user("x");
    none.content = None;
    assert_eq!(none.content_str(), "");
    assert_eq!(Message::assistant("hi").content_str(), "hi");
}

#[test]
fn expand_multimodal_splits_text_and_image() {
    let msg = json!({
        "role": "user",
        "content": "before <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>https://ex/a.png</MSWEA_MULTIMODAL_CONTENT> after"
    });
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert!(parts
        .iter()
        .any(|p| p["type"] == "image_url" && p["image_url"]["url"] == "https://ex/a.png"));
    assert!(parts
        .iter()
        .any(|p| p["type"] == "text" && p["text"] == "before "));
    assert!(parts
        .iter()
        .any(|p| p["type"] == "text" && p["text"] == " after"));
}

#[test]
fn expand_multimodal_disabled_when_pattern_empty() {
    let msg = json!({
        "role": "user",
        "content": "<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>u</MSWEA_MULTIMODAL_CONTENT>"
    });
    let out = expand_multimodal_content(msg.clone(), "").unwrap();
    assert_eq!(out, msg);
}
