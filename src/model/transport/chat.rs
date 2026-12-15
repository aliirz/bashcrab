//! Stream OpenAI-compatible chat over the wire, returning a complete turn to
//! liter-llm. Its typed stream drops gateway-specific usage.cost and reasoning.
use bytes::Bytes;
use liter_llm::types::{ChatCompletionChunk, ChatStreamAccumulator, InvalidToolArguments};
use liter_llm::TransportError;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) fn request_stream(request: &mut http::Request<Bytes>) -> Result<(), TransportError> {
    let mut body: Value = serde_json::from_slice(request.body()).map_err(invalid_json)?;
    body["stream"] = json!(true);
    if body["stream_options"].is_null() {
        body["stream_options"] = json!({"include_usage":true});
    }
    *request.body_mut() = serde_json::to_vec(&body).map_err(invalid_json)?.into();
    request.headers_mut().remove(http::header::CONTENT_LENGTH);
    Ok(())
}

fn invalid_json(_: serde_json::Error) -> TransportError {
    TransportError::failed("invalid JSON in streamed chat completion")
}

// A provider may split text across many deltas. Keep signed, encrypted and
// unknown blocks intact, including extensions the typed SDK doesn't model.
fn append_block(blocks: &mut Vec<Value>, block: Value) {
    if block["type"] == "reasoning.text" && block["index"].is_u64() && block["text"].is_string() {
        if let Some(previous) = blocks.last_mut().filter(|prev| {
            prev["index"] == block["index"]
                && prev["type"] == block["type"]
                && prev["format"] == block["format"]
                && prev["text"].is_string()
                && prev.get("signature").is_none()
        }) {
            if let (Value::String(text), Some(part)) =
                (&mut previous["text"], block["text"].as_str())
            {
                text.push_str(part);
            }
            if let (Some(prev), Value::Object(next)) = (previous.as_object_mut(), block) {
                prev.extend(next.into_iter().filter(|(key, _)| key != "text"));
            }
            return;
        }
    }
    blocks.push(block);
}

#[derive(Default)]
struct GatewayFields {
    reasoning: String,
    details: Vec<Value>,
}

impl GatewayFields {
    fn push(&mut self, delta: &mut Value) {
        if let Some(text) = delta["reasoning"].as_str() {
            self.reasoning.push_str(text);
        }
        if let Some(blocks) = delta
            .get_mut("reasoning_details")
            .and_then(Value::as_array_mut)
        {
            for block in blocks.drain(..) {
                append_block(&mut self.details, block);
            }
        }
    }

    fn restore(self, message: &mut Value) {
        if !self.reasoning.is_empty() {
            message["reasoning"] = Value::String(self.reasoning);
        }
        if !self.details.is_empty() {
            message["reasoning_details"] = Value::Array(self.details);
        }
    }
}

#[derive(Default)]
struct Reply {
    chat: ChatStreamAccumulator,
    fields: BTreeMap<u64, GatewayFields>,
    cost: Option<f64>,
}

impl Reply {
    // SSE dispatches an event at a blank line. Multiple data fields belong
    // to the same JSON value, even if they arrived in different HTTP chunks.
    fn event(&mut self, data: &[u8]) -> Result<bool, TransportError> {
        match data.trim_ascii() {
            b"[DONE]" => return Ok(true),
            b"" => (),
            data => self.push(data)?,
        }
        Ok(false)
    }

    fn push(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let mut event: Value = serde_json::from_slice(data).map_err(invalid_json)?;
        if !event["error"].is_null() {
            return Err(TransportError::failed(
                "gateway reported an error during chat stream",
            ));
        }
        if let Some(amount) = event.pointer("/usage/cost").and_then(Value::as_f64) {
            self.cost = Some(amount);
        }
        if let Some(choices) = event.get_mut("choices").and_then(Value::as_array_mut) {
            for choice in choices {
                if choice["finish_reason"] == "error" {
                    return Err(TransportError::failed("invalid streamed chat choice"));
                }
                let index = choice["index"].as_u64().unwrap_or_default();
                if let Some(delta) = choice.get_mut("delta") {
                    self.fields.entry(index).or_default().push(delta);
                }
            }
        }
        self.chat
            .push(&serde_json::from_value::<ChatCompletionChunk>(event).map_err(invalid_json)?);
        Ok(())
    }

    fn finish(mut self) -> Result<Bytes, TransportError> {
        let response = self
            .chat
            .finish()
            .map_err(|_| TransportError::failed("incomplete chat stream"))?;
        // The SDK checks whether *any* choice finished. A second, completed
        // choice must never release an incomplete first command.
        if response
            .choices
            .iter()
            .any(|choice| choice.finish_reason.is_none())
        {
            return Err(TransportError::failed("incomplete streamed chat choice"));
        }
        let mut raw = serde_json::to_value(response).map_err(invalid_json)?;
        if let Some(choices) = raw["choices"].as_array_mut() {
            for choice in choices {
                if let Some(fields) = self
                    .fields
                    .remove(&choice["index"].as_u64().unwrap_or_default())
                {
                    fields.restore(&mut choice["message"]);
                }
            }
        }
        if let Some(amount) = self.cost {
            raw["usage"]["cost"] = json!(amount);
        }
        Ok(serde_json::to_vec(&raw).map_err(invalid_json)?.into())
    }
}

pub(super) async fn collect(
    mut response: reqwest_transport::Response,
) -> Result<Bytes, TransportError> {
    // Let the normal action parser handle invalid arguments as a format
    // error. A valid stream with bad arguments is still a billable turn.
    let mut reply = Reply {
        chat: ChatStreamAccumulator::new()
            .with_invalid_tool_arguments(InvalidToolArguments::Preserve),
        ..Reply::default()
    };
    let mut line = Vec::new();
    let mut event = Vec::new();
    let mut after_cr = false;
    // Bound both a single unterminated event and the accumulated reply.
    let mut remaining = 64 * 1024 * 1024usize;
    while let Some(chunk) = response.chunk().await.map_err(super::transport_error)? {
        remaining = remaining
            .checked_sub(chunk.len())
            .ok_or_else(|| TransportError::failed("chat stream exceeded 64 MiB"))?;
        for &byte in chunk.as_ref() {
            // CR, LF and CRLF are valid delimiters. CRLF may straddle chunks.
            if std::mem::take(&mut after_cr) && byte == b'\n' {
                continue;
            }
            if !matches!(byte, b'\r' | b'\n') {
                if line.len() + event.len() >= 1024 * 1024 {
                    return Err(TransportError::failed("chat event exceeded 1 MiB"));
                }
                line.push(byte);
                continue;
            }
            after_cr = byte == b'\r';
            if line.is_empty() {
                if reply.event(&event)? {
                    return reply.finish();
                }
                event.clear();
            } else if let Some(data) = line.strip_prefix(b"data:") {
                event.extend_from_slice(data);
                event.push(b'\n');
            }
            line.clear();
        }
    }
    // A few gateways close immediately after the last event.
    if let Some(data) = line.strip_prefix(b"data:") {
        event.extend_from_slice(data);
    }
    reply.event(&event)?;
    reply.finish()
}
