use super::*;
use crate::model_stream::{self, Protocol, StreamRequest, StreamSink, flush_sse, parse_sse_chunk};
use crate::tools;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 测试夹具与本地 mock HTTP 服务
// ---------------------------------------------------------------------------

struct Fixture {
    layout: Layout,
    secret: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir()
            .join(format!(
                "ccb-harness-stream-{}-{}",
                std::process::id(),
                store::now_ms()
            ))
            .join(store::random_hex());
        fs::create_dir_all(&base).unwrap();
        let layout = Layout::from_base(&base);
        let secret = base.join("secret");
        let root = base.join("workspace");
        fs::create_dir_all(&secret).unwrap();
        fs::create_dir_all(&root).unwrap();
        store::ensure_seeded(&layout).unwrap();
        Self {
            layout,
            secret,
            root,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            layout: &self.layout,
            secret_dir: self.secret.as_path(),
            root: self.root.as_path(),
            workspace_id: "default",
            archive: None,
            archive_lock: None,
        }
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(end) = header_end(&buf) {
                    let head = String::from_utf8_lossy(&buf[..end]);
                    let len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + len {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    buf
}

fn spawn_http_server(
    parts: Vec<(Vec<u8>, u64)>,
    request_sink: Option<Arc<Mutex<Vec<u8>>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let req = read_http_request(&mut stream);
            if let Some(sink) = request_sink {
                *sink.lock().unwrap() = req;
            }
            for (bytes, delay) in parts {
                if delay > 0 {
                    thread::sleep(Duration::from_millis(delay));
                }
                if stream.write_all(&bytes).is_err() {
                    break;
                }
                let _ = stream.flush();
            }
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    format!("http://{addr}")
}

fn sse_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

fn json_response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes()
}

#[derive(Default)]
struct CollectSink {
    thinking: String,
    text: String,
    thinking_parts: Vec<String>,
    text_parts: Vec<String>,
}

impl StreamSink for CollectSink {
    fn thinking(&mut self, text: &str) {
        self.thinking.push_str(text);
        self.thinking_parts.push(text.to_string());
    }

    fn text(&mut self, text: &str) {
        self.text.push_str(text);
        self.text_parts.push(text.to_string());
    }
}

// ---------------------------------------------------------------------------
// ① SSE 解析器
// ---------------------------------------------------------------------------

#[test]
fn sse_parser_handles_split_utf8_multiline_comments_and_done() {
    // 跨块且在多字节 UTF-8 字符中间切开
    let mut buf = Vec::new();
    let full = "data: 你好\n\n".as_bytes();
    assert!(parse_sse_chunk(&mut buf, &full[..7]).is_empty());
    let events = parse_sse_chunk(&mut buf, &full[7..]);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "你好");
    assert_eq!(events[0].event, "");

    // 注释行忽略、CRLF、多行 data
    let mut buf = Vec::new();
    let events = parse_sse_chunk(
        &mut buf,
        b": keepalive\r\nevent: message\r\ndata: line1\r\ndata: line2\r\n\r\n",
    );
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "message");
    assert_eq!(events[0].data, "line1\nline2");

    // 事件名与数据跨块分割
    let mut buf = Vec::new();
    assert!(parse_sse_chunk(&mut buf, b"event: delta\ndata: part").is_empty());
    let events = parse_sse_chunk(&mut buf, b"1\n\n");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "delta");
    assert_eq!(events[0].data, "part1");

    // 同块多事件与 [DONE]
    let mut buf = Vec::new();
    let events = parse_sse_chunk(&mut buf, b"data: a\n\ndata: [DONE]\n\n");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].data, "a");
    assert_eq!(events[1].data, "[DONE]");

    // 结尾缺少空行时由 flush_sse 兜底
    let mut buf = Vec::new();
    assert!(parse_sse_chunk(&mut buf, b"data: tail").is_empty());
    let events = flush_sse(&mut buf);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, "tail");
}

// ---------------------------------------------------------------------------
// ② OpenAI SSE：思考/文本增量、工具调用、请求格式、取消中止
// ---------------------------------------------------------------------------

const OPENAI_SSE: &str = r#"data: {"choices":[{"delta":{"reasoning_content":"先想"}}]}

data: {"choices":[{"delta":{"reasoning":"一步"}}]}

data: {"choices":[{"delta":{"content":"你好"}}]}

data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"snapshot","arguments":"{\"a\":"}}]}}]}

data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;

#[test]
fn openai_stream_parses_thinking_content_and_tool_calls() {
    let request_sink = Arc::new(Mutex::new(Vec::new()));
    let base = spawn_http_server(
        vec![(sse_response(OPENAI_SSE), 0)],
        Some(request_sink.clone()),
    );
    let base_url = format!("{base}/v1");
    let tool_schema = model_stream::openai_tool_schema(tools::SPECS);
    let messages = vec![json!({"role": "user", "content": "查看赛况"})];
    let req = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &base_url,
        model: "test-model",
        secret: "test-key-123456",
        system: "系统提示",
        messages: &messages,
        tools: &tool_schema,
        cancel_path: None,
    };
    let mut sink = CollectSink::default();
    let result = model_stream::stream_chat(&req, &mut sink).unwrap();
    assert_eq!(result.thinking, "先想一步");
    assert_eq!(result.text, "你好");
    assert_eq!(sink.thinking, "先想一步");
    assert_eq!(sink.text, "你好");
    assert_eq!(
        sink.thinking_parts,
        vec!["先想".to_string(), "一步".to_string()]
    );
    assert_eq!(sink.text_parts, vec!["你好".to_string()]);
    assert_eq!(result.tool_calls.len(), 1);
    assert_eq!(result.tool_calls[0].id, "call_1");
    assert_eq!(result.tool_calls[0].name, "snapshot");
    assert_eq!(result.tool_calls[0].arguments, "{\"a\":1}");
    assert_eq!(result.finish_reason, "tool_calls");

    let raw = {
        let guard = request_sink.lock().unwrap();
        String::from_utf8_lossy(&guard).to_string()
    };
    assert!(raw.starts_with("POST /v1/chat/completions "), "{raw}");
    let lower = raw.to_ascii_lowercase();
    assert!(lower.contains("authorization: bearer test-key-123456"));
    assert!(lower.contains("content-type: application/json"));
    assert!(lower.contains("accept: text/event-stream"));
    assert!(raw.contains("\"stream\":true"));
    assert!(raw.contains("\"tools\""));
    assert!(raw.contains("\"snapshot\""));
    assert!(raw.contains("\"role\":\"system\""));
    assert!(raw.contains("系统提示"));
}

struct CancellingSink {
    cancel: PathBuf,
    text: String,
}

impl StreamSink for CancellingSink {
    fn thinking(&mut self, _text: &str) {}

    fn text(&mut self, text: &str) {
        self.text.push_str(text);
        if !self.cancel.exists() {
            let _ = fs::write(&self.cancel, b"1");
        }
    }
}

#[test]
fn openai_stream_cancel_marker_aborts_and_reports_cancelled() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"一\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"二\"}}]}\n\ndata: [DONE]\n\n";
    let base = spawn_http_server(vec![(sse_response(body), 0)], None);
    let cancel = std::env::temp_dir().join(format!(
        "ccb-stream-cancel-{}-{}.flag",
        std::process::id(),
        store::random_hex()
    ));
    let _ = fs::remove_file(&cancel);
    let mut sink = CancellingSink {
        cancel: cancel.clone(),
        text: String::new(),
    };
    let messages = vec![json!({"role": "user", "content": "hi"})];
    let req = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &base,
        model: "m",
        secret: "sk-cancel-123456",
        system: "s",
        messages: &messages,
        tools: &[],
        cancel_path: Some(cancel.as_path()),
    };
    let err = model_stream::stream_chat(&req, &mut sink).unwrap_err();
    assert!(model_stream::is_cancelled_error(&err), "{err}");
    assert_eq!(sink.text, "一");
    let _ = fs::remove_file(&cancel);
}

// ---------------------------------------------------------------------------
// ③ Anthropic SSE：thinking / text / tool_use
// ---------------------------------------------------------------------------

const ANTHROPIC_SSE: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","content":[]}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"推理中"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"答案"}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"list_tasks","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"contest\":"}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"c1\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use"}}

event: message_stop
data: {"type":"message_stop"}

"#;

#[test]
fn anthropic_stream_parses_thinking_text_and_tool_use() {
    let request_sink = Arc::new(Mutex::new(Vec::new()));
    let base = spawn_http_server(
        vec![(sse_response(ANTHROPIC_SSE), 0)],
        Some(request_sink.clone()),
    );
    let base_url = format!("{base}/v1");
    let tool_schema = model_stream::anthropic_tool_schema(tools::SPECS);
    let messages = vec![json!({"role": "user", "content": "列出题目"})];
    let req = StreamRequest {
        protocol: Protocol::AnthropicMessages,
        base_url: &base_url,
        model: "claude-test",
        secret: "sk-ant-999999",
        system: "sys",
        messages: &messages,
        tools: &tool_schema,
        cancel_path: None,
    };
    let mut sink = CollectSink::default();
    let result = model_stream::stream_chat(&req, &mut sink).unwrap();
    assert_eq!(result.thinking, "推理中");
    assert_eq!(result.text, "答案");
    assert_eq!(sink.thinking, "推理中");
    assert_eq!(sink.text, "答案");
    assert_eq!(result.finish_reason, "tool_use");
    assert_eq!(result.tool_calls.len(), 1);
    assert_eq!(result.tool_calls[0].id, "toolu_1");
    assert_eq!(result.tool_calls[0].name, "list_tasks");
    assert_eq!(result.tool_calls[0].arguments, "{\"contest\":\"c1\"}");

    let raw = {
        let guard = request_sink.lock().unwrap();
        String::from_utf8_lossy(&guard).to_string()
    };
    assert!(raw.starts_with("POST /v1/messages "), "{raw}");
    let lower = raw.to_ascii_lowercase();
    assert!(lower.contains("x-api-key: sk-ant-999999"));
    assert!(lower.contains("anthropic-version: 2023-06-01"));
    assert!(raw.contains("\"max_tokens\":2048"));
    assert!(raw.contains("\"system\":\"sys\""));
    assert!(raw.contains("\"stream\":true"));
    assert!(raw.contains("\"input_schema\""));
    assert!(!raw.contains("\"messages\":[{\"role\":\"system\""));
}

// ---------------------------------------------------------------------------
// ④ 任务启动与轮询校验
// ---------------------------------------------------------------------------

#[test]
fn job_start_and_poll_validate_inputs() {
    let fixture = Fixture::new();
    let host = fixture.host();
    for bad in [
        json!({"text": ""}),
        json!({"text": "   "}),
        json!({"text": "a".repeat(4001)}),
    ] {
        let err = start(&host, &bad).unwrap_err().to_string();
        assert!(err.contains("消息"), "{err}");
    }
    let err = start(&host, &json!({"text": "hi", "approval": "always"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("approval"), "{err}");
    let err = start(&host, &json!({"text": "hi", "max_steps": "abc"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("max_steps"), "{err}");
    let err = start(&host, &json!({"text": "hi", "session": "../bad"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("会话"), "{err}");

    let long_job = "a".repeat(65);
    for bad_job in ["", "../x", "JOB1", "a/b", long_job.as_str()] {
        let err = poll(&host, &json!({"job": bad_job}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("任务编号无效"), "{bad_job}: {err}");
    }
    let err = poll(&host, &json!({"job": "j20990101000000abcdef"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("任务不存在或已过期"), "{err}");

    // 有效启动（临时布局未配置模型，后台任务应很快以 error 结束）
    let started = start(&host, &json!({"text": "你好", "approval": "confirm"})).unwrap();
    assert_eq!(started["ok"], true);
    let job = started["job"].as_str().unwrap().to_string();
    let session = started["session"].as_str().unwrap().to_string();
    assert!(valid_job_id(&job), "{job}");
    assert!(store::valid_session_id(&session), "{session}");
    let events = agent::read_events(&fixture.layout, &session);
    assert_eq!(events[0]["type"], "user");
    assert_eq!(events[0]["text"], "你好");
    let meta = store::read_json(&job_meta_path(&fixture.layout, &job)).unwrap();
    assert_eq!(meta["approval"], "confirm");
    assert_eq!(meta["session"], session);
    assert!(meta["created_ms"].as_u64().is_some());

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut state = "running".to_string();
    let mut result = Value::Null;
    while Instant::now() < deadline {
        let polled = poll(&host, &json!({"job": job, "after": 0})).unwrap();
        state = polled["state"].as_str().unwrap_or("").to_string();
        result = polled["result"].clone();
        if state != "running" {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(state, "error", "未配置模型的任务应以 error 结束: {result}");
    let err_text = result["error"].as_str().unwrap_or("");
    assert!(
        err_text.contains("模型") || err_text.contains("配置"),
        "{err_text}"
    );
    let polled = poll(&host, &json!({"job": job})).unwrap();
    assert!(polled["error"].as_str().is_some());
    let events = polled["events"].as_array().unwrap();
    assert!(
        events.iter().any(|e| e["type"] == "error"),
        "缺少 error 事件: {events:?}"
    );
    assert!(
        events.iter().any(|e| e["type"] == "note"),
        "缺少 note 事件: {events:?}"
    );
    let seqs: Vec<u64> = events.iter().filter_map(|e| e["seq"].as_u64()).collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "seq 必须递增: {seqs:?}"
    );
    let meta = store::read_json(&job_meta_path(&fixture.layout, &job)).unwrap();
    assert_eq!(meta["state"], "error");
    assert!(meta["updated_ms"].as_u64().is_some());
}

// ---------------------------------------------------------------------------
// ⑤ suggest_actions 工具
// ---------------------------------------------------------------------------

#[test]
fn suggest_actions_tool_is_t0_and_validates_actions() {
    assert_eq!(tools::tier_of("suggest_actions"), Some("T0"));
    assert_eq!(tools::label_of("suggest_actions"), "提供快捷操作");
    let reg = tools::registry();
    let row = reg["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "suggest_actions")
        .unwrap();
    assert_eq!(row["tier"], "T0");
    assert_eq!(row["confirm"], false);
    assert!(
        row["args"]["actions"]
            .as_str()
            .unwrap()
            .contains("快捷建议数组")
    );

    let long_label = "超长标签".repeat(30);
    let long_tab = "t".repeat(50);
    let raw = json!([
        {
            "label": "查看赛况",
            "prompt": "看一下赛况",
            "tool": "snapshot",
            "args": {"contest": "c1"},
            "page": "overview",
            "tab": "tab1",
            "extra": "drop"
        },
        {"label": long_label, "page": "bad-page", "tab": long_tab, "args": "not-object"},
        {"label": "打开设置", "page": "settings", "tab": "models"},
        {"label": "第四项", "prompt": "p4"},
        {"label": "第五项"},
        "garbage",
        {"foo": "bar"}
    ]);
    let out = tools::suggest_actions_result(&json!({"actions": raw})).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["summary"], "已提供快捷建议");
    let items = out["suggestions"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    let first = items[0].as_object().unwrap();
    assert_eq!(first.len(), 6);
    assert!(!first.contains_key("extra"));
    assert_eq!(first["page"], "overview");
    assert_eq!(first["tab"], "tab1");
    assert_eq!(first["args"]["contest"], "c1");
    let second = items[1].as_object().unwrap();
    assert!(second["label"].as_str().unwrap().chars().count() <= 40);
    assert!(!second.contains_key("page"));
    assert!(!second.contains_key("args"));
    assert!(second["tab"].as_str().unwrap().chars().count() <= 32);
    assert_eq!(items[2]["page"], "settings");
    assert_eq!(items[3]["label"], "第四项");

    assert!(tools::suggest_actions_result(&json!({})).is_err());
    assert!(tools::suggest_actions_result(&json!({"actions": []})).is_err());
    assert!(
        tools::suggest_actions_result(&json!({"actions": [{"foo": 1}, 3, {"label": "   "}]}))
            .is_err()
    );
}

// ---------------------------------------------------------------------------
// ⑥ 任务 JSONL 断点（after）与状态读取
// ---------------------------------------------------------------------------

#[test]
fn job_poll_reads_events_after_breakpoint_and_tolerates_bad_lines() {
    let fixture = Fixture::new();
    let host = fixture.host();
    let job = "jtestjob6";
    let jobs = jobs_dir(&fixture.layout);
    fs::create_dir_all(&jobs).unwrap();
    let mut lines = String::new();
    for i in 1..=5u64 {
        lines.push_str(
            &json!({"seq": i, "type": "assistant_delta", "text": format!("t{i}")}).to_string(),
        );
        lines.push('\n');
    }
    lines.push_str("not-json-line\n");
    lines.push_str(&json!({"seq": 6, "type": "done", "reply": "ok"}).to_string());
    lines.push('\n');
    fs::write(job_log_path(&fixture.layout, job), lines).unwrap();
    store::write_json(
        &job_meta_path(&fixture.layout, job),
        &json!({
            "state": "done",
            "session": "s20260101-000000-abcd",
            "job": job,
            "created_ms": 1,
            "approval": "confirm",
            "result": {
                "session": "s20260101-000000-abcd",
                "reply": "ok",
                "pending": [],
                "steps": [],
                "steps_used": 1,
                "suggestions": []
            }
        }),
    )
    .unwrap();
    let p1 = poll(&host, &json!({"job": job, "after": 2})).unwrap();
    assert_eq!(p1["state"], "done");
    assert_eq!(p1["session"], "s20260101-000000-abcd");
    let seqs: Vec<u64> = p1["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, vec![3, 4, 5, 6]);
    assert_eq!(p1["next_after"], 6);
    assert_eq!(p1["result"]["reply"], "ok");
    let p2 = poll(&host, &json!({"job": job, "after": 6})).unwrap();
    assert!(p2["events"].as_array().unwrap().is_empty());
    assert_eq!(p2["next_after"], 6);

    // 单次最多 200 条事件
    let job2 = "jcapjob7";
    let mut lines = String::new();
    for i in 1..=205u64 {
        lines.push_str(&json!({"seq": i, "type": "status", "state": "thinking"}).to_string());
        lines.push('\n');
    }
    fs::write(job_log_path(&fixture.layout, job2), lines).unwrap();
    store::write_json(
        &job_meta_path(&fixture.layout, job2),
        &json!({
            "state": "running",
            "session": "s20260101-000000-abcd",
            "job": job2,
            "created_ms": 1,
            "approval": "auto"
        }),
    )
    .unwrap();
    let p3 = poll(&host, &json!({"job": job2})).unwrap();
    assert_eq!(p3["events"].as_array().unwrap().len(), 200);
    assert_eq!(p3["next_after"], 200);
    assert_eq!(p3["result"], Value::Null);
    let p4 = poll(&host, &json!({"job": job2, "after": 200})).unwrap();
    assert_eq!(p4["events"].as_array().unwrap().len(), 5);
    assert_eq!(p4["next_after"], 205);
}

// ---------------------------------------------------------------------------
// ⑦ 原生工具 schema 与端点构造
// ---------------------------------------------------------------------------

#[test]
fn native_tool_schemas_cover_specs_and_endpoint_dedupes() {
    let openai = model_stream::openai_tool_schema(tools::SPECS);
    let anthropic = model_stream::anthropic_tool_schema(tools::SPECS);
    assert_eq!(openai.len(), tools::SPECS.len());
    assert_eq!(anthropic.len(), tools::SPECS.len());
    assert!(openai.iter().all(|t| {
        t["type"] == "function"
            && t["function"]["parameters"]["type"] == "object"
            && t["function"]["parameters"]["additionalProperties"] == true
    }));
    let suggest = openai
        .iter()
        .find(|t| t["function"]["name"] == "suggest_actions")
        .unwrap();
    assert_eq!(
        suggest["function"]["parameters"]["properties"]["actions"]["type"],
        "string"
    );
    assert!(
        suggest["function"]["description"]
            .as_str()
            .unwrap()
            .contains("快捷建议")
    );
    let snap = openai
        .iter()
        .find(|t| t["function"]["name"] == "snapshot")
        .unwrap();
    assert_eq!(
        snap["function"]["parameters"]["properties"]
            .as_object()
            .unwrap()
            .len(),
        0
    );
    assert!(anthropic.iter().all(|t| {
        t["input_schema"]["type"] == "object"
            && t.get("function").is_none()
            && t["name"].as_str().is_some()
    }));

    assert_eq!(
        model_stream::endpoint(Protocol::OpenAiChat, "http://127.0.0.1:1/v1"),
        "http://127.0.0.1:1/v1/chat/completions"
    );
    assert_eq!(
        model_stream::endpoint(
            Protocol::OpenAiChat,
            "http://127.0.0.1:1/v1/chat/completions"
        ),
        "http://127.0.0.1:1/v1/chat/completions"
    );
    assert_eq!(
        model_stream::endpoint(Protocol::AnthropicMessages, "http://127.0.0.1:1/v1/"),
        "http://127.0.0.1:1/v1/messages"
    );
    assert_eq!(
        model_stream::endpoint(
            Protocol::AnthropicMessages,
            "http://127.0.0.1:1/v1/messages"
        ),
        "http://127.0.0.1:1/v1/messages"
    );
    assert_eq!(
        model_stream::protocol_of("openai-chat"),
        Some(Protocol::OpenAiChat)
    );
    assert_eq!(
        model_stream::protocol_of("anthropic-messages"),
        Some(Protocol::AnthropicMessages)
    );
    assert_eq!(
        model_stream::protocol_of("anthropic"),
        Some(Protocol::AnthropicMessages)
    );
    assert_eq!(model_stream::protocol_of("responses"), None);
    assert_eq!(model_stream::protocol_of("custom"), None);
}

// ---------------------------------------------------------------------------
// ⑧ 错误无密钥：401 与 HTML 错误响应
// ---------------------------------------------------------------------------

#[test]
fn http_errors_are_readable_and_never_leak_secret() {
    let secret = "sk-super-secret-998877";
    let body = format!(r#"{{"error":{{"message":"invalid api key: {secret}"}}}}"#);
    let base = spawn_http_server(vec![(json_response("401 Unauthorized", &body), 0)], None);
    let messages = vec![json!({"role": "user", "content": "hi"})];
    let req = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &base,
        model: "m",
        secret,
        system: "s",
        messages: &messages,
        tools: &[],
        cancel_path: None,
    };
    let mut sink = CollectSink::default();
    let err = model_stream::stream_chat(&req, &mut sink).unwrap_err();
    assert!(err.contains("401"), "{err}");
    assert!(err.contains("认证失败"), "{err}");
    assert!(!err.contains(secret), "错误不应包含密钥: {err}");

    let html = "<html><body>404 Not Found</body></html>";
    let base2 = spawn_http_server(vec![(json_response("404 Not Found", html), 0)], None);
    let req2 = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &base2,
        model: "m",
        secret,
        system: "s",
        messages: &messages,
        tools: &[],
        cancel_path: None,
    };
    let err2 = model_stream::stream_chat(&req2, &mut sink).unwrap_err();
    assert!(err2.contains("404"), "{err2}");
    assert!(!err2.contains("<html"), "{err2}");
    assert!(!err2.contains(secret), "{err2}");
}

// ---------------------------------------------------------------------------
// ⑨ 审批逻辑与文本门控
// ---------------------------------------------------------------------------

#[test]
fn approval_gate_logic_matches_modes() {
    assert_eq!(gate_tool(Some("T0"), "confirm", false), ToolGate::Execute);
    assert_eq!(gate_tool(Some("T1"), "auto", false), ToolGate::Execute);
    assert_eq!(gate_tool(Some("T2"), "confirm", false), ToolGate::Pending);
    assert_eq!(gate_tool(Some("T2"), "confirm", true), ToolGate::Execute);
    assert_eq!(gate_tool(Some("T2"), "auto", false), ToolGate::Execute);
    assert_eq!(gate_tool(Some("T3"), "auto", true), ToolGate::Deny);
    assert_eq!(gate_tool(None, "auto", true), ToolGate::Deny);
    assert_eq!(gate_tool(None, "confirm", false), ToolGate::Deny);
}

#[test]
fn text_gate_buffers_json_actions_and_streams_plain_text() {
    let mut gate = TextGate::new();
    assert!(gate.feed("{\"say\":").is_empty());
    assert!(gate.is_suppressed());
    assert!(gate.finish().is_none());

    let mut gate = TextGate::new();
    assert_eq!(gate.feed("  你好"), vec!["  你好".to_string()]);
    assert_eq!(gate.feed("世界"), vec!["世界".to_string()]);

    let mut gate = TextGate::new();
    assert!(gate.feed("  ").is_empty());
    assert_eq!(gate.feed("你好"), vec!["  你好".to_string()]);

    let mut gate = TextGate::new();
    assert!(gate.feed("```json\n{}").is_empty());
    assert!(gate.is_suppressed());
}

// ---------------------------------------------------------------------------
// ⑩ DeepSeek 思考模式 reasoning_content 回传与单步超限工具调用
// ---------------------------------------------------------------------------

fn request_json(raw: &[u8]) -> Value {
    let Some(end) = header_end(raw) else {
        return Value::Null;
    };
    serde_json::from_slice::<Value>(&raw[end..]).unwrap_or(Value::Null)
}

/// 模拟 DeepSeek 思考模式服务端校验：带 tool_calls 的 assistant 消息必须回传非空
/// `reasoning_content`，否则返回 400。
fn deepseek_reasoning_violation(body: &Value) -> Option<String> {
    let messages = body.get("messages")?.as_array()?;
    for msg in messages {
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let has_tool_calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|calls| !calls.is_empty());
        if !has_tool_calls {
            continue;
        }
        let passed_back = msg
            .get("reasoning_content")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty());
        if !passed_back {
            return Some(
                "The reasoning_content in the thinking mode must be passed back to the API"
                    .to_string(),
            );
        }
    }
    None
}

/// 本地 mock：按 DeepSeek 校验规则决定返回 400 还是成功 SSE。
fn spawn_deepseek_validating_server(
    ok_sse: String,
    request_sink: Option<Arc<Mutex<Vec<u8>>>>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let req = read_http_request(&mut stream);
            let body = request_json(&req);
            let response = match deepseek_reasoning_violation(&body) {
                Some(message) => json_response(
                    "400 Bad Request",
                    &json!({"error": {"message": message, "type": "invalid_request_error"}})
                        .to_string(),
                ),
                None => sse_response(&ok_sse),
            };
            if let Some(sink) = request_sink {
                *sink.lock().unwrap() = req;
            }
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    format!("http://{addr}")
}

#[test]
fn openai_assistant_tool_call_message_carries_reasoning_content_verbatim() {
    let calls = vec![model_stream::ToolCall {
        id: "call_1".to_string(),
        name: "snapshot".to_string(),
        arguments: "{}".to_string(),
    }];

    let mut messages = vec![json!({"role": "user", "content": "查看赛况"})];
    append_assistant_tool_calls(
        &mut messages,
        Protocol::OpenAiChat,
        "好的",
        "先想一步\n第二行思考",
        &calls,
    );
    let assistant = messages.last().unwrap();
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["content"], "好的");
    assert_eq!(assistant["reasoning_content"], "先想一步\n第二行思考");
    assert_eq!(assistant["tool_calls"][0]["id"], "call_1");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "snapshot");

    // 空 thinking 不写 reasoning_content；content 为空时仍保留原行为
    let mut empty = Vec::new();
    append_assistant_tool_calls(&mut empty, Protocol::OpenAiChat, "", "", &calls);
    assert!(empty[0].get("reasoning_content").is_none());
    assert_eq!(empty[0]["content"], Value::Null);

    // 仅 thinking 非空也要回传
    let mut thinking_only = Vec::new();
    append_assistant_tool_calls(&mut thinking_only, Protocol::OpenAiChat, "", "思考", &calls);
    assert_eq!(thinking_only[0]["content"], Value::Null);
    assert_eq!(thinking_only[0]["reasoning_content"], "思考");

    // 纯文本 assistant 消息同样回传 reasoning_content（仅 OpenAI Chat）
    let mut text_messages = Vec::new();
    append_assistant_text(&mut text_messages, Protocol::OpenAiChat, "回答", "文本思考");
    assert_eq!(text_messages[0]["reasoning_content"], "文本思考");
    let mut text_no_thinking = Vec::new();
    append_assistant_text(&mut text_no_thinking, Protocol::OpenAiChat, "回答", "");
    assert!(text_no_thinking[0].get("reasoning_content").is_none());

    // Anthropic 保持原有行为：不伪造 thinking 块，也不写 reasoning_content
    let mut anthropic = Vec::new();
    append_assistant_tool_calls(
        &mut anthropic,
        Protocol::AnthropicMessages,
        "回答",
        "思考",
        &calls,
    );
    assert!(anthropic[0].get("reasoning_content").is_none());
    let content = anthropic[0]["content"].as_array().unwrap();
    assert!(content.iter().all(|block| block["type"] != "thinking"));
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "tool_use");
}

#[test]
fn over_limit_native_tool_calls_keep_all_ids_and_report_not_executed() {
    let calls: Vec<model_stream::ToolCall> = (0..6)
        .map(|i| model_stream::ToolCall {
            id: format!("call_{i}"),
            name: "snapshot".to_string(),
            arguments: "{}".to_string(),
        })
        .collect();
    let (kept, truncated, skipped) = plan_native_calls(&calls);
    assert_eq!(kept.len(), 6, "超过执行上限但未超过硬上限的调用应全部保留");
    assert_eq!(truncated, 0);
    assert_eq!(skipped, 2);

    let mut messages = vec![json!({"role": "user", "content": "批量查询"})];
    append_assistant_tool_calls(&mut messages, Protocol::OpenAiChat, "", "批量思考", &kept);
    assert_eq!(messages[1]["reasoning_content"], "批量思考");
    assert_eq!(messages[1]["tool_calls"].as_array().unwrap().len(), 6);

    let mut results: Vec<(String, String)> = Vec::new();
    for (idx, call) in kept.iter().enumerate() {
        if idx >= MAX_ACTIONS_PER_STEP {
            results.push((call.id.clone(), skipped_call_result()));
        } else {
            results.push((call.id.clone(), "{\"ok\":true}".to_string()));
        }
    }
    append_tool_results(&mut messages, Protocol::OpenAiChat, &results);

    let tool_rows: Vec<&Value> = messages.iter().filter(|m| m["role"] == "tool").collect();
    assert_eq!(
        tool_rows.len(),
        kept.len(),
        "每个 tool_call_id 都必须有 tool 结果"
    );
    for call in &kept {
        let row = tool_rows
            .iter()
            .find(|m| m["tool_call_id"] == call.id)
            .unwrap_or_else(|| panic!("缺少 {} 的工具结果", call.id));
        let content = row["content"].as_str().unwrap_or("");
        assert!(!content.is_empty(), "{call:?} 的结果为空");
    }
    for call in &kept[MAX_ACTIONS_PER_STEP..] {
        let row = tool_rows
            .iter()
            .find(|m| m["tool_call_id"] == call.id)
            .unwrap();
        assert!(
            row["content"]
                .as_str()
                .unwrap_or("")
                .contains(SKIPPED_CALL_RESULT),
            "超限调用应明确告知模型未执行: {row}"
        );
    }

    // 硬上限防滥用：16 个调用保留 12 个（前 4 执行、后 8 未执行），其余截断
    let many: Vec<model_stream::ToolCall> = (0..16)
        .map(|i| model_stream::ToolCall {
            id: format!("call_{i}"),
            name: "snapshot".to_string(),
            arguments: "{}".to_string(),
        })
        .collect();
    let (kept_many, truncated_many, skipped_many) = plan_native_calls(&many);
    assert_eq!(kept_many.len(), MAX_NATIVE_CALLS_PER_STEP);
    assert_eq!(kept_many.len(), 12);
    assert_eq!(truncated_many, 4);
    assert_eq!(skipped_many, 8);
    assert_eq!(kept_many[0].id, "call_0");
    assert_eq!(kept_many[11].id, "call_11");
    assert!(kept_many.iter().all(|c| c.id != "call_12"));
}

const DEEPSEEK_REASONING_TOOL_SSE: &str = r#"data: {"choices":[{"delta":{"reasoning_content":"先查赛况再决定"}}]}

data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_snap","function":{"name":"snapshot","arguments":"{}"}}]}}]}

data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;

#[test]
fn deepseek_thinking_tool_call_round_trip_passes_reasoning_back_and_avoids_400() {
    let tool_schema = model_stream::openai_tool_schema(tools::SPECS);
    let mut messages = vec![json!({"role": "user", "content": "查看赛况"})];

    // 第一轮：mock 返回 reasoning_content + 原生 tool_call
    let base1 = spawn_http_server(vec![(sse_response(DEEPSEEK_REASONING_TOOL_SSE), 0)], None);
    let url1 = format!("{base1}/v1");
    let req1 = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &url1,
        model: "deepseek-reasoner",
        secret: "test-key-123456",
        system: "系统提示",
        messages: &messages,
        tools: &tool_schema,
        cancel_path: None,
    };
    let mut sink1 = CollectSink::default();
    let first = model_stream::stream_chat(&req1, &mut sink1).unwrap();
    assert_eq!(first.thinking, "先查赛况再决定");
    assert_eq!(first.tool_calls.len(), 1);
    assert_eq!(first.tool_calls[0].id, "call_snap");
    assert_eq!(first.tool_calls[0].name, "snapshot");

    // 主循环行为：保存本轮 thinking，写入 assistant tool_calls 消息并补工具结果
    append_assistant_tool_calls(
        &mut messages,
        Protocol::OpenAiChat,
        &first.text,
        &first.thinking,
        &first.tool_calls,
    );
    append_tool_results(
        &mut messages,
        Protocol::OpenAiChat,
        &[("call_snap".to_string(), "{\"ok\":true}".to_string())],
    );

    // 第二轮：校验服务只有在 reasoning_content 原样回传时才返回 200 SSE
    let sink2 = Arc::new(Mutex::new(Vec::new()));
    let base2 = spawn_deepseek_validating_server(
        "data: {\"choices\":[{\"delta\":{\"content\":\"赛况正常\"}}]}\n\ndata: [DONE]\n\n"
            .to_string(),
        Some(sink2.clone()),
    );
    let url2 = format!("{base2}/v1");
    let req2 = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &url2,
        model: "deepseek-reasoner",
        secret: "test-key-123456",
        system: "系统提示",
        messages: &messages,
        tools: &tool_schema,
        cancel_path: None,
    };
    let mut out2 = CollectSink::default();
    let second = model_stream::stream_chat(&req2, &mut out2).unwrap();
    assert_eq!(second.text, "赛况正常");
    assert_eq!(out2.text, "赛况正常");

    // 第二轮真实请求体：assistant tool_calls 消息带相同 reasoning_content，且工具结果齐全
    let raw2 = sink2.lock().unwrap().clone();
    assert!(
        String::from_utf8_lossy(&raw2).starts_with("POST /v1/chat/completions "),
        "{}",
        String::from_utf8_lossy(&raw2)
    );
    let body2 = request_json(&raw2);
    let sent = body2["messages"].as_array().unwrap();
    let assistant = sent
        .iter()
        .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
        .expect("第二轮请求缺少 assistant tool_calls 消息");
    assert_eq!(assistant["reasoning_content"], "先查赛况再决定");
    assert_eq!(assistant["tool_calls"][0]["id"], "call_snap");
    assert!(
        sent.iter()
            .any(|m| m["role"] == "tool" && m["tool_call_id"] == "call_snap"),
        "第二轮请求缺少工具结果: {sent:?}"
    );
    assert!(deepseek_reasoning_violation(&body2).is_none());

    // 对照组：移除 reasoning_content（修复前行为）时，同一 mock 必须返回 400
    let mut broken = messages.clone();
    let target = broken
        .iter_mut()
        .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
        .unwrap();
    target.as_object_mut().unwrap().remove("reasoning_content");
    let base3 = spawn_deepseek_validating_server(
        "data: {\"choices\":[{\"delta\":{\"content\":\"不应成功\"}}]}\n\ndata: [DONE]\n\n"
            .to_string(),
        None,
    );
    let url3 = format!("{base3}/v1");
    let req3 = StreamRequest {
        protocol: Protocol::OpenAiChat,
        base_url: &url3,
        model: "deepseek-reasoner",
        secret: "test-key-123456",
        system: "系统提示",
        messages: &broken,
        tools: &tool_schema,
        cancel_path: None,
    };
    let mut out3 = CollectSink::default();
    let err = model_stream::stream_chat(&req3, &mut out3).unwrap_err();
    assert!(err.contains("400"), "{err}");
    assert!(
        err.contains("The reasoning_content in the thinking mode must be passed back to the API"),
        "{err}"
    );
}
