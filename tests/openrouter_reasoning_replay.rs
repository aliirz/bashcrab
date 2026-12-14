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
            assert_eq!(assistant["reasoning"], "Synthetic prior plan.", "{name}");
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
