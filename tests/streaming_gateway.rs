//! Exercise the model boundary with local, synthetic OpenAI-compatible replies.
use bashcrab::model::{build_model, CommandOutput, LitellmConfig, LitellmModel, ModelBuildOpts};
use bashcrab::Model;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn gateway(server: &MockServer, stream: Option<bool>) -> Arc<dyn Model> {
    configured_gateway(server.uri(), stream, None)
}

fn configured_gateway(
    url: String,
    stream: Option<bool>,
    timeout_secs: Option<u64>,
) -> Arc<dyn Model> {
    let mut opts = ModelBuildOpts {
        model_name: Some("openai/deepseek/deepseek-v4.1-flash".into()),
        base_url: Some(url),
        timeout_secs,
        api_key: Some("synthetic-only".into()),
        model_kwargs: [
            ("reasoning_effort".into(), json!("low")),
            ("max_retries".into(), json!(0)),
        ]
        .into(),
        max_retries: Some(1),
        ..Default::default()
    };
    if let Some(stream) = stream {
        opts.model_kwargs.insert("stream".into(), json!(stream));
    }
    build_model(opts).unwrap()
}

#[tokio::test]
async fn reasoning_gateway_streams_one_complete_bash_action_and_keeps_usage() {
    let server = MockServer::start().await;
    let chunks = [
        json!({"choices":[{"index":0,"delta":{"role":"assistant","reasoning":"Synthetic ","content":""}}]}),
        json!({"choices":[{"index":0,"delta":{"reasoning":"plan.","content":"Checking "}}]}),
        json!({"choices":[{"index":0,"delta":{"content":"now.","tool_calls":[{"index":0,"id":"call-a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"printf "}}]}}]}),
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"ready\"}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":40,"completion_tokens":20,"cost":0.007,"completion_tokens_details":{"reasoning_tokens":4},"prompt_tokens_details":{"cached_tokens":32}}}),
    ];
    let mut body = String::from(": keepalive\r\n\r\n");
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\r\n\r\n"));
    }
    body.push_str("data: [DONE]\r\n\r\n");
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(
            json!({"stream":true, "stream_options":{"include_usage":true}}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(body, "text/event-stream; charset=utf-8"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let model = gateway(&server, None);
    let first = model
        .query(&[model.format_message("user", "Check readiness")])
        .await
        .unwrap();
    let actions = first.extra.actions.as_ref().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, "printf ready");
    assert_eq!(actions[0].tool_call_id.as_deref(), Some("call-a"));
    assert_eq!(first.rest["reasoning_content"], "Synthetic plan.");
    assert_eq!(first.extra.cost, Some(0.007));
    let usage = &first.extra.response.as_ref().unwrap()["usage"];
    assert_eq!(usage["prompt_tokens_details"]["cached_tokens"], 32);
    assert_eq!(usage["completion_tokens_details"]["reasoning_tokens"], 4);
}

#[tokio::test]
async fn streamed_gateway_preserves_signed_reasoning_for_the_next_request() {
    let server = MockServer::start().await;
    let signed = json!({"type":"reasoning.encrypted","format":"future","index":1,"id":"id-1","data":"opaque","signature":"keep","future":{"preserve":true}});
    let chunks = [
        json!({"choices":[{"index":0,"delta":{"reasoning":"Synthetic ","reasoning_details":[{"index":0,"type":"reasoning.text","text":"Synthetic ","format":"unknown"}]}}]}),
        json!({"choices":[{"index":0,"delta":{"reasoning":"plan.","reasoning_details":[{"index":0,"type":"reasoning.text","text":"plan.","format":"unknown"}, signed]}}]}),
        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"true\"}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"cost":0.01}}),
    ];
    let body = chunks
        .iter()
        .map(|c| format!("data: {c}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let model = gateway(&server, None);
    let mut history = vec![model.format_message("user", "Run a check")];
    let first = model.query(&history).await.unwrap();
    let obs = model
        .format_observation_messages(
            first.extra.actions.as_ref().unwrap(),
            &[CommandOutput::default()],
            &Default::default(),
        )
        .unwrap();
    history.push(first);
    history.extend(obs);
    model.query(&history).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let next: Value = serde_json::from_slice(&requests[1].body).unwrap();
    let assistant = &next["messages"][1];
    assert_eq!(
        assistant["reasoning_details"],
        json!([{"index":0,"type":"reasoning.text","text":"Synthetic plan.","format":"unknown"},signed])
    );
    assert_eq!(assistant["reasoning_content"], "Synthetic plan.");
}

#[tokio::test]
async fn failed_or_truncated_gateway_stream_never_releases_a_bash_call() {
    for ending in [
        "data: [DONE]\n\n",
        "data: {\"choices\":[{\"index\":1,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"error\":{\"message\":\"stream failed\"},\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"error\"}]}\n\ndata: [DONE]\n\n",
    ] {
        let server = MockServer::start().await;
        let call = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call-a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"printf nope\"}"}}]}}],"usage":{"cost":0.001}});
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)
            .set_body_raw(format!("data: {call}\n\n{ending}"), "text/event-stream")).mount(&server).await;
        let model = gateway(&server, None);
        assert!(model.query(&[model.format_message("user","Check")]).await.is_err(), "accepted incomplete stream ending {ending}");
    }
}

#[tokio::test]
async fn a_gateway_rejecting_auto_streaming_gets_json_on_the_next_attempt() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"stream":true})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error":{"type":"invalid_request_error","message":"stream_options is unsupported"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let reply: Value =
        serde_json::from_str(include_str!("fixtures/openrouter_reasoning_reply.json")).unwrap();
    Mock::given(method("POST"))
        .and(body_partial_json(json!({"stream":false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .expect(2)
        .mount(&server)
        .await;
    let model = LitellmModel::new(LitellmConfig {
        model_name: "openai/reasoning-model".into(),
        base_url: Some(server.uri()),
        api_key: Some("synthetic-only".into()),
        model_kwargs: [("reasoning_effort".into(), json!("low"))].into(),
        max_retries: 2,
        test_initial_backoff_ms: Some(5),
        ..Default::default()
    })
    .unwrap();
    for task in ["first", "next"] {
        let reply = model
            .query(&[model.format_message("user", task)])
            .await
            .unwrap();
        assert_eq!(reply.extra.actions.unwrap()[0].command, "printf synthetic");
    }
}

#[tokio::test]
async fn explicit_json_mode_keeps_the_gateway_request_non_streaming() {
    let server = MockServer::start().await;
    let reply: Value =
        serde_json::from_str(include_str!("fixtures/openrouter_reasoning_reply.json")).unwrap();
    Mock::given(method("POST"))
        .and(body_partial_json(
            json!({"stream":false,"reasoning_effort":"low"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(reply))
        .expect(1)
        .mount(&server)
        .await;
    let model = gateway(&server, Some(false));
    let reply = model
        .query(&[model.format_message("user", "check")])
        .await
        .unwrap();
    assert_eq!(reply.extra.actions.unwrap()[0].command, "printf synthetic");
}

#[tokio::test]
async fn streaming_carries_distinct_provider_reasoning_fields() {
    let server = MockServer::start().await;
    let event = json!({"choices":[{"index":0,"delta":{"reasoning":"provider trace","reasoning_content":"native trace","tool_calls":[{
        "index":0,"id":"call-a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"true\"}"}
    }]},"finish_reason":"tool_calls"}],"usage":{"cost":0.001}});
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!("data: {event}\n\ndata: [DONE]\n\n"),
            "text/event-stream",
        ))
        .mount(&server)
        .await;
    let model = gateway(&server, Some(true));
    let reply = model
        .query(&[model.format_message("user", "check")])
        .await
        .unwrap();
    assert_eq!(reply.rest["reasoning_content"], "native trace");
    assert_eq!(reply.rest["reasoning"], "provider trace");
}

#[tokio::test]
async fn a_gateway_can_split_one_event_across_data_lines() {
    let server = MockServer::start().await;
    let event = json!({"choices":[{"index":0,"delta":{"tool_calls":[{
        "index":0,"id":"call-a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"printf 🦀\"}"}
    }]},"finish_reason":"tool_calls"}],"usage":{"cost":0.007}});
    let data = serde_json::to_string_pretty(&event).unwrap();
    let mut body = String::from(": heartbeat\r\n\r\nevent: message\r\n");
    for line in data.lines() {
        body.push_str(&format!("data: {line}\r\n"));
    }
    body.push_str("\r\ndata: [DONE]\r\n\r\n");
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(body, "text/event-stream; charset=utf-8"),
        )
        .expect(1)
        .mount(&server)
        .await;
    let model = gateway(&server, None);
    let reply = model
        .query(&[model.format_message("user", "check")])
        .await
        .unwrap();
    let actions = reply.extra.actions.unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, "printf 🦀");
    assert_eq!(reply.extra.cost, Some(0.007));
}

#[tokio::test]
async fn active_reasoning_can_outlive_a_minute_but_idle_and_explicit_limits_still_apply() {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Advance only the long pauses between reads. Establish the TCP connection
    // and exchange the actual bytes on a running clock.
    for (timeout, gaps, succeeds) in [
        (None, vec![35, 35], true),
        (None, vec![65], false),
        (None, vec![45; 7], false),
        (Some(60), vec![35, 35], false),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model = configured_gateway(
            format!("http://{}", listener.local_addr().unwrap()),
            None,
            timeout,
        );
        let query =
            tokio::spawn(
                async move { model.query(&[model.format_message("user", "check")]).await },
            );
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.set_nodelay(true).unwrap();
        let mut buf = [0; 8192];
        assert!(socket.read(&mut buf).await.unwrap() > 0);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        for gap in gaps {
            socket.write_all(b": working\n\n").await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(gap)).await;
            tokio::time::resume();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        if !query.is_finished() {
            let data = json!({"choices":[{"index":0,"delta":{"tool_calls":[{
                "index":0,"id":"a","type":"function","function":{"name":"bash","arguments":"{\"command\":\"true\"}"}
            }]},"finish_reason":"tool_calls"}],"usage":{"cost":0.001}});
            socket
                .write_all(format!("data: {data}\n\ndata: [DONE]\n\n").as_bytes())
                .await
                .unwrap();
        }
        drop(socket);
        let result = query.await.unwrap();
        if succeeds {
            assert_eq!(result.unwrap().extra.actions.unwrap()[0].command, "true");
        } else {
            let error = result.unwrap_err();
            assert_eq!(
                error.messages()[0].extra.exit_status.as_deref(),
                Some("Timeout")
            );
        }
    }
}
