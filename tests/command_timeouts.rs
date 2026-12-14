use bashcrab::env::{Environment, LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::model::{bash_tool, parse_toolcall_actions, Action, ToolCallRef};
use serde_json::json;

#[test]
fn tool_timeout_schema_and_parse() {
    assert_eq!(
        bash_tool()["function"]["parameters"]["properties"]["timeout"]["type"],
        "integer"
    );
    let call = ToolCallRef {
        id: "x".into(),
        name: "bash".into(),
        arguments: json!({"command":"true", "timeout":120}).to_string(),
    };
    let actions = parse_toolcall_actions(&[call], "{{error}}", None, 0.0).unwrap();
    assert_eq!(actions[0].timeout, Some(120));
    let invalid = ToolCallRef {
        id: "x".into(),
        name: "bash".into(),
        arguments: json!({"command":"true", "timeout":"forever"}).to_string(),
    };
    assert!(parse_toolcall_actions(&[invalid], "{{error}}", None, 0.0).is_err());
}

#[test]
fn text_timeout_annotation() {
    let actions = bashcrab::model::parse_actions(
        "```bash\n# timeout: 120\nsleep 60\n```",
        r"```bash\n(.*?)\n```",
        "{{error}}",
        None,
        0.0,
    )
    .unwrap();
    assert_eq!(actions[0].timeout, Some(120));
}

#[tokio::test]
async fn timeout_keeps_partial_output_and_kills_children() {
    let dir = tempfile::tempdir().unwrap();
    let env = LocalEnvironment::new(LocalEnvironmentConfig {
        cwd: dir.path().display().to_string(),
        ..Default::default()
    });
    let action = Action {
        command: "echo partial; (sleep 3; echo leaked > leaked) & wait".into(),
        tool_call_id: None,
        timeout: Some(1),
    };
    let output = env.execute(&action, None, action.timeout).await.unwrap();
    assert!(output.output.contains("partial"));
    assert!(output.exception_info.contains("1 seconds"));
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert!(!dir.path().join("leaked").exists());
}
