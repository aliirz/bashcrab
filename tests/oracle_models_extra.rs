//! Oracle: mini `tests/models/test_content_string.py` +
//! `tests/agents/test_multimodal.py` (expand_multimodal_content).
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
fn expand_plain_text_becomes_text_parts() {
    // Integ expand matches mini `_expand_content_string`: plain text → parts list.
    let msg = json!({"role": "user", "content": "Just plain text"});
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0]["type"], "text");
    assert_eq!(parts[0]["text"], "Just plain text");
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
        .any(|p| { p["type"] == "image_url" && p["image_url"]["url"] == "https://ex/a.png" }));
    assert!(parts
        .iter()
        .any(|p| p["type"] == "text" && p["text"] == "before "));
    assert!(parts
        .iter()
        .any(|p| p["type"] == "text" && p["text"] == " after"));
}

#[test]
fn expand_multiple_images() {
    let content = concat!(
        "First <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>image1.png</MSWEA_MULTIMODAL_CONTENT> ",
        "middle <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>image2.jpg</MSWEA_MULTIMODAL_CONTENT> end"
    );
    let msg = json!({"role": "user", "content": content});
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert_eq!(parts.len(), 5);
    assert_eq!(parts[0]["text"], "First ");
    assert_eq!(parts[1]["image_url"]["url"], "image1.png");
    assert_eq!(parts[2]["text"], " middle ");
    assert_eq!(parts[3]["image_url"]["url"], "image2.jpg");
    assert_eq!(parts[4]["text"], " end");
}

#[test]
fn expand_adjacent_images_no_text_between() {
    let content = concat!(
        "<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>img1</MSWEA_MULTIMODAL_CONTENT>",
        "<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>img2</MSWEA_MULTIMODAL_CONTENT>"
    );
    let msg = json!({"role": "user", "content": content});
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["image_url"]["url"], "img1");
    assert_eq!(parts[1]["image_url"]["url"], "img2");
}

#[test]
fn expand_multiline_and_whitespace_stripped_in_url() {
    let content = "Text  \n<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>  image_url  </MSWEA_MULTIMODAL_CONTENT>  \nMore text";
    let msg = json!({"role": "user", "content": content});
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert_eq!(parts[0]["text"], "Text  \n");
    assert_eq!(parts[1]["image_url"]["url"], "image_url");
    assert_eq!(parts[2]["text"], "  \nMore text");
}

#[test]
fn expand_data_url_image() {
    let msg = json!({
        "role": "user",
        "content": "<MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>data:image/png;base64,iVBORw0KGgoAAAANS</MSWEA_MULTIMODAL_CONTENT>"
    });
    let out = expand_multimodal_content(msg, "default").unwrap();
    let parts = out["content"].as_array().unwrap();
    assert_eq!(parts.len(), 1);
    assert!(parts[0]["image_url"]["url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));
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
