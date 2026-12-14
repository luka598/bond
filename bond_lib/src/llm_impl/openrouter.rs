use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::core::{FunctionSignature, Message, MessageContent, MessageRole};
const URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const REFERER: &str = "https://github.com/luka598/bond";
const TIMEOUT: Duration = Duration::from_secs(120);

const ARGS: usize = 8;
const KEY_TOOL_CALL_ID: &str = "tool_call_id";
const KEY_TOOL_CALLS: &str = "tool_calls";

const CACHE_LOOKBACK: usize = 20;
const CACHE_BREAKPOINTS: usize = 4;

// ---------------------------------------------------------------------------
// run
// ---------------------------------------------------------------------------

pub fn llm_run<'a>(messages: &'a [Message], functions: &'a [FunctionSignature], config: &'a HashMap<String, String>) -> Pin<Box<dyn Future<Output = Vec<Message>> + Send + 'a>> {
    Box::pin(run(messages, functions, config))
}

async fn run(messages: &[Message], functions: &[FunctionSignature], config: &HashMap<String, String>) -> Vec<Message> {
    let mut out = Vec::new();

    let (wire_messages, warnings) = encode_messages(messages);
    out.extend(warnings.into_iter().map(bond_log));

    let response = match run_request(wire_messages, functions, config).await {
        Ok(response) => response,
        Err(e) => {
            out.push(bond_error(e));
            return out;
        }
    };

    match decode_response(&response, functions) {
        Ok(decoded) => out.extend(decoded),
        Err(e) => out.push(bond_error(e)),
    }
    out.push(decode_usage(&response));
    out
}

async fn run_request(wire_messages: Vec<Value>, functions: &[FunctionSignature], config: &HashMap<String, String>) -> Result<Value, String> {
    let api_key = config_required(config, "api_key")?;
    let payload = encode_payload(wire_messages, functions, config)?;

    let client = reqwest::Client::builder().timeout(TIMEOUT).build().map_err(|e| format!("Failed to build HTTP client: {e}"))?;

    let body = client
        .post(URL)
        .bearer_auth(api_key)
        .header("HTTP-Referer", REFERER)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Network request failed: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Failed to read response body: {e}"))?;

    let response: Value = serde_json::from_str(&body).map_err(|_| format!("OpenRouter returned non-JSON: {body}"))?;

    eprintln!("OpenRouter full response: {response:#}");

    match response.get("error").filter(|e| !e.is_null()) {
        Some(e) => Err(format!("OpenRouter error: {e}")),
        None => Ok(response),
    }
}

// ---------------------------------------------------------------------------
// encode
// ---------------------------------------------------------------------------

fn encode_payload(wire_messages: Vec<Value>, functions: &[FunctionSignature], config: &HashMap<String, String>) -> Result<Value, String> {
    let mut provider = json!({ "allow_fallbacks": config.get("allow_fallbacks").map(|v| v == "true").unwrap_or(false) });
    if config.get("do_not_retain").map(|v| v == "true").unwrap_or(false) {
        provider["zdr"] = json!(true);
        provider["data_collection"] = json!("deny");
    }
    if let Some(list) = config.get("providers") {
        let order: Vec<&str> = list.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        if !order.is_empty() {
            provider["order"] = json!(order);
        }
    }

    let mut payload = json!({
        "model": config_required(config, "model")?,
        "messages": wire_messages,
        "provider": provider,
    });

    if let Some(e) = config.get("reasoning_effort") {
        payload["reasoning"] = json!({ "effort": e });
    }

    if !functions.is_empty() {
        payload["tools"] = encode_tools(functions);
        payload["tool_choice"] = json!("auto");
    }
    if let Some(t) = config.get("temperature").and_then(|v| v.parse::<f64>().ok()) {
        payload["temperature"] = json!(t);
    }
    if let Some(m) = config.get("max_tokens").and_then(|v| v.parse::<u64>().ok()) {
        payload["max_tokens"] = json!(m);
    }
    Ok(payload)
}

fn encode_messages(messages: &[Message]) -> (Vec<Value>, Vec<String>) {
    let mut wire = Vec::new();
    let mut warnings = Vec::new();

    for message in messages {
        match encode_message(message) {
            Ok(Some(v)) => wire.push(v),
            Ok(None) => {}
            Err(w) => warnings.push(w),
        }
    }

    encode_cache_markers(&mut wire);
    (wire, warnings)
}

fn encode_message(message: &Message) -> Result<Option<Value>, String> {
    let text = match &message.content {
        MessageContent::Text { content } | MessageContent::Error { content } | MessageContent::FunctionResult { content, .. } => content.as_str(),
        MessageContent::FunctionCall { .. } | MessageContent::None | MessageContent::Reasoning { .. } => "",
    };

    Ok(Some(match message.role {
        MessageRole::Bond => return Ok(None),
        MessageRole::System => json!({ "role": "system", "content": text }),
        MessageRole::User => json!({ "role": "user", "content": text }),
        MessageRole::LLM => {
            let calls = message.extra.get(KEY_TOOL_CALLS).and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok()).filter(|c| !c.is_empty());
            match calls {
                Some(calls) => json!({
                    "role": "assistant",
                    "content": (!text.is_empty()).then_some(text),
                    "tool_calls": calls,
                }),
                None => json!({ "role": "assistant", "content": text }),
            }
        }
        MessageRole::Function => match &message.content {
            MessageContent::FunctionCall { .. } | MessageContent::Text { .. } => return Ok(None),
            _ => {
                let id = message.extra.get(KEY_TOOL_CALL_ID).ok_or("Dropped function message: no tool_call_id in extra")?;
                json!({ "role": "tool", "tool_call_id": id, "content": text })
            }
        },
    }))
}

fn encode_tools(functions: &[FunctionSignature]) -> Value {
    let params: Map<String, Value> = (0..ARGS).map(|i| (format!("arg{i}"), json!({ "type": "string" }))).collect();

    functions
        .iter()
        .map(|f| {
            json!({
                "type": "function",
                "function": {
                    "name": f.name,
                    "parameters": { "type": "object", "properties": params },
                }
            })
        })
        .collect()
}

fn encode_cache_markers(wire_messages: &mut [Value]) {
    let Some(last) = wire_messages.len().checked_sub(1) else {
        return;
    };
    for i in 0..CACHE_BREAKPOINTS {
        let idx = last.saturating_sub(i * CACHE_LOOKBACK);
        encode_cache_marker(&mut wire_messages[idx]);
        if idx == 0 {
            break;
        }
    }
}

fn encode_cache_marker(wire_message: &mut Value) {
    let cache_control = json!({ "type": "ephemeral" });
    match wire_message.get_mut("content") {
        Some(Value::Array(blocks)) => {
            if let Some(block) = blocks.last_mut() {
                block["cache_control"] = cache_control;
            }
        }
        Some(Value::String(s)) => {
            let text = std::mem::take(s);
            wire_message["content"] = json!([{ "type": "text", "text": text, "cache_control": cache_control }]);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// decode
// ---------------------------------------------------------------------------

fn decode_response(response: &Value, functions: &[FunctionSignature]) -> Result<Vec<Message>, String> {
    let message = response.pointer("/choices/0/message").ok_or("OpenRouter response had no choices/message")?;

    let text = message.get("content").and_then(Value::as_str).unwrap_or("");
    let reasoning = message.get("reasoning").and_then(Value::as_str).unwrap_or("");
    let calls = message.get("tool_calls").and_then(Value::as_array).filter(|c| !c.is_empty());

    let mut out = Vec::new();
    if !reasoning.is_empty() {
        out.push(bond_reasoning(reasoning.to_string()));
    }

    if !text.is_empty() || calls.is_some() {
        let mut extra = HashMap::new();
        if let Some(calls) = calls.as_deref() {
            extra.insert(KEY_TOOL_CALLS.to_string(), serde_json::to_string(calls).unwrap_or_default());
        }
        out.push(Message {
            role: MessageRole::LLM,
            content: MessageContent::Text { content: text.to_string() },
            extra,
        });
    }

    if let Some(calls) = calls {
        for call in calls {
            let id = call.get("id").and_then(Value::as_str).unwrap_or("");
            let content = decode_tool_call(call, functions).unwrap_or_else(|content| MessageContent::Error { content });
            out.push(Message {
                role: MessageRole::Function,
                content,
                extra: HashMap::from([(KEY_TOOL_CALL_ID.to_string(), id.to_string())]),
            });
        }
    }

    Ok(out)
}

fn decode_tool_call(call: &Value, functions: &[FunctionSignature]) -> Result<MessageContent, String> {
    let function = call.get("function");
    let field = |key: &str| function.and_then(|f| f.get(key)).and_then(Value::as_str);

    let name = field("name").unwrap_or("");
    if !functions.iter().any(|f| f.name == name) {
        return Err(format!("Unknown function '{name}'."));
    }

    let raw = field("arguments").filter(|a| !a.trim().is_empty()).unwrap_or("{}");
    let args: Value = serde_json::from_str(raw).map_err(|e| format!("Invalid arguments JSON for '{name}': {e}"))?;

    let arguments = (0..ARGS)
        .filter_map(|i| args.get(format!("arg{i}")))
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
        .collect();

    Ok(MessageContent::FunctionCall { name: name.to_string(), arguments })
}

fn decode_usage(response: &Value) -> Message {
    let usage = response.get("usage");
    let n = |path: &str| usage.and_then(|u| u.pointer(path)).and_then(Value::as_u64).unwrap_or(0).to_string();
    let s = |key: &str| response.get(key).and_then(Value::as_str).unwrap_or("").to_string();

    Message {
        role: MessageRole::Bond,
        content: MessageContent::None,
        extra: HashMap::from([
            ("prompt_tokens".to_string(), n("/prompt_tokens")),
            ("prompt_tokens.audio".to_string(), n("/prompt_tokens_details/audio_tokens")),
            ("prompt_tokens.cache_write".to_string(), n("/prompt_tokens_details/cache_write_tokens")),
            ("prompt_tokens.cached".to_string(), n("/prompt_tokens_details/cached_tokens")),
            ("prompt_tokens.video".to_string(), n("/prompt_tokens_details/video_tokens")),
            ("completion_tokens".to_string(), n("/completion_tokens")),
            ("completion_tokens.audio".to_string(), n("/completion_tokens_details/audio_tokens")),
            ("completion_tokens.image".to_string(), n("/completion_tokens_details/image_tokens")),
            ("completion_tokens.reasoning".to_string(), n("/completion_tokens_details/reasoning_tokens")),
            ("total_tokens".to_string(), n("/total_tokens")),
            ("cost".to_string(), usage.and_then(|u| u.get("cost")).and_then(Value::as_f64).map(|c| c.to_string()).unwrap_or_default()),
            ("provider_used".to_string(), s("provider")),
            ("model_used".to_string(), s("model")),
            (
                "finish_reason".to_string(),
                response.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("").to_string(),
            ),
        ]),
    }
}

// ---------------------------------------------------------------------------
// bond
// ---------------------------------------------------------------------------

fn bond_reasoning(text: String) -> Message {
    Message {
        role: MessageRole::Bond,
        content: MessageContent::Reasoning { content: text },
        extra: HashMap::new(),
    }
}

fn bond_log(text: String) -> Message {
    Message {
        role: MessageRole::Bond,
        content: MessageContent::Text { content: text },
        extra: HashMap::new(),
    }
}

fn bond_error(text: String) -> Message {
    Message {
        role: MessageRole::Bond,
        content: MessageContent::Error { content: text },
        extra: HashMap::new(),
    }
}

// ---------------------------------------------------------------------------
// config
// ---------------------------------------------------------------------------

fn config_required<'a>(config: &'a HashMap<String, String>, key: &str) -> Result<&'a str, String> {
    config.get(key).map(String::as_str).ok_or_else(|| format!("Missing required config key '{key}'"))
}
