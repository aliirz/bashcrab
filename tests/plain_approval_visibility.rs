//! Commands must be visible before PlainUi asks for approval.

use assert_cmd::{cargo::cargo_bin, Command};
use serde_json::{json, Value};
use std::time::Duration;

fn check_approval_display(message: Value, commands: &[&str]) {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("test-config.yaml");
    let trajectory = root.path().join("trajectory.json");
    std::fs::write(
        &config,
        serde_json::to_string(&json!({
            "agent": {
                "mode": "confirm",
                "system_template": "Synthetic approval test",
                "instance_template": "{{task}}",
                "cost_limit": 0,
                "confirm_exit": false
            },
            "model": {
                "model_class": "deterministic",
                "model_name": "synthetic",
                "outputs": [message]
            },
            "environment": {"cwd": root.path()}
        }))
        .unwrap(),
    )
    .unwrap();

    // No inherited credentials, dotenv, private configuration, or network model.
    // EOF at confirmation prevents execution, so later command output cannot
    // accidentally satisfy the visibility assertion.
    let output = Command::new(cargo_bin("bashcrab"))
        .env_clear()
        .env("HOME", root.path())
        .env("BASHCRAB_GLOBAL_CONFIG_DIR", root.path().join("global"))
        .env("MSWEA_GLOBAL_CONFIG_DIR", root.path().join("global"))
        .env("BASHCRAB_CONFIGURED", "true")
        .env("MSWEA_CONFIGURED", "true")
        .current_dir(root.path())
        .arg("-c")
        .arg(&config)
        .arg("-o")
        .arg(&trajectory)
        .args(["-t", "review synthetic commands"])
        .write_stdin("")
        .timeout(Duration::from_secs(15))
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stdout}\n{stderr}");
    assert!(stderr.contains("Aborted."), "{stdout}\n{stderr}");
    assert!(!stdout.contains("$ echo"), "commands must await approval");

    let saved: Value = serde_json::from_slice(&std::fs::read(trajectory).unwrap()).unwrap();
    let saved_message = &saved["messages"][2];
    for (field, value) in message.as_object().unwrap() {
        if field != "extra" {
            assert_eq!(&saved_message[field], value, "saved field {field}");
        }
    }
    assert_eq!(
        saved_message["extra"]["actions"],
        message["extra"]["actions"]
    );

    let prompt = stdout.find("Execute 1 action(s)?").expect(&stdout);
    assert!(stdout[..prompt].contains("bashcrab (step 1, $0.00):"));
    for command in commands {
        assert!(
            stdout[..prompt].contains(command),
            "command {command:?} must be shown before confirmation:\n{stdout}"
        );
    }
}

#[test]
fn null_content_tool_call_is_shown_before_confirmation() {
    check_approval_display(
        json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "call-one",
                "type": "function",
                "function": {
                    "name": "bash",
                    "arguments": "{\"command\":\"echo approval_single\"}"
                }
            }],
            "extra": {"actions": [{"command": "echo approval_single", "tool_call_id": "call-one"}]}
        }),
        &["echo approval_single"],
    );
}

#[test]
fn every_tool_call_in_a_batch_is_shown_before_confirmation() {
    for content in [Value::Null, json!("I will run both commands.")] {
        check_approval_display(
            json!({
                "role": "assistant",
                "content": content,
                "tool_calls": [
                    {"id": "first", "type": "function", "function": {
                        "name": "bash", "arguments": "{\"command\":\"echo batch_first\"}"
                    }},
                    {"id": "second", "type": "function", "function": {
                        "name": "bash", "arguments": {"command": "echo batch_second"}
                    }}
                ],
                "extra": {"actions": [
                    {"command": "echo batch_first", "tool_call_id": "first"},
                    {"command": "echo batch_second", "tool_call_id": "second"}
                ]}
            }),
            &["echo batch_first", "echo batch_second"],
        );
    }
}

#[test]
fn supported_message_formats_show_commands_before_confirmation() {
    for mut message in [
        json!({"role": "assistant", "content": "Plan\n```bash\necho format_command\n```"}),
        json!({"role": "assistant", "content": [
            {"type": "text", "text": "Plan"},
            {"type": "tool_use", "id": "format-call", "name": "bash",
             "input": {"command": "echo format_command"}}
        ]}),
        json!({"object": "response", "content": null, "output": [
            {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "Plan"}
            ]},
            {"type": "function_call", "call_id": "format-call", "name": "bash",
             "arguments": "{\"command\":\"echo format_command\"}"}
        ]}),
        json!({"type": "function_call", "call_id": "format-call", "name": "bash",
               "content": null, "arguments": "{\"command\":\"echo format_command\"}"}),
    ] {
        message["extra"] = json!({"actions": [
            {"command": "echo format_command", "tool_call_id": "format-call"}
        ]});
        check_approval_display(message, &["echo format_command"]);
    }
}
