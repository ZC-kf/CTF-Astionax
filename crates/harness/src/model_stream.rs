//! 模型流式调用（OpenAI Chat / Anthropic Messages）：SSE 解析、增量事件与工具调用累积。
//!
//! 仅通过 `ccb_win_platform::net::http_stream` 发起请求；错误信息为中文可读文本，
//! 绝不回显密钥、请求头或鉴权信息。
use crate::store;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

/// 流式请求超时（毫秒）。
pub const STREAM_TIMEOUT_MS: u32 = 120_000;
/// 用户在流式过程中取消时的统一错误文本（上层据此识别取消，而非模型失败）。
pub const CANCELLED_ERROR: &str = "已取消";

/// 判断流式错误是否由用户取消造成。
pub fn is_cancelled_error(err: &str) -> bool {
    err == CANCELLED_ERROR
}

/// 已解析的单个 SSE 事件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// 解析一段 SSE 字节流：跨块缓存、按完整事件块（空行分界）解析，UTF-8 多字节不会拆坏。
/// `buf` 保留尚未完整的尾块，供下一次调用继续拼接。注释行忽略；多行 `data:` 以 `\n` 连接。
pub fn parse_sse_chunk(buf: &mut Vec<u8>, chunk: &[u8]) -> Vec<SseEvent> {
    if !chunk.is_empty() {
        buf.extend_from_slice(chunk);
    }
    let (events, consumed) = scan_event_blocks(buf, false);
    if consumed > 0 {
        buf.drain(..consumed);
    }
    events
}

/// 流结束时冲刷缓冲区中残余的最后一个事件（可能缺少结尾空行）。
pub fn flush_sse(buf: &mut Vec<u8>) -> Vec<SseEvent> {
    let (events, _) = scan_event_blocks(buf, true);
    buf.clear();
    events
}

fn scan_event_blocks(buf: &[u8], force_tail: bool) -> (Vec<SseEvent>, usize) {
    let mut events = Vec::new();
    let mut block_start = 0usize;
    let mut pos = 0usize;
    while pos < buf.len() {
        let Some(rel) = buf[pos..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let nl = pos + rel;
        let mut line_end = nl;
        if line_end > pos && buf[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        if line_end == pos {
            // 空行：一个事件块结束
            if let Some(ev) = parse_event_block(&buf[block_start..pos]) {
                events.push(ev);
            }
            block_start = nl + 1;
        }
        pos = nl + 1;
    }
    let consumed = if force_tail {
        if block_start < buf.len()
            && let Some(ev) = parse_event_block(&buf[block_start..])
        {
            events.push(ev);
        }
        buf.len()
    } else {
        block_start
    };
    (events, consumed)
}

fn parse_event_block(bytes: &[u8]) -> Option<SseEvent> {
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let mut event = String::new();
    let mut data_lines: Vec<String> = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.find(':') {
            Some(idx) => {
                let field = &line[..idx];
                let rest = &line[idx + 1..];
                let value = rest.strip_prefix(' ').unwrap_or(rest);
                (field, value)
            }
            None => (line, ""),
        };
        match field {
            "event" => event = value.to_string(),
            "data" => data_lines.push(value.to_string()),
            _ => {}
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    Some(SseEvent {
        event,
        data: data_lines.join("\n"),
    })
}

/// 流式输出回调：思考增量与文本增量。
pub trait StreamSink {
    fn thinking(&mut self, text: &str);
    fn text(&mut self, text: &str);
}

/// 模型返回的原生工具调用（arguments 为原始 JSON 字符串）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamCallResult {
    pub text: String,
    pub thinking: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: String,
}

/// 支持的流式协议。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    OpenAiChat,
    AnthropicMessages,
}

/// 协议名归一。仅 `openai-chat` 与 Anthropic（`anthropic` / `anthropic-messages`）支持流式。
pub fn protocol_of(name: &str) -> Option<Protocol> {
    match name.trim() {
        "openai-chat" => Some(Protocol::OpenAiChat),
        "anthropic" | "anthropic-messages" => Some(Protocol::AnthropicMessages),
        _ => None,
    }
}

/// 计算接口地址：base 已被视为前缀，OpenAI 补 `/chat/completions`，Anthropic 补 `/messages`；
/// 若已包含对应后缀则不重复拼接。
pub fn endpoint(protocol: Protocol, base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match protocol {
        Protocol::OpenAiChat => {
            if base.ends_with("/chat/completions") {
                base.to_string()
            } else {
                format!("{base}/chat/completions")
            }
        }
        Protocol::AnthropicMessages => {
            if base.ends_with("/messages") {
                base.to_string()
            } else {
                format!("{base}/messages")
            }
        }
    }
}

pub struct StreamRequest<'a> {
    pub protocol: Protocol,
    pub base_url: &'a str,
    pub model: &'a str,
    pub secret: &'a str,
    pub system: &'a str,
    /// 不含 system 的对话消息（已是目标协议格式）。
    pub messages: &'a [Value],
    /// 原生工具列表（已是目标协议格式）；为空则请求体不带 tools。
    pub tools: &'a [Value],
    /// 取消标记文件路径；存在即中止读取（返回 [`CANCELLED_ERROR`]）。
    pub cancel_path: Option<&'a Path>,
}

/// 构造 OpenAI Chat 原生工具 schema（type:function / parameters）。
pub fn openai_tool_schema(specs: &[crate::tools::Spec]) -> Vec<Value> {
    specs
        .iter()
        .map(|spec| {
            let mut props = serde_json::Map::new();
            for (k, desc) in spec.args {
                props.insert(
                    (*k).to_string(),
                    json!({"type": "string", "description": desc}),
                );
            }
            json!({
                "type": "function",
                "function": {
                    "name": spec.name,
                    "description": spec.description,
                    "parameters": {
                        "type": "object",
                        "properties": Value::Object(props),
                        "additionalProperties": true
                    }
                }
            })
        })
        .collect()
}

/// 构造 Anthropic Messages 原生工具 schema（name/description/input_schema）。
pub fn anthropic_tool_schema(specs: &[crate::tools::Spec]) -> Vec<Value> {
    specs
        .iter()
        .map(|spec| {
            let mut props = serde_json::Map::new();
            for (k, desc) in spec.args {
                props.insert(
                    (*k).to_string(),
                    json!({"type": "string", "description": desc}),
                );
            }
            json!({
                "name": spec.name,
                "description": spec.description,
                "input_schema": {
                    "type": "object",
                    "properties": Value::Object(props),
                    "additionalProperties": true
                }
            })
        })
        .collect()
}

/// 将文本中出现的密钥替换为 `***`（短于 4 字符的密钥不参与替换，避免误伤普通文本）。
pub fn redact_secret(text: &str, secret: &str) -> String {
    let key = secret.trim();
    if key.len() >= 4 && text.contains(key) {
        text.replace(key, "***")
    } else {
        text.to_string()
    }
}

fn sanitize_remote(text: &str, secret: &str) -> String {
    let redacted = redact_secret(text, secret);
    let cleaned = store::sanitize_for_model(redacted.trim());
    store::truncate_chars(&cleaned, 240)
}

fn extract_error_message(err: &Value) -> String {
    if let Some(s) = err.as_str() {
        return s.to_string();
    }
    for key in ["message", "error", "msg", "detail"] {
        if let Some(s) = err.get(key).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    String::new()
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| part.as_str())
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn http_status_error(status: u16, body: &[u8], secret: &str) -> String {
    let base = match status {
        401 => "模型认证失败（HTTP 401），请检查 API Key".to_string(),
        403 => "模型拒绝访问（HTTP 403），请检查 API Key 权限".to_string(),
        402 => "模型账户额度不足（HTTP 402）".to_string(),
        404 => "模型接口不存在（HTTP 404），请检查接口地址与协议".to_string(),
        429 => "模型请求被限流（HTTP 429），请稍后重试".to_string(),
        500..=599 => format!("模型服务端错误（HTTP {status}），请稍后重试"),
        _ => format!("模型请求失败（HTTP {status}）"),
    };
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    let detail = if trimmed.is_empty() {
        String::new()
    } else if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let msg = value
            .get("error")
            .map(extract_error_message)
            .or_else(|| {
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        sanitize_remote(&msg, secret)
    } else if trimmed.starts_with('<') {
        "服务端返回非 JSON 响应".to_string()
    } else {
        sanitize_remote(trimmed, secret)
    };
    let detail = store::truncate_chars(detail.trim(), 160);
    if detail.is_empty() {
        base
    } else {
        format!("{base}：{detail}")
    }
}

fn build_body(req: &StreamRequest) -> Value {
    match req.protocol {
        Protocol::OpenAiChat => {
            let mut messages: Vec<Value> = Vec::with_capacity(req.messages.len() + 1);
            if !req.system.trim().is_empty() {
                messages.push(json!({"role": "system", "content": req.system}));
            }
            messages.extend(req.messages.iter().cloned());
            let mut body = json!({
                "model": req.model,
                "stream": true,
                "messages": messages,
            });
            if !req.tools.is_empty() {
                body["tools"] = json!(req.tools);
            }
            body
        }
        Protocol::AnthropicMessages => {
            let mut body = json!({
                "model": req.model,
                "stream": true,
                "max_tokens": 2048,
                "system": req.system,
                "messages": req.messages,
            });
            if !req.tools.is_empty() {
                body["tools"] = json!(req.tools);
            }
            body
        }
    }
}

enum BlockRef {
    Text,
    Thinking,
    Tool(usize),
}

struct ParseState {
    protocol: Protocol,
    result: StreamCallResult,
    openai_calls: Vec<Option<ToolCall>>,
    anthropic_blocks: HashMap<usize, BlockRef>,
    fatal: Option<String>,
    saw_data: bool,
}

impl ParseState {
    fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            result: StreamCallResult::default(),
            openai_calls: Vec::new(),
            anthropic_blocks: HashMap::new(),
            fatal: None,
            saw_data: false,
        }
    }

    fn handle(&mut self, ev: &SseEvent, sink: &mut dyn StreamSink, secret: &str) {
        if self.fatal.is_some() {
            return;
        }
        let data = ev.data.trim();
        if data.is_empty() {
            return;
        }
        match self.protocol {
            Protocol::OpenAiChat => self.handle_openai(data, sink, secret),
            Protocol::AnthropicMessages => self.handle_anthropic(data, sink, secret),
        }
    }

    fn handle_openai(&mut self, data: &str, sink: &mut dyn StreamSink, secret: &str) {
        if data == "[DONE]" {
            self.saw_data = true;
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            return;
        };
        self.saw_data = true;
        if let Some(err) = value.get("error") {
            let msg = extract_error_message(err);
            let msg = if msg.trim().is_empty() {
                "模型返回错误".to_string()
            } else {
                sanitize_remote(&msg, secret)
            };
            self.fatal = Some(format!("模型返回错误：{msg}"));
            return;
        }
        let Some(first) = value
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|rows| rows.first())
        else {
            return;
        };
        if let Some(reason) = first.get("finish_reason").and_then(Value::as_str)
            && !reason.is_empty()
        {
            self.result.finish_reason = reason.to_string();
        }
        let Some(delta) = first
            .get("delta")
            .or_else(|| first.get("message"))
            .and_then(Value::as_object)
        else {
            return;
        };
        let reasoning = delta
            .get("reasoning_content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                delta
                    .get("reasoning")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            });
        if let Some(text) = reasoning {
            self.result.thinking.push_str(text);
            sink.thinking(text);
        }
        if let Some(content) = delta.get("content") {
            let text = content_text(content);
            if !text.is_empty() {
                self.result.text.push_str(&text);
                sink.text(&text);
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if index >= 64 {
                    continue;
                }
                while self.openai_calls.len() <= index {
                    self.openai_calls.push(None);
                }
                let slot = self.openai_calls[index].get_or_insert_with(ToolCall::default);
                if let Some(id) = call.get("id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    slot.id = id.to_string();
                }
                if let Some(func) = call.get("function") {
                    if let Some(name) = func.get("name").and_then(Value::as_str)
                        && !name.is_empty()
                        && slot.name.is_empty()
                    {
                        slot.name = name.to_string();
                    }
                    if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                        slot.arguments.push_str(args);
                    }
                }
            }
        }
    }

    fn handle_anthropic(&mut self, data: &str, sink: &mut dyn StreamSink, secret: &str) {
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            return;
        };
        self.saw_data = true;
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "error" => {
                let err = value.get("error").cloned().unwrap_or(Value::Null);
                let etype = err.get("type").and_then(Value::as_str).unwrap_or("");
                let message = err.get("message").and_then(Value::as_str).unwrap_or("");
                let text = match etype {
                    "authentication_error" => {
                        "模型认证失败（HTTP 401），请检查 API Key".to_string()
                    }
                    "permission_error" => {
                        "模型拒绝访问（HTTP 403），请检查 API Key 权限".to_string()
                    }
                    "rate_limit_error" => "模型请求被限流（HTTP 429），请稍后重试".to_string(),
                    "overloaded_error" => "模型服务繁忙，请稍后重试".to_string(),
                    "invalid_request_error" => {
                        format!("模型请求参数无效：{}", sanitize_remote(message, secret))
                    }
                    _ => format!("模型返回错误：{}", sanitize_remote(message, secret)),
                };
                self.fatal = Some(text);
            }
            "content_block_start" => {
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let block = value.get("content_block").cloned().unwrap_or(Value::Null);
                let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
                match btype {
                    "tool_use" => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let arguments = block
                            .get("input")
                            .filter(|input| input.as_object().is_some_and(|obj| !obj.is_empty()))
                            .and_then(|input| serde_json::to_string(input).ok())
                            .unwrap_or_default();
                        let ti = self.result.tool_calls.len();
                        self.result.tool_calls.push(ToolCall {
                            id,
                            name,
                            arguments,
                        });
                        self.anthropic_blocks.insert(index, BlockRef::Tool(ti));
                    }
                    "text" => {
                        self.anthropic_blocks.insert(index, BlockRef::Text);
                        if let Some(text) = block
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            self.result.text.push_str(text);
                            sink.text(text);
                        }
                    }
                    "thinking" => {
                        self.anthropic_blocks.insert(index, BlockRef::Thinking);
                        if let Some(text) = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            self.result.thinking.push_str(text);
                            sink.thinking(text);
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let delta = value.get("delta").cloned().unwrap_or(Value::Null);
                let dtype = delta.get("type").and_then(Value::as_str).unwrap_or("");
                match dtype {
                    "text_delta" => {
                        if let Some(text) = delta
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            self.result.text.push_str(text);
                            sink.text(text);
                        }
                    }
                    "thinking_delta" => {
                        if let Some(text) = delta
                            .get("thinking")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            self.result.thinking.push_str(text);
                            sink.thinking(text);
                        }
                    }
                    "input_json_delta" => {
                        let ti = match self.anthropic_blocks.get(&index) {
                            Some(BlockRef::Tool(ti)) => *ti,
                            _ => return,
                        };
                        if let Some(chunk) = delta.get("partial_json").and_then(Value::as_str)
                            && let Some(tc) = self.result.tool_calls.get_mut(ti)
                        {
                            tc.arguments.push_str(chunk);
                        }
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(stop) = value.pointer("/delta/stop_reason").and_then(Value::as_str)
                    && !stop.is_empty()
                {
                    self.result.finish_reason = stop.to_string();
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> StreamCallResult {
        match self.protocol {
            Protocol::OpenAiChat => {
                let mut calls = Vec::new();
                for (idx, slot) in self.openai_calls.into_iter().enumerate() {
                    if let Some(mut call) = slot
                        && (!call.name.is_empty()
                            || !call.arguments.is_empty()
                            || !call.id.is_empty())
                    {
                        if call.id.is_empty() {
                            call.id = format!("call_{idx}");
                        }
                        calls.push(call);
                    }
                }
                self.result.tool_calls = calls;
            }
            Protocol::AnthropicMessages => {
                for (idx, call) in self.result.tool_calls.iter_mut().enumerate() {
                    if call.id.is_empty() {
                        call.id = format!("toolu_{idx}");
                    }
                }
            }
        }
        self.result
    }
}

/// 发起一次流式模型调用，并在收到增量时回调 `sink`。
/// 错误为中文文本（不含密钥）；用户取消返回 [`CANCELLED_ERROR`]。
pub fn stream_chat(
    req: &StreamRequest,
    sink: &mut dyn StreamSink,
) -> Result<StreamCallResult, String> {
    if req.base_url.trim().is_empty() {
        return Err("模型接口地址为空，请到 设置 → 模型与接口 检查配置".to_string());
    }
    let url = endpoint(req.protocol, req.base_url);
    let body = build_body(req);
    let body_bytes = serde_json::to_vec(&body).map_err(|_| "无法构造模型请求".to_string())?;
    let mut owned_headers: Vec<(String, String)> = Vec::new();
    match req.protocol {
        Protocol::OpenAiChat => {
            owned_headers.push((
                "Authorization".to_string(),
                format!("Bearer {}", req.secret),
            ));
            owned_headers.push(("Content-Type".to_string(), "application/json".to_string()));
            owned_headers.push(("Accept".to_string(), "text/event-stream".to_string()));
        }
        Protocol::AnthropicMessages => {
            owned_headers.push(("x-api-key".to_string(), req.secret.to_string()));
            owned_headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
            owned_headers.push(("content-type".to_string(), "application/json".to_string()));
            owned_headers.push(("accept".to_string(), "text/event-stream".to_string()));
        }
    }
    let headers: Vec<(&str, &str)> = owned_headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();

    let cancel_path = req.cancel_path;
    let cancelled_file = || cancel_path.is_some_and(|p| p.is_file());
    let mut cancelled = false;
    let mut buf: Vec<u8> = Vec::new();
    let mut parser = ParseState::new(req.protocol);

    let reply = ccb_win_platform::http_stream(
        "POST",
        &url,
        &headers,
        Some(body_bytes.as_slice()),
        STREAM_TIMEOUT_MS,
        &mut |chunk| {
            if cancelled_file() {
                cancelled = true;
                return false;
            }
            let events = parse_sse_chunk(&mut buf, chunk);
            for ev in events {
                parser.handle(&ev, sink, req.secret);
                if parser.fatal.is_some() {
                    return false;
                }
                if cancelled_file() {
                    cancelled = true;
                    return false;
                }
            }
            true
        },
    );

    let reply = match reply {
        Ok(reply) => reply,
        Err(err) => {
            if cancelled || cancelled_file() {
                return Err(CANCELLED_ERROR.to_string());
            }
            let raw = err.to_string();
            let timeout = err.kind() == std::io::ErrorKind::TimedOut
                || err.raw_os_error() == Some(12002)
                || raw.contains("超时")
                || raw.to_ascii_lowercase().contains("timeout");
            return Err(if timeout {
                "模型请求超时，请检查网络或稍后重试".to_string()
            } else {
                format!("模型请求网络错误：{}", sanitize_remote(&raw, req.secret))
            });
        }
    };
    if cancelled || cancelled_file() {
        return Err(CANCELLED_ERROR.to_string());
    }
    if !(200..300).contains(&reply.status) {
        return Err(http_status_error(reply.status, &reply.body, req.secret));
    }
    if parser.fatal.is_none() {
        let tail = flush_sse(&mut buf);
        for ev in tail {
            parser.handle(&ev, sink, req.secret);
            if parser.fatal.is_some() {
                break;
            }
            if cancelled_file() {
                cancelled = true;
                break;
            }
        }
    }
    if cancelled || cancelled_file() {
        return Err(CANCELLED_ERROR.to_string());
    }
    if let Some(fatal) = parser.fatal.clone() {
        return Err(fatal);
    }
    if !parser.saw_data {
        let text = String::from_utf8_lossy(&reply.body);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("模型返回为空".to_string());
        }
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(err) = value.get("error") {
                let msg = extract_error_message(err);
                let msg = if msg.trim().is_empty() {
                    "模型接口返回错误".to_string()
                } else {
                    sanitize_remote(&msg, req.secret)
                };
                return Err(format!("模型接口返回错误：{msg}"));
            }
            if let Some(msg) = value.get("message").and_then(Value::as_str) {
                return Err(format!(
                    "模型接口返回错误：{}",
                    sanitize_remote(msg, req.secret)
                ));
            }
        }
        if trimmed.starts_with('<') {
            return Err("模型接口返回了网页内容（HTML），请检查接口地址与协议".to_string());
        }
        return Err("模型响应格式异常：未收到流式数据（SSE）".to_string());
    }
    Ok(parser.finish())
}
