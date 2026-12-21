//! ChatGPT plan requests are stateless. Only a completed SSE response is actionable.
use super::{
    bash_tool_response_api, format_toolcall_observation_messages, global_model_stats,
    parse_toolcall_actions_response, Action, CommandOutput, Message, MessageContent, MessageExtra,
    Model, ModelBuildOpts, ModelClass,
};
use crate::{
    chatgpt,
    error::{AgentFlowError, BashcrabError},
};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

pub(super) struct ChatGpt {
    slug: String,
    http: reqwest::Client,
    observation: String,
    format_error: String,
    timeout: Duration,
    effort: Option<String>,
}

impl ChatGpt {
    pub(super) fn new(slug: &str, opts: &ModelBuildOpts) -> crate::error::Result<Self> {
        if !crate::model_picker::valid_model_id(slug) || slug.contains('/') {
            return Err(BashcrabError::Config(
                "Expected chatgpt/<model slug>".into(),
            ));
        }
        if opts.base_url.is_some()
            || opts.api_key.is_some()
            || opts.portkey_provider.is_some()
            || opts
                .model_class
                .as_deref()
                .is_some_and(|s| !s.is_empty() && s != "litellm")
            || opts
                .model_kwargs
                .keys()
                .any(|k| !matches!(k.as_str(), "drop_params" | "reasoning_effort"))
        {
            return Err(BashcrabError::Config("ChatGPT uses direct plan sign-in. Remove API credentials, provider overrides and unsupported model options.".into()));
        }
        let defaults = opts.to_openrouter_config(ModelClass::OpenRouterResponse);
        Ok(Self {
            slug: slug.to_owned(),
            http: chatgpt::client()
                .map_err(|_| BashcrabError::Config("Cannot create ChatGPT client".into()))?,
            observation: defaults.observation_template,
            format_error: defaults.format_error_template,
            effort: opts
                .model_kwargs
                .get("reasoning_effort")
                .and_then(Value::as_str)
                .map(str::to_owned),
            timeout: Duration::from_secs(opts.timeout_secs.unwrap_or(300)),
        })
    }

    async fn request(&self, messages: &[Message]) -> Result<Value> {
        let token = chatgpt::token(&self.http).await?;
        let mut request = body(&self.slug, messages);
        if let Some(effort) = &self.effort {
            request["reasoning"] = json!({"effort":effort});
        }
        let response = self
            .http
            .post("https://api.openai.com/v1/responses")
            .timeout(self.timeout)
            .bearer_auth(token)
            .json(&request)
            .send()
            .await
            .map_err(|_| anyhow!("ChatGPT connection failed or timed out"))?;
        match response.status().as_u16() {
            200 => {}
            401 => bail!("ChatGPT session expired. Run `bashcrab auth login chatgpt`."),
            403 => bail!("ChatGPT plan access denied. Check model and workspace permissions."),
            429 => bail!("ChatGPT usage or rate limit reached. Check your plan and retry later."),
            code => bail!("ChatGPT request failed (HTTP {code})"),
        }
        completed(response.bytes_stream()).await
    }
}

// Keep Chat Completions shaped messages for switching providers. Replay protected
// reasoning only on the ChatGPT route, never in another provider's API payload.
fn body(slug: &str, messages: &[Message]) -> Value {
    let mut input = Vec::new();
    for msg in messages {
        match msg.role.as_str() {
            "tool" => input.push(json!({
                "type": "function_call_output",
                "call_id": msg.rest.get("tool_call_id"),
                "output": msg.content_str(),
            })),
            "assistant" => {
                if let Some(items) = msg
                    .extra
                    .other
                    .get("chatgpt_output")
                    .and_then(Value::as_array)
                {
                    input.extend(items.iter().cloned());
                    continue;
                }
                let text = msg.content_str();
                if !text.is_empty() {
                    input.push(json!({"role": "assistant", "content": text}));
                }
                if let Some(calls) = msg.rest.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        input.push(json!({
                            "type": "function_call",
                            "namespace": "bashcrab",
                            "name": call["function"]["name"],
                            "arguments": call["function"]["arguments"],
                            "call_id": call["id"],
                        }));
                    }
                }
            }
            "system" | "developer" => {
                input.push(json!({"role": "developer", "content": msg.content_str()}));
            }
            "user" => input.push(json!({"role": "user", "content": msg.content_str()})),
            _ => {}
        }
    }
    let mut tool = bash_tool_response_api();
    tool["strict"] = json!(false);
    tool["parameters"]["additionalProperties"] = json!(false);
    json!({
        "model": slug,
        "stream": true,
        "store": false,
        "input": input,
        "include": ["reasoning.encrypted_content"],
        "tools": [{
            "type": "namespace",
            "name": "bashcrab",
            "description": "Execute local shell commands through Bashcrab.",
            "tools": [tool]
        }]
    })
}

async fn completed<S, E>(stream: S) -> Result<Value>
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, E>> + Unpin,
    E: std::fmt::Debug,
{
    let mut events = stream.eventsource();
    while let Some(event) = events.next().await {
        let event = event.map_err(|_| anyhow!("ChatGPT stream interrupted"))?;
        let data: Value =
            serde_json::from_str(&event.data).context("Invalid ChatGPT stream event")?;
        match data["type"].as_str() {
            Some("response.completed") if data["response"]["status"] == "completed" => {
                return Ok(data["response"].clone())
            }
            Some("response.failed" | "error") => {
                let code = data
                    .pointer("/response/error/code")
                    .or_else(|| data.pointer("/error/code"))
                    .or_else(|| data.get("code"))
                    .and_then(Value::as_str);
                match code {
                    Some("subscription_sharing_usage_limit_exceeded") => {
                        bail!("ChatGPT plan limit reached. Check your allowance or retry later.")
                    }
                    Some("subscription_sharing_usage_unavailable") => bail!(
                        "ChatGPT plan usage unavailable. Check workspace and sharing settings."
                    ),
                    _ => bail!("ChatGPT inference failed before completion"),
                }
            }
            Some("response.incomplete" | "response.completed" | "response.cancelled") => {
                bail!("ChatGPT response was incomplete")
            }
            _ => {} // Ignore provisional text and arguments. The terminal event contains full output.
        }
    }
    bail!("ChatGPT stream ended before completion")
}

fn fatal(e: impl std::fmt::Display) -> AgentFlowError {
    AgentFlowError::fatal("ChatGPTError", e.to_string(), e.to_string())
}

fn assistant(
    response: Value,
    history: &[Message],
    format_error: &str,
    conversation: bool,
) -> Result<Message, AgentFlowError> {
    let output = response["output"]
        .as_array()
        .ok_or_else(|| fatal("Missing ChatGPT output"))?;
    let mut ids = HashSet::new();
    let mut calls = Vec::new();
    let mut texts = Vec::new();
    for item in output {
        match item["type"].as_str() {
            Some("function_call") => {
                let id = item["call_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| fatal("Missing Bash call ID"))?;
                if !ids.insert(id)
                    || history.iter().any(|m| {
                        m.rest.get("tool_call_id").is_some_and(|v| v == id)
                            || m.extra
                                .actions
                                .iter()
                                .flatten()
                                .any(|a| a.tool_call_id.as_deref() == Some(id))
                    })
                {
                    return Err(fatal("Duplicate Bash call ID"));
                }
                if item["name"] != "bash"
                    || item.get("namespace").is_some_and(|ns| ns != "bashcrab")
                    || item.get("status").is_some_and(|s| s != "completed")
                    || !item["arguments"].is_string()
                {
                    return Err(fatal("Unexpected or incomplete ChatGPT tool call"));
                }
                calls.push(json!({"type":"function","id":id,"function":{"name":"bash","arguments":item["arguments"]}}));
            }
            Some("message") => {
                for block in item["content"].as_array().into_iter().flatten() {
                    if let Some(text) = block["text"].as_str().or_else(|| block["refusal"].as_str())
                    {
                        texts.push(text);
                    }
                }
            }
            Some("reasoning") => {}
            _ => return Err(fatal("Unexpected ChatGPT output item")),
        }
    }
    let text = texts.join("\n");
    let actions = if conversation && calls.is_empty() && !text.trim().is_empty() {
        vec![]
    } else {
        parse_toolcall_actions_response(output, format_error, Some("completed"), 0.0).map_err(
            |mut e| {
                if let AgentFlowError::Format { messages } = &mut e {
                    for msg in messages {
                        msg.extra.cost = None;
                    }
                }
                e
            },
        )?
    };
    let mut rest = HashMap::new();
    if !calls.is_empty() {
        rest.insert("tool_calls".into(), json!(calls));
    }
    let mut extra = MessageExtra {
        actions: Some(actions),
        response: Some(json!({"usage":response["usage"],"model":response["model"]})),
        ..Default::default()
    };
    extra
        .other
        .insert("chatgpt_output".into(), response["output"].clone());
    Ok(Message {
        role: "assistant".into(),
        content: Some(MessageContent::Text(text)),
        extra,
        rest,
    })
}

impl ChatGpt {
    async fn turn(
        &self,
        messages: &[Message],
        conversation: bool,
    ) -> Result<Message, AgentFlowError> {
        let response = self.request(messages).await.map_err(fatal)?;
        global_model_stats().add(0.0).map_err(fatal)?;
        assistant(response, messages, &self.format_error, conversation)
    }
}

#[async_trait]
impl Model for ChatGpt {
    fn is_chatgpt_plan(&self) -> bool {
        true
    }
    async fn query(&self, messages: &[Message]) -> Result<Message, AgentFlowError> {
        self.turn(messages, false).await
    }
    async fn query_conversation(&self, messages: &[Message]) -> Result<Message, AgentFlowError> {
        self.turn(messages, true).await
    }
    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        vars: &HashMap<String, Value>,
    ) -> crate::error::Result<Vec<Message>> {
        Ok(format_toolcall_observation_messages(
            actions,
            outputs,
            &self.observation,
            vars,
        )?)
    }
    fn get_template_vars(&self) -> HashMap<String, Value> {
        HashMap::from([("model_name".into(), json!(format!("chatgpt/{}", self.slug)))])
    }
    fn serialize_info(&self) -> Value {
        json!({"model":{"model_name":format!("chatgpt/{}",self.slug),"billing":"chatgpt_plan"}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call() -> Value {
        json!({"type":"function_call","name":"bash","namespace":"bashcrab","status":"completed","call_id":"abc","arguments":"{\"command\":\"printf ok\"}"})
    }
    fn stream(
        raw: String,
    ) -> impl futures_util::Stream<Item = Result<bytes::Bytes, std::io::Error>> {
        futures_util::stream::iter(
            raw.into_bytes()
                .into_iter()
                .map(|b| Ok(bytes::Bytes::from(vec![b]))),
        )
    }
    #[tokio::test]
    async fn fragmented_sse_round_trip() {
        let response = json!({"status":"completed","usage":{"total_tokens":12},"output":[{"type":"reasoning","encrypted_content":"sealed"},call()]});
        let raw = format!(
            "data: {}\r\n\r\ndata: {}\n\n",
            json!({"type":"response.function_call_arguments.delta","delta":"partial"}),
            json!({"type":"response.completed","response":response})
        );
        let result = completed(stream(raw)).await.unwrap();
        let model = ChatGpt::new("example", &ModelBuildOpts::default()).unwrap();
        let m = assistant(result, &[], "", false).unwrap();
        assert!(m.extra.cost.is_none());
        assert_eq!(
            m.extra.response.as_ref().unwrap()["usage"]["total_tokens"],
            12
        );
        assert!(!m.to_api_value().to_string().contains("sealed"));
        let actions = m.extra.actions.as_ref().unwrap();
        assert_eq!(actions[0].command, "printf ok");
        let out = model
            .format_observation_messages(actions, &[], &HashMap::new())
            .unwrap();
        let restored = serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
        let payload = body(
            "example",
            &[
                model.format_message("system", "test"),
                restored,
                out[0].clone(),
            ],
        );
        assert_eq!(payload["input"][0]["role"], "developer");
        assert_eq!(payload["input"][1]["encrypted_content"], "sealed");
        assert_eq!(payload["input"][2]["call_id"], "abc");
        assert_eq!(payload["input"][3]["type"], "function_call_output");
        assert_eq!(payload["input"][3]["call_id"], "abc");
        assert_eq!(payload["tools"][0]["tools"][0]["name"], "bash");
        assert_eq!(payload["store"], false);
        assert_eq!(payload["stream"], true);
    }
    #[tokio::test]
    async fn incomplete_failed_and_interrupted_streams_never_execute() {
        for ty in [
            "response.failed",
            "response.incomplete",
            "error",
            "response.output_item.done",
        ] {
            let event = json!({"type":ty,"response":{"output":[call()],"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"do not echo"}}});
            let err = completed(stream(format!("data: {event}\n\n")))
                .await
                .unwrap_err();
            assert!(!err.to_string().contains("do not echo"));
        }
    }
    #[test]
    fn duplicate_unknown_or_partial_calls_are_rejected() {
        let reply = |items: Value, history: &[Message]| {
            assistant(json!({"output":items}), history, "", true)
        };
        let first = reply(json!([call()]), &[]).unwrap();
        assert!(reply(json!([call()]), &[first]).is_err());
        assert!(reply(json!([call(), call()]), &[]).is_err());
        for key in ["name", "namespace", "status", "arguments"] {
            let mut invalid = call();
            invalid[key] = json!("invalid");
            assert!(reply(json!([invalid]), &[]).is_err());
        }
    }
    #[test]
    fn prose_is_only_accepted_in_conversation() {
        let r = json!({"output":[{"type":"message","content":[{"type":"output_text","text":"hello"}]}]});
        assert!(assistant(r.clone(), &[], "", false).is_err());
        assert_eq!(assistant(r, &[], "", true).unwrap().content_str(), "hello");
    }
    #[test]
    fn no_custom_routing_or_credentials() {
        let mut opts = ModelBuildOpts {
            model_name: Some("chatgpt/demo".into()),
            ..Default::default()
        };
        let model = super::super::build_model(opts.clone()).unwrap();
        assert!(model.is_chatgpt_plan());
        opts.base_url = Some("https://example.org".into());
        assert!(super::super::build_model(opts.clone()).is_err());
        opts.base_url = None;
        opts.api_key = Some("example".into());
        assert!(super::super::build_model(opts).is_err());
    }
}
