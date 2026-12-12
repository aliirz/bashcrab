//! Oracle: mini models parse / openrouter_textbased action extraction.
//! G25 — fence parse + toolcall helpers.

use bashcrab::model::{
    default_format_error_template, default_toolcall_format_error_template, parse_actions,
    parse_toolcall_actions, ActionMode, ToolCallRef, DEFAULT_ACTION_REGEX,
};

#[test]
fn textbased_single_action_and_rejects() {
    let ok = parse_actions(
        "THOUGHT\n\n```mswea_bash_command\necho hi\n```\n",
        DEFAULT_ACTION_REGEX,
        default_format_error_template(),
        None,
        0.0,
    )
    .unwrap();
    assert_eq!(ok[0].command, "echo hi");

    let err = parse_actions(
        "no fence",
        DEFAULT_ACTION_REGEX,
        default_format_error_template(),
        None,
        0.02,
    )
    .unwrap_err();
    assert!(err.messages()[0].content_str().contains("Format error"));
}

#[test]
fn toolcall_bash_parses_command() {
    let calls = vec![ToolCallRef {
        id: "call_1".into(),
        name: "bash".into(),
        arguments: r#"{"command":"ls -la"}"#.into(),
    }];
    let actions =
        parse_toolcall_actions(&calls, default_toolcall_format_error_template(), None, 0.0)
            .expect("toolcall parse");
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, "ls -la");
    assert_eq!(actions[0].tool_call_id.as_deref(), Some("call_1"));
}

#[test]
fn model_class_openrouter_defaults() {
    assert_eq!(
        ActionMode::from_model_class(None).unwrap(),
        ActionMode::ToolCalling
    );
    assert_eq!(
        ActionMode::from_model_class(Some("openrouter")).unwrap(),
        ActionMode::ToolCalling
    );
    assert_eq!(
        ActionMode::from_model_class(Some("openrouter_textbased")).unwrap(),
        ActionMode::TextBased
    );
    // D269: litellm is the default class and uses tool-calling like mini.
    assert_eq!(
        ActionMode::from_model_class(Some("litellm")).unwrap(),
        ActionMode::ToolCalling
    );
}
