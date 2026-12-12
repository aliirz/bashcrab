//! Two-turn synthetic replay; no provider credentials or external requests.
use bashcrab::model::{build_model, CommandOutput, ModelBuildOpts};
use serde_json::{json, Value};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn implicit_litellm_and_native_openrouter_preserve_reasoning_across_two_turns() {
    let reply: Value =
        serde_json::from_str(include_str!("fixtures/openrouter_reasoning_reply.json")).unwrap();
    let details = &reply["choices"][0]["message"]["reasoning_details"];
    let mut evidence = Vec::new();
    for class in [None, Some("openrouter")] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer synthetic-only"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&reply))
            .expect(2)
            .mount(&server)
            .await;
        let model = build_model(ModelBuildOpts {
            model_name: Some(
                if class.is_none() {
                    "openrouter/openai/gpt-4o"
                } else {
                    "openai/gpt-4o"
                }
                .into(),
            ),
            model_class: class.map(str::to_owned),
            base_url: Some(server.uri()),
            api_key: Some("synthetic-only".into()),
            cost_tracking: Some("ignore_errors".into()),
            max_retries: Some(1),
            ..Default::default()
        })
        .unwrap();
        let info = model.serialize_info();
        assert!(info["model_type"]
            .as_str()
            .unwrap()
            .contains(if class.is_none() {
                "LitellmModel"
            } else {
                "OpenRouterModel"
            }));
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
        // Exercise persisted trajectory history as well as the in-memory turn.
        history.push(serde_json::from_value(serde_json::to_value(&first).unwrap()).unwrap());
        history.extend(observations);
        model.query(&history).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
        evidence.push((class, first, second));
    }
    // Collect both transports before asserting, so the native control is replayed
    // even when the implicit path regresses.
    for (class, first, second) in evidence {
        assert_eq!(
            first.rest.get("reasoning_details"),
            Some(details),
            "{class:?}: reply"
        );
        assert_eq!(
            first.extra.response.as_ref().unwrap()["choices"][0]["message"]["reasoning_details"],
            *details,
            "{class:?}: saved response"
        );
        let assistant = &second["messages"][1];
        assert_eq!(
            assistant["reasoning_details"], *details,
            "{class:?}: next request"
        );
        assert_eq!(assistant["content"], "Running the synthetic command.");
        assert_eq!(
            assistant["tool_calls"],
            reply["choices"][0]["message"]["tool_calls"]
        );
        for field in ["thinking_blocks", "reasoning_content", "extra"] {
            assert!(
                assistant.get(field).is_none(),
                "{class:?}: metadata leaked into {field}"
            );
        }
        assert!(assistant["provider_specific_fields"].is_null());
        assert!(second.get("reasoning_details").is_none());
        assert!(second.get("extra_body").is_none());
        assert_eq!(second["messages"][2]["role"], "tool");
        assert_eq!(second["messages"][2]["tool_call_id"], "synthetic-call");
        assert_eq!(second["tools"][0]["function"]["name"], "bash");
        assert_eq!(first.content_str(), "Running the synthetic command.");
        assert_ne!(assistant["content"], json!(details));
    }
}
