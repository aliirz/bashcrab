//! Two-turn synthetic replay; no provider credentials or external requests.
use bashcrab::model::{build_model, CommandOutput, ModelBuildOpts};
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn compatible_routes_preserve_reasoning_without_duplicate_response_payloads() {
    for (class, name) in [
        (None, "openrouter/openai/gpt-4o"),
        (None, "openai/deepseek-v4.1-flash"),
        (None, "deepseek/deepseek-chat"),
        (Some("openrouter"), "openai/gpt-4o"),
    ] {
        for native_content in [false, true] {
            let mut reply: Value =
                serde_json::from_str(include_str!("fixtures/openrouter_reasoning_reply.json"))
                    .unwrap();
            reply["choices"][0]["message"]["reasoning"] = json!("Synthetic prior plan.");
            if native_content {
                reply["choices"][0]["message"]["reasoning_content"] =
                    json!("Native prior reasoning.");
            }
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .and(header("authorization", "Bearer synthetic-only"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&reply))
                .expect(2)
                .mount(&server)
                .await;
            let model = build_model(ModelBuildOpts {
                model_name: Some(name.into()),
                model_class: class.map(str::to_owned),
                base_url: Some(server.uri()),
                api_key: Some("synthetic-only".into()),
                cost_tracking: Some("ignore_errors".into()),
                max_retries: Some(1),
                ..Default::default()
            })
            .unwrap();
            let mut history = vec![model.format_message("user", "Run the synthetic command")];
            let first = model.query(&history).await.unwrap();
            let actions = first.extra.actions.as_ref().unwrap();
            assert_eq!(actions[0].command, "printf synthetic");
            let observations = model
                .format_observation_messages(
                    actions,
                    &[CommandOutput {
                        output: "synthetic".into(),
                        ..Default::default()
                    }],
                    &Default::default(),
                )
                .unwrap();
            // Replayed history must survive trajectory serialization too.
            history.push(serde_json::from_value(serde_json::to_value(&first).unwrap()).unwrap());
            history.extend(observations);
            model.query(&history).await.unwrap();
            let requests = server.received_requests().await.unwrap();
            let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
            let assistant = &second["messages"][1];
            assert_eq!(
                assistant["reasoning_details"], reply["choices"][0]["message"]["reasoning_details"],
                "{name}"
            );
            if native_content {
                assert_eq!(assistant["reasoning"], "Synthetic prior plan.", "{name}");
            } else {
                assert!(assistant.get("reasoning").is_none(), "{name}");
            }
            if native_content {
                assert_eq!(
                    assistant["reasoning_content"], "Native prior reasoning.",
                    "{name}"
                );
            } else if class.is_none() {
                assert_eq!(
                    assistant["reasoning_content"], "Synthetic prior plan.",
                    "{name}"
                );
            }
            assert_eq!(
                assistant["tool_calls"],
                reply["choices"][0]["message"]["tool_calls"]
            );
            assert_eq!(assistant["content"], "Running the synthetic command.");
            assert!(assistant.get("extra").is_none());
            assert_eq!(second["messages"][2]["role"], "tool");
            assert_eq!(second["messages"][2]["tool_call_id"], "synthetic-call");
            assert_eq!(second["tools"][0]["function"]["name"], "bash");
            let metadata = first.extra.response.as_ref().unwrap();
            assert!(metadata["choices"][0].get("message").is_none());
            assert_eq!(metadata["choices"][0]["finish_reason"], "tool_calls");
            assert_eq!(metadata["usage"]["cost"], 0.001);
            let serialized = serde_json::to_string(&first).unwrap();
            assert_eq!(serialized.matches("synthetic-opaque-data").count(), 1);
            assert_eq!(
                serialized.matches("Running the synthetic command.").count(),
                1
            );
        }
    }
}

#[tokio::test]
async fn anthropic_thinking_replay_keeps_native_request_shape() {
    let server = MockServer::start().await;
    let thinking =
        json!({"type":"thinking", "thinking":"Synthetic plan", "signature":"synthetic-signature"});
    let reply = json!({
        "id":"msg_synthetic", "type":"message", "role":"assistant",
        "model":"claude-sonnet-4", "stop_reason":"tool_use", "stop_sequence":null,
        "content":[thinking, {"type":"tool_use", "id":"tool_synthetic", "name":"bash", "input":{"command":"printf synthetic"}}],
        "usage":{"input_tokens":10,"output_tokens":20}
    });
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .expect(2)
        .mount(&server)
        .await;
    let model = build_model(ModelBuildOpts {
        model_name: Some("anthropic/claude-sonnet-4".into()),
        base_url: Some(server.uri()),
        api_key: Some("synthetic-only".into()),
        cost_tracking: Some("ignore_errors".into()),
        max_retries: Some(1),
        ..Default::default()
    })
    .unwrap();
    let mut history = vec![
        model.format_message("system", "Synthetic system"),
        model.format_message("user", "Run a command"),
    ];
    let first = model.query(&history).await.unwrap();
    let observations = model
        .format_observation_messages(
            first.extra.actions.as_ref().unwrap(),
            &[CommandOutput {
                output: "synthetic".into(),
                ..Default::default()
            }],
            &Default::default(),
        )
        .unwrap();
    history.push(serde_json::from_value(serde_json::to_value(first).unwrap()).unwrap());
    history.extend(observations);
    model.query(&history).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert!(second["system"].to_string().contains("Synthetic system"));
    let messages = second["messages"].as_array().unwrap();
    for message in messages {
        assert!(matches!(
            message["role"].as_str(),
            Some("user" | "assistant")
        ));
        for field in [
            "tool_call_id",
            "tool_calls",
            "reasoning_content",
            "thinking_blocks",
        ] {
            assert!(message.get(field).is_none(), "{field}: {second}");
        }
    }
    let assistant = messages.iter().find(|m| m["role"] == "assistant").unwrap();
    let blocks = assistant["content"].as_array().unwrap();
    assert_eq!(blocks[0], thinking);
    assert!(blocks
        .iter()
        .any(|b| b["type"] == "tool_use" && b["id"] == "tool_synthetic"));
    let result = messages.last().unwrap();
    assert_eq!(result["role"], "user");
    assert!(result["content"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["type"] == "tool_result" && b["tool_use_id"] == "tool_synthetic"));
}

#[tokio::test]
async fn duplicated_plaintext_reasoning_is_replayed_once_without_trimming_history() {
    for class in [None, Some("openrouter")] {
        let server = MockServer::start().await;
        let mut reply: Value =
            serde_json::from_str(include_str!("fixtures/openrouter_reasoning_reply.json")).unwrap();
        let text = "Synthetic identical prior reasoning.";
        let msg = &mut reply["choices"][0]["message"];
        msg["reasoning"] = json!(text);
        // Some compatible gateways emit null alongside the reasoning alias.
        msg["reasoning_content"] = if class.is_none() {
            Value::Null
        } else {
            json!(text)
        };
        msg["reasoning_details"] =
            json!([{"type":"reasoning.text", "text":text, "format":"unknown", "index":0}]);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .expect(3)
            .mount(&server)
            .await;
        let model = build_model(ModelBuildOpts {
            model_name: Some("openai/deepseek/deepseek-v4.1-flash".into()),
            model_class: class.map(str::to_owned),
            base_url: Some(server.uri()),
            api_key: Some("synthetic".into()),
            cost_tracking: Some("ignore_errors".into()),
            max_retries: Some(1),
            ..Default::default()
        })
        .unwrap();
        let mut history = vec![model.format_message("user", "synthetic task")];
        for _ in 0..3 {
            let message = model.query(&history).await.unwrap();
            let observations = model
                .format_observation_messages(
                    message.extra.actions.as_ref().unwrap(),
                    &[CommandOutput {
                        output: "synthetic".into(),
                        ..Default::default()
                    }],
                    &Default::default(),
                )
                .unwrap();
            assert!(
                message.rest.contains_key("reasoning_details"),
                "saved audit data is unchanged"
            );
            history.push(message);
            history.extend(observations);
        }
        let requests = server.received_requests().await.unwrap();
        let third: Value = serde_json::from_slice(&requests[2].body).unwrap();
        let assistants: Vec<_> = third["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "assistant")
            .collect();
        assert_eq!(assistants.len(), 2);
        for message in assistants {
            assert_eq!(message["reasoning_content"], text);
            assert!(message.get("reasoning").is_none());
            assert!(message.get("reasoning_details").is_none());
        }
    }
}
