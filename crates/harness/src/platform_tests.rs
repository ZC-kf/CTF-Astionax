use super::*;
use crate::{store, tools};
use ccb_archive::Archive;
use ccb_domain::layout::Layout;
use ccb_domain::{Annotation, Source, ToolClaim};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const TOKEN: &str = "ctfd-local-test-token-123456";

// ---------------------------------------------------------------------------
// 临时工作区
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "ccb-platform-{tag}-{}-{}-{}",
            std::process::id(),
            store::now_ms(),
            store::random_hex()
        ));
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Env {
    _dir: TempDir,
    layout: Layout,
    root: PathBuf,
    secret: PathBuf,
    workspace_id: String,
}

fn env(tag: &str) -> Env {
    let dir = TempDir::new(tag);
    let base = dir.0.clone();
    let layout = Layout::from_base(&base);
    let root = base.join("workspace");
    let (workspace_id, _) = {
        let archive = Archive::init(&root).unwrap();
        let id = archive.workspace_id().unwrap().to_string();
        (id, ())
    };
    let secret = base.join("secret");
    fs::create_dir_all(&secret).unwrap();
    Env {
        _dir: dir,
        layout,
        root,
        secret,
        workspace_id,
    }
}

fn host<'a>(e: &'a Env) -> tools::Host<'a> {
    tools::Host {
        layout: &e.layout,
        secret_dir: &e.secret,
        root: &e.root,
        workspace_id: &e.workspace_id,
        archive: None,
        archive_lock: None,
    }
}

fn call(e: &Env, op: &str, payload: Value) -> ccb_archive::Result<Value> {
    crate::request_at(&e.layout, &e.secret, &e.root, &e.workspace_id, op, &payload)
}

fn find_task<'a>(value: &'a Value, external_id: &str) -> &'a Value {
    value["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["external_id"].as_str() == Some(external_id))
        .unwrap()
}

// ---------------------------------------------------------------------------
// 本地 mock CTFd
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MockChallenge {
    id: String,
    name: String,
    category: String,
    value: u64,
    description: String,
    connection_info: String,
    kind_type: String,
    hints: Value,
    tags: Value,
    files: Vec<String>,
    solved_by_me: Option<bool>,
    in_solves: bool,
}

impl MockChallenge {
    fn new(id: &str, name: &str, category: &str, value: u64) -> MockChallenge {
        MockChallenge {
            id: id.to_string(),
            name: name.to_string(),
            category: category.to_string(),
            value,
            description: String::new(),
            connection_info: String::new(),
            kind_type: "standard".into(),
            hints: json!([]),
            tags: json!([]),
            files: Vec::new(),
            solved_by_me: Some(false),
            in_solves: false,
        }
    }
}

struct MockState {
    token: String,
    challenges: BTreeMap<String, MockChallenge>,
    files: BTreeMap<String, Vec<u8>>,
    login_html_always: bool,
    fail_detail: HashSet<String>,
    solves_rows: BTreeMap<String, Vec<Value>>,
    challenges_retry_after_s: Option<u64>,
    attempt_status: Option<u16>,
}

impl MockState {
    fn new(token: &str) -> MockState {
        MockState {
            token: token.to_string(),
            challenges: BTreeMap::new(),
            files: BTreeMap::new(),
            login_html_always: false,
            fail_detail: HashSet::new(),
            solves_rows: BTreeMap::new(),
            challenges_retry_after_s: None,
            attempt_status: None,
        }
    }

    fn html_only() -> MockState {
        let mut state = MockState::new(TOKEN);
        state.login_html_always = true;
        state
    }

    fn add_challenge(&mut self, challenge: MockChallenge, files: Vec<(&str, Vec<u8>)>) {
        for (url, bytes) in files {
            let path = url.split('?').next().unwrap_or(url);
            self.files.insert(path.to_string(), bytes);
        }
        self.challenges.insert(challenge.id.clone(), challenge);
    }
}

fn id_value(id: &str) -> Value {
    match id.parse::<u64>() {
        Ok(n) => json!(n),
        Err(_) => json!(id),
    }
}

struct MockServer {
    addr: String,
    state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(state: MockState) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let local = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(state));
        let stop = Arc::new(AtomicBool::new(false));
        let state_thread = state.clone();
        let stop_thread = stop.clone();
        let handle = thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => handle_conn(stream, &state_thread),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        MockServer {
            addr: format!("http://{local}"),
            state,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        self.addr.clone()
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut MockState) -> R) -> R {
        let mut guard = self.state.lock().unwrap();
        f(&mut guard)
    }

    fn set_solved_by_me(&self, id: &str, solved: bool) {
        self.with_state(|state| {
            if let Some(challenge) = state.challenges.get_mut(id) {
                challenge.solved_by_me = Some(solved);
            }
        });
    }

    fn set_solves(&self, id: &str, rows: Vec<Value>) {
        self.with_state(|state| {
            state.solves_rows.insert(id.to_string(), rows);
        });
    }

    fn set_challenges_retry_after(&self, secs: Option<u64>) {
        self.with_state(|state| state.challenges_retry_after_s = secs);
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr.trim_start_matches("http://"));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, HashMap<String, String>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(head_rel) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head_end = head_rel + 4;
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let mut lines = head.split("\r\n");
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let target = parts.next().unwrap_or("").to_string();
                    let mut headers = HashMap::new();
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }
                    let content_len = headers
                        .get("content-length")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    while buf.len() < head_end + content_len {
                        match stream.read(&mut tmp) {
                            Ok(0) => break,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                            Err(_) => break,
                        }
                    }
                    return Some((method, target, headers));
                }
            }
            Err(_) => break,
        }
    }
    None
}

fn write_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_response_with_headers(
    stream: &mut TcpStream,
    status: u16,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) {
    let reason = match status {
        429 => "Too Many Requests",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_json(stream: &mut TcpStream, status: u16, value: &Value) {
    let body = serde_json::to_vec(value).unwrap();
    write_response(stream, status, "application/json", &body);
}

fn handle_conn(mut stream: TcpStream, state: &Arc<Mutex<MockState>>) {
    let _ = stream.set_nonblocking(false);
    let Some((_method, target, headers)) = read_http_request(&mut stream) else {
        return;
    };
    let guard = state.lock().unwrap();
    let (path, _query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target.as_str(), None),
    };
    if guard.login_html_always {
        let body = "<html><body>请登录 CTFd</body></html>".as_bytes();
        return write_response(&mut stream, 200, "text/html; charset=utf-8", body);
    }
    if path.starts_with("/api/") {
        let auth = headers.get("authorization").cloned().unwrap_or_default();
        let has_json = headers
            .get("content-type")
            .is_some_and(|v| v.to_ascii_lowercase().contains("application/json"));
        if !auth.is_empty() && !has_json {
            // 模拟 CTFd 3.8：令牌请求缺少 JSON Content-Type 时落到登录页
            let body = "<html><body>请登录</body></html>".as_bytes();
            return write_response(&mut stream, 200, "text/html; charset=utf-8", body);
        }
        let expected = format!("Token {}", guard.token);
        if auth != expected {
            let body = json!({"success": false, "errors": ["forbidden"]});
            return write_json(&mut stream, 403, &body);
        }
        if path == "/api/v1/users/me" {
            let body = json!({"success": true, "data": {"id": 7, "name": "测试选手", "team_id": 3, "team": {"id": 3, "name": "本队"}}});
            return write_json(&mut stream, 200, &body);
        }
        if path == "/api/v1/teams/me" {
            let body = json!({"success": true, "data": {"id": 3, "name": "本队"}});
            return write_json(&mut stream, 200, &body);
        }
        if path == "/api/v1/configs" {
            let body = json!({"success": true, "data": {"ctf_name": "本地测试赛"}});
            return write_json(&mut stream, 200, &body);
        }
        if path == "/api/v1/challenges/attempt" {
            if let Some(code) = guard.attempt_status {
                let body = json!({"success": false, "errors": ["probe"]});
                return write_json(&mut stream, code, &body);
            }
            let body =
                json!({"success": false, "errors": ["missing flag probe (no real flag sent)"]});
            return write_json(&mut stream, 400, &body);
        }
        if path == "/api/v1/challenges" {
            if let Some(secs) = guard.challenges_retry_after_s {
                let body = json!({"success": false, "errors": ["rate limited"]});
                let text = serde_json::to_vec(&body).unwrap();
                return write_response_with_headers(
                    &mut stream,
                    429,
                    &[("Retry-After", &secs.to_string())],
                    &text,
                );
            }
            let data: Vec<Value> = guard
                .challenges
                .values()
                .map(|c| {
                    json!({
                        "id": id_value(&c.id),
                        "name": c.name,
                        "category": c.category,
                        "value": c.value,
                        "solves": guard.solves_rows.get(&c.id).map(|r| r.len()).unwrap_or(0),
                        "solved_by_me": c.solved_by_me.unwrap_or(false),
                    })
                })
                .collect();
            let body = json!({"success": true, "data": data});
            return write_json(&mut stream, 200, &body);
        }
        if path == "/api/v1/users/me/solves" {
            let data: Vec<Value> = guard
                .challenges
                .values()
                .filter(|c| c.in_solves || c.solved_by_me == Some(true))
                .map(|c| json!({"challenge_id": id_value(&c.id)}))
                .collect();
            let body = json!({"success": true, "data": data});
            return write_json(&mut stream, 200, &body);
        }
        if let Some(rest) = path.strip_prefix("/api/v1/challenges/") {
            if let Some(cid) = rest.strip_suffix("/solves") {
                let rows = guard.solves_rows.get(cid).cloned().unwrap_or_default();
                let body = json!({"success": true, "data": rows});
                return write_json(&mut stream, 200, &body);
            }
            if guard.fail_detail.contains(rest) {
                let body = "<html><body>坏响应</body></html>".as_bytes();
                return write_response(&mut stream, 200, "text/html; charset=utf-8", body);
            }
            if let Some(c) = guard.challenges.get(rest) {
                let data = json!({
                    "id": id_value(&c.id),
                    "name": c.name,
                    "description": c.description,
                    "category": c.category,
                    "value": c.value,
                    "type": c.kind_type,
                    "connection_info": c.connection_info,
                    "hints": c.hints,
                    "tags": c.tags,
                    "files": c.files,
                    "solved_by_me": c.solved_by_me.unwrap_or(false),
                });
                let body = json!({"success": true, "data": data});
                return write_json(&mut stream, 200, &body);
            }
            let body = json!({"success": false, "errors": ["not found"]});
            return write_json(&mut stream, 404, &body);
        }
        let body = json!({"success": false});
        return write_json(&mut stream, 404, &body);
    }
    if let Some(bytes) = guard.files.get(path) {
        return write_response(&mut stream, 200, "application/octet-stream", bytes);
    }
    let body = json!({"success": false});
    write_json(&mut stream, 404, &body);
}

fn two_challenge_mock() -> (MockState, Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut state = MockState::new(TOKEN);
    let txt = "题目文件内容\n".as_bytes().to_vec();
    let blob: Vec<u8> = (0u8..=255).cycle().take(300).collect();
    let readme = b"# pwn readme\n".to_vec();
    let mut c1 = MockChallenge::new("1", "签到 题", "Web", 100);
    c1.description = "<p>你好，世界 &amp; hello</p><script>alert(1)</script><p>第二行</p>".into();
    c1.connection_info = "http://example.test:8080".into();
    c1.hints = json!([{"id": 1, "content": "看源码", "cost": 10}]);
    c1.tags = json!(["入门", "web"]);
    c1.files = vec![
        "/files/1/%E9%A2%98%E7%9B%AE.txt?token=file-query-secret".into(),
        "/files/1/blob.bin?x=1&y=2".into(),
    ];
    state.add_challenge(
        c1,
        vec![
            ("/files/1/%E9%A2%98%E7%9B%AE.txt", txt.clone()),
            ("/files/1/blob.bin", blob.clone()),
        ],
    );
    let mut c2 = MockChallenge::new("2", "Pwn 题", "Pwn", 250);
    c2.description = "<b>二进制</b><br>第二行".into();
    c2.tags = json!(["pwn"]);
    c2.files = vec!["/files/2/readme.md".into()];
    c2.in_solves = true;
    state.add_challenge(c2, vec![("/files/2/readme.md", readme.clone())]);
    (state, txt, blob, readme)
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[test]
fn save_config_is_secret_free_and_validation_rejects_bad_inputs() {
    for op in [
        "platform-info",
        "platform-test",
        "platform-save",
        "platform-sync",
        "platform-refresh",
        "platform-dispatch-btfly",
        "platform-apply-swarm",
        "platform-clear-swarm",
    ] {
        assert!(crate::handles(op), "handles 缺少 {op}");
    }
    let e = env("save");
    let info0 = call(&e, "platform-info", json!({})).unwrap();
    assert!(info0["ok"] == true);
    assert_eq!(info0["config"]["kind"], "none");
    assert!(info0["config"]["has_token"] == false);
    assert!(info0["tasks"].as_array().unwrap().is_empty());
    assert_eq!(info0["counts"]["challenges"], 0);
    assert!(info0["last_run"].is_null());

    for payload in [
        json!({"kind": "ctfd", "base_url": "ftp://x"}),
        json!({"kind": "ctfd", "base_url": "http://user:pass@127.0.0.1:1"}),
        json!({"kind": "ctfd", "base_url": "http://127.0.0.1:1?x=1"}),
        json!({"kind": "ctfd", "base_url": "http://127.0.0.1:1 has space"}),
        json!({"kind": "ctfd", "base_url": "http://127.0.0.1:1", "token": "short"}),
        json!({"kind": "ctfd", "base_url": "http://127.0.0.1:1", "contest": "Bad Name"}),
        json!({"kind": "bad", "base_url": "http://127.0.0.1:1"}),
    ] {
        let err = call(&e, "platform-save", payload).unwrap_err().to_string();
        assert!(!err.contains(TOKEN), "错误不得回显令牌");
    }
    assert!(
        !super::config_path(&e.layout).exists(),
        "校验失败不应写入配置"
    );

    let saved = call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": "http://127.0.0.1:9/",
            "token": TOKEN,
            "contest": "c1",
            "apply_swarm": false
        }),
    )
    .unwrap();
    assert!(saved["ok"] == true);
    assert!(saved["supported"] == true);
    assert!(saved["token_saved"] == true);
    assert!(saved["swarm_env_updated"] == false);
    assert!(
        !saved.to_string().contains(TOKEN),
        "保存返回不得包含明文令牌"
    );

    let cfg_text = fs::read_to_string(super::config_path(&e.layout)).unwrap();
    assert!(!cfg_text.contains(TOKEN));
    let cfg_val: Value = serde_json::from_str(&cfg_text).unwrap();
    assert_eq!(cfg_val["schema"], "ccb-platform/1");
    assert_eq!(cfg_val["kind"], "ctfd");
    assert_eq!(cfg_val["base_url"], "http://127.0.0.1:9");
    assert_eq!(cfg_val["contest"], "c1");
    assert!(cfg_val.get("token").is_none());

    let secret_blob = fs::read(super::token_path(&e.secret)).unwrap();
    assert!(
        !secret_blob
            .windows(TOKEN.len())
            .any(|w| w == TOKEN.as_bytes()),
        "令牌文件不得存明文"
    );
    assert!(super::has_token(&e.secret));

    let info = call(&e, "platform-info", json!({})).unwrap();
    assert!(info["config"]["has_token"] == true);
    assert!(info["config"]["token_saved"] == true);
    assert_eq!(info["config"]["kind"], "ctfd");
    assert_eq!(info["config"]["contest"], "c1");
    assert_eq!(info["config"]["base_url"], "http://127.0.0.1:9");
    assert!(info["last_run"].is_null());
    assert!(!info.to_string().contains(TOKEN));

    let cleared = call(&e, "platform-save", json!({"clear_token": true})).unwrap();
    assert!(cleared["token_saved"] == false);
    assert!(!super::has_token(&e.secret));
    let info2 = call(&e, "platform-info", json!({})).unwrap();
    assert!(info2["config"]["has_token"] == false);
}

#[test]
fn test_connection_requires_json_header_and_never_echoes_token() {
    let e = env("testconn");
    let (state, _, _, _) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();

    let ok = call(&e, "platform-test", json!({})).unwrap();
    assert!(ok["ok"] == true);
    assert_eq!(ok["challenge_count"], 2);
    assert!(ok["message"].as_str().unwrap().contains("连接成功"));
    assert!(!ok.to_string().contains(TOKEN));

    let auth = format!("Token {TOKEN}");
    let direct = ccb_win_platform::http(
        "GET",
        &format!("{}/api/v1/challenges?per_page=500", server.url()),
        &[("Authorization", auth.as_str())],
        None,
        5000,
    )
    .unwrap();
    assert_eq!(direct.status, 200);
    let body_text = String::from_utf8_lossy(&direct.body);
    assert!(body_text.contains("登录"), "无 JSON 头应落到 CTFd 登录页");
    assert!(!body_text.trim_start().starts_with('{'));

    let wrong = "wrong-token-value-123456";
    let bad = call(&e, "platform-test", json!({"token": wrong})).unwrap();
    assert!(bad["ok"] == false);
    assert!(bad["message"].as_str().unwrap().contains("403"));
    assert!(!bad.to_string().contains(TOKEN));
    assert!(!bad.to_string().contains(wrong));

    let html_server = MockServer::start(MockState::html_only());
    let bad2 = call(
        &e,
        "platform-test",
        json!({"base_url": html_server.url(), "token": TOKEN}),
    )
    .unwrap();
    assert!(bad2["ok"] == false);
    assert!(bad2["message"].as_str().unwrap().contains("不是 JSON"));
    assert!(!bad2.to_string().contains(TOKEN));
}

#[test]
fn sync_archives_challenges_files_and_is_idempotent() {
    let e = env("sync");
    let (state, txt, blob, readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    let total_bytes = (txt.len() + blob.len() + readme.len()) as u64;

    let r = call(&e, "platform-sync", json!({})).unwrap();
    assert!(r["ok"] == true);
    assert_eq!(r["fetched"], 2);
    assert_eq!(r["created"], 2);
    assert_eq!(r["updated"], 0);
    assert_eq!(r["files_downloaded"], 3);
    assert_eq!(r["files_skipped"], 0);
    assert_eq!(r["bytes"], total_bytes);
    assert_eq!(r["solved"], 1);
    assert!(r["errors"].as_array().unwrap().is_empty());
    assert_eq!(r["contest"], "c1");
    assert!(!r.to_string().contains(TOKEN));

    let t1 = find_task(&r, "1");
    assert_eq!(t1["task"], "ctfd-1");
    assert_eq!(t1["title"], "签到 题");
    assert_eq!(t1["category"], "Web");
    assert_eq!(t1["value"], 100);
    assert!(t1["solved"] == false);
    assert_eq!(t1["file_count"], 2);
    assert!(t1["synced_ms"].as_u64().unwrap() > 0);
    let t2 = find_task(&r, "2");
    assert_eq!(t2["task"], "ctfd-2");
    assert_eq!(t2["title"], "Pwn 题");
    assert_eq!(t2["category"], "Pwn");
    assert_eq!(t2["value"], 250);
    assert!(t2["solved"] == true);
    assert_eq!(t2["file_count"], 1);

    let info = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info["counts"]["challenges"], 2);
    assert_eq!(info["counts"]["solved"], 1);
    assert_eq!(info["counts"]["files"], 3);
    assert_eq!(info["counts"]["bytes"], total_bytes);
    assert!(info["last_run"].is_object());
    assert_eq!(info["config"]["last_sync_ms"], r["last_sync_ms"]);
    assert!(!info.to_string().contains(TOKEN));

    let state_text = fs::read_to_string(super::state_path(&e.layout, "c1")).unwrap();
    assert!(!state_text.contains(TOKEN), "同步 state 不得存令牌");
    let state_val: Value = serde_json::from_str(&state_text).unwrap();
    assert_eq!(state_val["schema"], "ccb-platform-state/1");
    assert_eq!(state_val["kind"], "ctfd");
    assert_eq!(state_val["contest"], "c1");
    let s1 = &state_val["tasks"]["1"];
    assert_eq!(s1["task"], "ctfd-1");
    assert_eq!(s1["title"], "签到 题");
    assert_eq!(s1["category"], "Web");
    assert_eq!(s1["value"], 100);
    assert!(s1["solved"] == false);
    assert_eq!(s1["version"], 1);
    assert_eq!(s1["prompt_sha"].as_str().unwrap().len(), 64);
    assert!(s1["prompt_rev"].as_u64().is_some());
    assert!(s1["last_synced_ms"].as_u64().unwrap() > 0);
    assert!(
        s1["source_url"]
            .as_str()
            .unwrap()
            .ends_with("/api/v1/challenges/1")
    );
    let files = s1["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    let f_txt = files.iter().find(|f| f["name"] == "题目.txt").unwrap();
    assert_eq!(f_txt["bytes"], txt.len() as u64);
    assert_eq!(f_txt["sha256"].as_str().unwrap(), super::sha256_hex(&txt));
    assert_eq!(f_txt["source_name"], "题目.txt");
    assert!(f_txt["imported_rev"].as_u64().is_some());
    assert!(f_txt["downloaded_ms"].as_u64().unwrap() > 0);
    assert!(!f_txt["source_sha"].as_str().unwrap().is_empty());
    let f_blob = files.iter().find(|f| f["name"] == "blob.bin").unwrap();
    assert_eq!(f_blob["bytes"], blob.len() as u64);
    assert_eq!(f_blob["sha256"].as_str().unwrap(), super::sha256_hex(&blob));
    let s2 = &state_val["tasks"]["2"];
    assert!(s2["solved"] == true);
    assert!(s2["solved_by_me"] == true);
    assert_eq!(s2["files"][0]["name"], "readme.md");

    // 归档任务材料完整
    {
        let archive = Archive::open(&e.root).unwrap();
        let rows = archive.list().unwrap();
        let find_row = |task: &str| -> PathBuf {
            let row = rows
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["contest"] == "c1" && row["id"] == task)
                .unwrap();
            e.root.join(row["path"].as_str().unwrap())
        };
        let d1 = find_row("ctfd-1");
        let b1 = archive.verify("c1", "ctfd-1").unwrap();
        assert_eq!(b1.records.len(), 3);
        let prompt_rec = b1
            .records
            .iter()
            .find(|rec| rec.filename == "ctfd-1-prompt.md")
            .unwrap();
        assert_eq!(prompt_rec.sha256, s1["prompt_sha"].as_str().unwrap());
        assert_eq!(prompt_rec.source, Source::Attachment);
        let prompt_text = fs::read_to_string(d1.join(prompt_rec.path())).unwrap();
        assert!(prompt_text.contains("签到 题"));
        assert!(prompt_text.contains("<p>你好，世界 &amp; hello</p>"));
        assert!(prompt_text.contains("看源码"));
        assert!(prompt_text.contains("http://example.test:8080"));
        assert!(!prompt_text.contains(TOKEN));
        let rec_txt = b1
            .records
            .iter()
            .find(|rec| rec.filename == "题目.txt")
            .unwrap();
        assert_eq!(fs::read(d1.join(rec_txt.path())).unwrap(), txt);
        let rec_blob = b1
            .records
            .iter()
            .find(|rec| rec.filename == "blob.bin")
            .unwrap();
        assert_eq!(fs::read(d1.join(rec_blob.path())).unwrap(), blob);
        let d2 = find_row("ctfd-2");
        let b2 = archive.verify("c1", "ctfd-2").unwrap();
        assert_eq!(b2.records.len(), 2);
        let rec_readme = b2
            .records
            .iter()
            .find(|rec| rec.filename == "readme.md")
            .unwrap();
        assert_eq!(fs::read(d2.join(rec_readme.path())).unwrap(), readme);
        assert!(d1.is_dir());
    }

    // 磁盘留档：challenge.json / README.md / files
    let c1_dir = super::archive_dir(&e.layout, "c1").join("1");
    let ch_json_text = fs::read_to_string(c1_dir.join("challenge.json")).unwrap();
    assert!(!ch_json_text.contains(TOKEN));
    let ch_json: Value = serde_json::from_str(&ch_json_text).unwrap();
    assert_eq!(ch_json["schema"], "ccb-platform-challenge/1");
    assert_eq!(ch_json["external_id"], "1");
    assert_eq!(ch_json["task"], "ctfd-1");
    assert_eq!(ch_json["title"], "签到 题");
    assert!(
        ch_json["description_html"]
            .as_str()
            .unwrap()
            .contains("<script>alert(1)</script>")
    );
    let desc_text = ch_json["description_text"].as_str().unwrap();
    assert!(desc_text.contains("你好，世界 & hello"));
    assert!(desc_text.contains("第二行"));
    assert!(!desc_text.contains("<p>"));
    assert_eq!(ch_json["connection_info"], "http://example.test:8080");
    assert_eq!(ch_json["hints"][0]["content"], "看源码");
    assert_eq!(ch_json["tags"][0], "入门");
    assert!(ch_json["raw"]["description"].is_string());
    let jf = ch_json["files"].as_array().unwrap();
    assert_eq!(jf.len(), 2);
    let jf_blob = jf.iter().find(|f| f["name"] == "blob.bin").unwrap();
    assert_eq!(
        jf_blob["sha256"].as_str().unwrap(),
        super::sha256_hex(&blob)
    );
    assert_eq!(jf_blob["bytes"], blob.len() as u64);

    let readme_text = fs::read_to_string(c1_dir.join("README.md")).unwrap();
    assert!(!readme_text.contains(TOKEN));
    assert!(readme_text.contains("签到 题"));
    assert!(readme_text.contains("题目描述（原始 HTML）"));
    assert!(readme_text.contains("来源 URL"));
    assert!(readme_text.contains("看源码"));
    assert!(readme_text.contains(&super::sha256_hex(&txt)));
    assert!(readme_text.contains(&format!("{} 字节", blob.len())));
    assert_eq!(
        fs::read(c1_dir.join("files").join("题目.txt")).unwrap(),
        txt
    );
    assert_eq!(
        fs::read(c1_dir.join("files").join("blob.bin")).unwrap(),
        blob
    );
    assert!(c1_dir.join("files").join("blob.bin").is_file());

    // 二次同步：附件与题面未变，不重复下载/import
    let r2 = call(&e, "platform-sync", json!({})).unwrap();
    assert!(r2["ok"] == true);
    assert_eq!(r2["fetched"], 2);
    assert_eq!(r2["created"], 0);
    assert_eq!(r2["updated"], 0);
    assert_eq!(r2["files_downloaded"], 0);
    assert_eq!(r2["files_skipped"], 3);
    assert_eq!(r2["bytes"], 0);
    assert_eq!(r2["files_imported"], 0);
    assert!(r2["errors"].as_array().unwrap().is_empty());
    assert_eq!(r2["solved"], 1);
    {
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }

    // 平台标记已解出：轻拉取 detail 后发现 solved 变化，但附件不重复下载
    server.set_solved_by_me("1", true);
    let r3 = call(&e, "platform-sync", json!({})).unwrap();
    assert_eq!(r3["updated"], 1);
    assert_eq!(r3["files_downloaded"], 0);
    assert_eq!(r3["files_skipped"], 3);
    assert_eq!(r3["solved"], 2);
    assert!(find_task(&r3, "1")["solved"] == true);
    {
        let state_val = store::read_json(&super::state_path(&e.layout, "c1")).unwrap();
        assert!(state_val["tasks"]["1"]["solved"] == true);
        assert!(state_val["tasks"]["1"]["solved_by_me"] == true);
        assert!(state_val["tasks"]["1"]["solved_ms"].as_u64().is_some());
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
    }

    // force:true 强制重下附件，但相同 sha 不重复 import
    let r4 = call(&e, "platform-sync", json!({"force": true})).unwrap();
    assert_eq!(r4["created"], 0);
    assert_eq!(r4["updated"], 0);
    assert_eq!(r4["files_downloaded"], 3);
    assert_eq!(r4["files_skipped"], 0);
    assert_eq!(r4["files_imported"], 0);
    assert_eq!(r4["bytes"], total_bytes);
    assert!(r4["errors"].as_array().unwrap().is_empty());
    {
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }

    // 题面内容变化：追加新版本题面 markdown 并推进 version，不重复下载附件
    server.with_state(|st| {
        st.challenges.get_mut("1").unwrap().description = "<p>新版题面</p>".into();
    });
    let r5 = call(&e, "platform-sync", json!({})).unwrap();
    assert_eq!(r5["created"], 0);
    assert_eq!(r5["updated"], 1);
    assert_eq!(r5["files_downloaded"], 0);
    assert_eq!(r5["files_skipped"], 3);
    assert_eq!(r5["files_imported"], 0);
    assert!(r5["errors"].as_array().unwrap().is_empty());
    let t1_new = find_task(&r5, "1");
    assert_eq!(t1_new["version"], 2);
    let state_new = store::read_json(&super::state_path(&e.layout, "c1")).unwrap();
    let new_prompt_sha = state_new["tasks"]["1"]["prompt_sha"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_prompt_sha, s1["prompt_sha"].as_str().unwrap());
    assert!(
        state_new["tasks"]["1"]["prompt_rev"].as_u64().unwrap() > 3,
        "新版本题面应追加新的归档修订"
    );
    {
        let archive = Archive::open(&e.root).unwrap();
        let bundle = archive.verify("c1", "ctfd-1").unwrap();
        assert_eq!(bundle.records.len(), 4);
        assert!(
            bundle
                .records
                .iter()
                .any(|rec| { rec.filename == "ctfd-1-prompt.md" && rec.sha256 == new_prompt_sha })
        );
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }
    let readme_new = fs::read_to_string(
        super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("README.md"),
    )
    .unwrap();
    assert!(readme_new.contains("新版题面"));
    assert!(!readme_new.contains(TOKEN));
}

#[test]
fn refresh_updates_state_only_and_include_files_false_is_lightweight() {
    let e = env("refresh");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    let first = call(&e, "platform-sync", json!({})).unwrap();
    assert_eq!(first["solved"], 1);
    {
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }
    let readme_before = fs::read_to_string(
        super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("README.md"),
    )
    .unwrap();
    assert!(readme_before.contains("签到 题"));

    server.with_state(|st| {
        let c1 = st.challenges.get_mut("1").unwrap();
        c1.name = "改名题".into();
        c1.value = 150;
        c1.solved_by_me = Some(true);
        let c2 = st.challenges.get_mut("2").unwrap();
        c2.in_solves = false;
        c2.solved_by_me = Some(false);
    });

    let rr = call(&e, "platform-refresh", json!({})).unwrap();
    assert!(rr["ok"] == true);
    assert_eq!(rr["fetched"], 2);
    assert_eq!(rr["solved"], 1);
    assert_eq!(rr["changed"], 2);
    assert!(rr["at_ms"].as_u64().unwrap() > 0);
    assert!(!rr.to_string().contains(TOKEN));
    let rows = rr["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let row1 = rows.iter().find(|row| row["external_id"] == "1").unwrap();
    assert_eq!(row1["task"], "ctfd-1");
    assert_eq!(row1["title"], "改名题");
    assert_eq!(row1["value"], 150);
    assert!(row1["solved"] == true);
    let row2 = rows.iter().find(|row| row["external_id"] == "2").unwrap();
    assert_eq!(row2["task"], "ctfd-2");
    assert_eq!(row2["title"], "Pwn 题");
    assert_eq!(row2["value"], 250);
    assert!(row2["solved"] == false);

    let state_text = fs::read_to_string(super::state_path(&e.layout, "c1")).unwrap();
    assert!(!state_text.contains(TOKEN));
    let state_val: Value = serde_json::from_str(&state_text).unwrap();
    assert_eq!(state_val["tasks"]["1"]["title"], "改名题");
    assert_eq!(state_val["tasks"]["1"]["value"], 150);
    assert!(state_val["tasks"]["1"]["solved"] == true);
    assert!(state_val["tasks"]["1"]["last_poll_ms"].as_u64().unwrap() > 0);
    assert!(state_val["tasks"]["2"]["solved"] == false);

    // 轻量刷新不得改动任务档案与归档留档
    {
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }
    let readme_after = fs::read_to_string(
        super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("README.md"),
    )
    .unwrap();
    assert_eq!(readme_after, readme_before);
    assert!(!readme_after.contains("改名题"));

    // include_files:false 的 platform-sync 只做轻量刷新，不下载附件、不改档案
    let lazy = call(&e, "platform-sync", json!({"include_files": false})).unwrap();
    assert!(lazy["ok"] == true);
    assert_eq!(lazy["fetched"], 2);
    assert_eq!(lazy["created"], 0);
    assert_eq!(lazy["updated"], 0);
    assert_eq!(lazy["files_downloaded"], 0);
    assert_eq!(lazy["files_skipped"], 3);
    assert_eq!(lazy["bytes"], 0);
    assert!(lazy["errors"].as_array().unwrap().is_empty());
    assert_eq!(lazy["solved"], 1);
    assert_eq!(find_task(&lazy, "1")["title"], "改名题");
    assert!(find_task(&lazy, "1")["solved"] == true);
    assert!(find_task(&lazy, "2")["solved"] == false);
    {
        let archive = Archive::open(&e.root).unwrap();
        assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
        assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    }
    let readme_lazy = fs::read_to_string(
        super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("README.md"),
    )
    .unwrap();
    assert_eq!(readme_lazy, readme_before);
}

#[test]
fn sync_skips_oversize_attachment_and_keeps_other_files() {
    let e = env("limit");
    let mut state = MockState::new(TOKEN);
    let mut c = MockChallenge::new("1", "限流题", "misc", 10);
    c.files = vec!["/files/1/a.txt".into(), "/files/1/big.bin".into()];
    state.add_challenge(
        c,
        vec![
            ("/files/1/a.txt", b"12345".to_vec()),
            ("/files/1/big.bin", vec![b'z'; 200]),
        ],
    );
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    let h = host(&e);
    let r = super::sync_at(
        &h,
        &json!({}),
        super::Limits {
            file_max: 50,
            total_max: 1000,
        },
    )
    .unwrap();
    assert!(r["ok"] == true);
    assert_eq!(r["created"], 1);
    assert_eq!(r["files_downloaded"], 1);
    assert_eq!(r["files_skipped"], 1);
    assert_eq!(r["bytes"], 5);
    let errs = r["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1);
    let err_text = errs[0]["error"].as_str().unwrap();
    assert!(err_text.contains("上限"));
    assert!(!r.to_string().contains(TOKEN));
    let state_val = store::read_json(&super::state_path(&e.layout, "c1")).unwrap();
    assert_eq!(
        state_val["tasks"]["1"]["files"].as_array().unwrap().len(),
        1
    );
    assert_eq!(state_val["tasks"]["1"]["files"][0]["name"], "a.txt");
    {
        let archive = Archive::open(&e.root).unwrap();
        let bundle = archive.verify("c1", "ctfd-1").unwrap();
        assert_eq!(bundle.records.len(), 2);
        assert!(bundle.records.iter().any(|rec| rec.filename == "a.txt"));
        assert!(!bundle.records.iter().any(|rec| rec.filename == "big.bin"));
    }
    assert!(
        !super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("files")
            .join("big.bin")
            .exists(),
        "超限文件不得留下半成品"
    );
}

#[test]
fn sync_handles_bad_attachments_total_limit_and_traversal() {
    let e = env("badfiles");
    let mut state = MockState::new(TOKEN);
    let mut c = MockChallenge::new("1", "坏附件题", "misc", 10);
    c.files = vec![
        "/files/1/a.txt".into(),
        "/files/1/b.txt".into(),
        "/files/1/missing.bin".into(),
        "/files/1/%2e%2e%2fevil.txt".into(),
    ];
    state.add_challenge(
        c,
        vec![
            ("/files/1/a.txt", b"12345".to_vec()),
            ("/files/1/b.txt", vec![b'b'; 40]),
        ],
    );
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    let h = host(&e);
    let r = super::sync_at(
        &h,
        &json!({}),
        super::Limits {
            file_max: 1000,
            total_max: 30,
        },
    )
    .unwrap();
    assert!(r["ok"] == true);
    assert!(r["partial"] == true);
    assert_eq!(r["files_downloaded"], 1, "errors={}", r["errors"]);
    assert_eq!(r["files_skipped"], 3);
    assert_eq!(r["bytes"], 5);
    assert!(!r.to_string().contains(TOKEN));
    let errs = r["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 3);
    let joined = errs
        .iter()
        .map(|e| e["error"].as_str().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(joined.contains("总量超过"), "总量上限错误缺失");
    assert!(joined.contains("HTTP 404"), "坏附件响应错误缺失");
    assert!(joined.contains("目录穿越"), "路径穿越错误缺失");
    {
        let archive = Archive::open(&e.root).unwrap();
        let bundle = archive.verify("c1", "ctfd-1").unwrap();
        assert_eq!(bundle.records.len(), 2);
        assert!(bundle.records.iter().any(|rec| rec.filename == "a.txt"));
        assert!(!bundle.records.iter().any(|rec| rec.filename == "b.txt"));
    }
    let files_dir = super::archive_dir(&e.layout, "c1").join("1").join("files");
    assert!(files_dir.join("a.txt").is_file());
    assert!(!files_dir.join("b.txt").exists());
    assert!(!files_dir.join("missing.bin").exists());
    assert!(!files_dir.join("evil.txt").exists());
    assert!(
        !super::archive_dir(&e.layout, "c1")
            .join("evil.txt")
            .exists()
    );
    assert!(
        !super::archive_dir(&e.layout, "c1")
            .join("1")
            .join("evil.txt")
            .exists()
    );
}

#[test]
fn sync_reports_detail_failure_and_continues() {
    let e = env("detailfail");
    let mut state = MockState::new(TOKEN);
    let mut c1 = MockChallenge::new("1", "正常题", "misc", 10);
    c1.description = "ok".into();
    state.add_challenge(c1, vec![]);
    let c2 = MockChallenge::new("2", "坏题", "misc", 20);
    state.add_challenge(c2, vec![]);
    state.fail_detail.insert("2".into());
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    let r = call(&e, "platform-sync", json!({})).unwrap();
    assert!(r["ok"] == true);
    assert!(r["partial"] == true);
    assert_eq!(r["fetched"], 2);
    assert_eq!(r["created"], 1);
    let errs = r["errors"].as_array().unwrap();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0]["id"], "2");
    assert!(errs[0]["error"].as_str().unwrap().contains("不是 JSON"));
    assert!(!r.to_string().contains(TOKEN));
    let tasks = r["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["task"], "ctfd-1");
}

#[test]
fn swarm_env_injection_preserves_unknown_keys_and_clears() {
    let e = env("swarmenv");
    let ext_dir = e.layout.install_root().join("01-Swarm").join("extension");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(
        ext_dir.join(".env.example"),
        "# 蜂群示例\nOPENAI_API_KEY=sk-example\nCTFD_URL=https://old.example.test\nUNKNOWN_EXAMPLE=keep\n",
    )
    .unwrap();
    let env_path = ext_dir.join(".env");
    assert!(!env_path.exists());

    let saved = call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": "http://127.0.0.1:9", "token": TOKEN, "contest": "c1"}),
    )
    .unwrap();
    assert!(saved["ok"] == true);
    assert!(saved["swarm_env_updated"] == true);
    assert!(
        saved["swarm_env_path"]
            .as_str()
            .unwrap()
            .ends_with("01-Swarm\\extension\\.env")
            || saved["swarm_env_path"]
                .as_str()
                .unwrap()
                .ends_with("01-Swarm/extension/.env")
    );
    assert!(!saved.to_string().contains(TOKEN), "保存返回不得打印令牌");
    let env_text = fs::read_to_string(&env_path).unwrap();
    assert!(env_text.contains("# 蜂群示例"));
    assert!(env_text.contains("OPENAI_API_KEY=sk-example"));
    assert!(env_text.contains("UNKNOWN_EXAMPLE=keep"));
    assert!(env_text.contains("CTFD_URL=http://127.0.0.1:9"));
    assert!(env_text.contains(&format!("CTFD_TOKEN={TOKEN}")));

    // 已有 .env：保留未知键/注释/行尾风格并覆盖平台凭据
    fs::write(
        &env_path,
        "# 自写注释\r\nCUSTOM_KEY=custom-value\r\nCTFD_URL=http://old.invalid\r\nCTFD_TOKEN=old-token-value-123456\r\nOTHER=1\r\n",
    )
    .unwrap();
    let saved2 = call(
        &e,
        "platform-save",
        json!({"base_url": "http://127.0.0.1:10", "token": TOKEN}),
    )
    .unwrap();
    assert!(saved2["swarm_env_updated"] == true);
    assert!(!saved2.to_string().contains(TOKEN));
    let env_text2 = fs::read_to_string(&env_path).unwrap();
    assert!(env_text2.contains("# 自写注释\r\n"));
    assert!(env_text2.contains("CUSTOM_KEY=custom-value"));
    assert!(env_text2.contains("OTHER=1"));
    assert!(env_text2.contains("CTFD_URL=http://127.0.0.1:10"));
    assert!(env_text2.contains(&format!("CTFD_TOKEN={TOKEN}")));
    assert!(!env_text2.contains("old.invalid"));
    assert!(!env_text2.contains("old-token-value-123456"));

    let saved3 = call(&e, "platform-save", json!({})).unwrap();
    assert!(saved3["swarm_env_updated"] == false);
    let applied = call(&e, "platform-apply-swarm", json!({})).unwrap();
    assert!(applied["ok"] == true);
    assert!(applied["swarm_env_updated"] == false);
    assert!(!applied.to_string().contains(TOKEN));

    let cleared = call(&e, "platform-clear-swarm", json!({})).unwrap();
    assert!(cleared["ok"] == true);
    assert!(cleared["swarm_env_updated"] == true);
    let removed = cleared["removed"].as_array().unwrap();
    assert!(removed.iter().any(|v| v == "CTFD_URL"));
    assert!(removed.iter().any(|v| v == "CTFD_TOKEN"));
    assert!(!cleared.to_string().contains(TOKEN));
    let env_text3 = fs::read_to_string(&env_path).unwrap();
    assert!(!env_text3.contains("CTFD_URL"));
    assert!(!env_text3.contains("CTFD_TOKEN"));
    assert!(env_text3.contains("# 自写注释"));
    assert!(env_text3.contains("CUSTOM_KEY=custom-value"));
    assert!(env_text3.contains("OTHER=1"));

    let applied2 = call(&e, "platform-apply-swarm", json!({})).unwrap();
    assert!(applied2["ok"] == true);
    assert!(applied2["swarm_env_updated"] == true);
    assert!(!applied2.to_string().contains(TOKEN));
    let env_text4 = fs::read_to_string(&env_path).unwrap();
    assert!(env_text4.contains("CTFD_URL=http://127.0.0.1:10"));
    assert!(env_text4.contains(&format!("CTFD_TOKEN={TOKEN}")));
    assert!(env_text4.contains("CUSTOM_KEY=custom-value"));
}

#[test]
fn chunqiu_save_is_placeholder_only() {
    let e = env("chunqiu");
    let saved = call(
        &e,
        "platform-save",
        json!({"kind": "chunqiu", "base_url": "https://match.ichunqiu.com/index?k=abc123", "token": "login:match_TEST_token_123456", "contest": "cq", "apply_swarm": true}),
    )
    .unwrap();
    let cq_token = "login:match_TEST_token_123456";
    assert!(saved["ok"] == true);
    assert!(saved["supported"] == false);
    assert!(saved["unverified"] == true);
    assert!(saved["message"].as_str().unwrap().contains("春秋"));
    assert!(saved["message"].as_str().unwrap().contains("待实机验证"));
    assert!(saved["token_saved"] == true);
    assert!(!saved.to_string().contains(cq_token));
    let cfg_text = fs::read_to_string(super::config_path(&e.layout)).unwrap();
    assert!(!cfg_text.contains(cq_token));
    let cfg_val: Value = serde_json::from_str(&cfg_text).unwrap();
    assert_eq!(cfg_val["kind"], "chunqiu");
    assert_eq!(cfg_val["base_url"], "https://match.ichunqiu.com");
    assert!(cfg_val.get("token").is_none());
    assert!(!super::has_token(&e.secret));
    assert!(!super::swarm_env_path(&e.layout).exists());

    let info = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info["config"]["kind"], "chunqiu");
    assert!(info["config"]["has_token"] == false);
    assert_eq!(info["config"]["base_url"], "https://match.ichunqiu.com");
    assert!(info["tasks"].as_array().unwrap().is_empty());
    let binfo = call(&e, "platform-info", json!({"contest": "cq"})).unwrap();
    assert_eq!(binfo["config"]["kind"], "chunqiu");
    assert_eq!(binfo["config"]["token_saved"], true);
    assert_eq!(binfo["config"]["unverified"], true);
    assert!(!binfo.to_string().contains(cq_token));

    let check = call(&e, "platform-check", json!({"contest": "cq"})).unwrap();
    assert_eq!(check["status"], "unverified");
    assert_eq!(check["ok"], false);
    assert_eq!(check["gate"]["status"], "unverified");

    let sync_err = call(&e, "platform-sync", json!({}))
        .unwrap_err()
        .to_string();
    assert!(sync_err.contains("春秋"));
    assert!(sync_err.contains("尚未实机验证"));
    let test_res = call(&e, "platform-test", json!({"kind": "chunqiu"})).unwrap();
    assert!(test_res["ok"] == false);
    assert!(test_res["message"].as_str().unwrap().contains("春秋"));
}

#[test]
fn dispatch_btfly_requires_handoff_config_and_dispatches_all() {
    let e = env("dispatch");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({"kind": "ctfd", "base_url": server.url(), "token": TOKEN, "contest": "c1", "apply_swarm": false}),
    )
    .unwrap();
    call(&e, "platform-sync", json!({})).unwrap();

    let no_cfg = call(
        &e,
        "platform-dispatch-btfly",
        json!({"contest": "c1", "task": "ctfd-1"}),
    )
    .unwrap_err()
    .to_string();
    assert!(no_cfg.contains("交接"), "未配置交接应提示去交接配置");
    assert!(no_cfg.contains("比赛工具"), "未配置交接应给出入口提示");

    let bridge = TempDir::new("bridge");
    let bridge_str = bridge.0.to_string_lossy().to_string();
    {
        let archive = Archive::open(&e.root).unwrap();
        archive.require_workspace(&e.workspace_id).unwrap();
        archive
            .handoff_config("c1", &bridge_str, &server.url(), "false", "cfg-1", 0)
            .unwrap();
    }

    let res = call(
        &e,
        "platform-dispatch-btfly",
        json!({"contest": "c1", "all": true, "reason": "manual"}),
    )
    .unwrap();
    assert!(res["ok"] == true);
    assert_eq!(res["dispatched"], 2);
    assert!(res["errors"].as_array().unwrap().is_empty());
    let rows = res["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert!(row["ok"] == true);
        assert_eq!(row["handoff_id"], "h0001");
        assert!(row["state"] == "dispatched");
        assert!(row["already_dispatched"] == false);
        let dir = Path::new(row["dir"].as_str().unwrap());
        assert!(dir.join("READY").is_file(), "交接投递目录缺少 READY");
        assert!(dir.join("handoff.json").is_file());
        assert!(dir.join("prompt.md").is_file());
        let task = row["task"].as_str().unwrap();
        let outbox = row["outbox"].as_str().unwrap();
        assert!(
            outbox.ends_with(&format!("outbox/c1-{task}-h0001.json"))
                || outbox.ends_with(&format!("outbox\\c1-{task}-h0001.json"))
        );
    }
    assert!(bridge.0.join("outbox").is_dir());

    // 重复派发不新建交接单、不重复投递
    let again = call(
        &e,
        "platform-dispatch-btfly",
        json!({"contest": "c1", "all": true}),
    )
    .unwrap();
    assert!(again["ok"] == true);
    assert_eq!(again["dispatched"], 0);
    for row in again["results"].as_array().unwrap() {
        assert!(row["already_dispatched"] == true);
        assert_eq!(row["handoff_id"], "h0001");
    }

    // external_id 目标解析
    let by_ext = call(
        &e,
        "platform-dispatch-btfly",
        json!({"contest": "c1", "external_id": 2}),
    )
    .unwrap();
    assert!(by_ext["ok"] == true);
    let row = &by_ext["results"][0];
    assert_eq!(row["task"], "ctfd-2");
    assert_eq!(row["handoff_id"], "h0001");
    assert!(row["already_dispatched"] == true);

    // 无任务/错误参数
    assert!(call(&e, "platform-dispatch-btfly", json!({"contest": "c1"})).is_err());
    assert!(
        call(
            &e,
            "platform-dispatch-btfly",
            json!({"contest": "c1", "all": true, "task": "ctfd-1"})
        )
        .is_err()
    );

    {
        let archive = Archive::open(&e.root).unwrap();
        let view = archive.handoff_view("c1", "ctfd-1").unwrap();
        let last = view["handoffs"].as_array().unwrap().last().unwrap();
        assert_eq!(last["state"], "dispatched");
        assert_eq!(last["id"], "h0001");
    }
}

// ---------------------------------------------------------------------------
// 自动值守自动拉新题（auto_sync + auto_tick）
// ---------------------------------------------------------------------------

#[test]
fn auto_sync_automation_ingests_new_challenges_and_files() {
    let e = env("autoingest");
    let (state, txt, blob, readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();
    assert!(super::auto_sync_enabled(&e.layout));

    // 首次 auto_tick：与本机 state 对照发现 2 道新题 -> 自动完整同步入档
    let tick = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick["ok"], true);

    let info = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info["counts"]["challenges"], 2);
    assert_eq!(info["counts"]["solved"], 1);
    assert_eq!(info["counts"]["files"], 3);
    assert_eq!(
        info["counts"]["bytes"],
        (txt.len() + blob.len() + readme.len()) as u64
    );
    let last_sync_ms = info["config"]["last_sync_ms"].as_u64().unwrap();
    assert!(last_sync_ms > 0, "自动拉新题成功后必须写入 last_sync_ms");
    assert_eq!(info["config"]["auto_ingest"]["ok"], true);
    assert_eq!(info["config"]["auto_ingest"]["created"], 2);
    assert_eq!(info["config"]["auto_ingest"]["files_downloaded"], 3);
    assert_eq!(info["config"]["auto_ingest"]["error"], Value::Null);
    assert_eq!(info["config"]["auto_ingest"]["consecutive_failures"], 0);
    assert!(!info.to_string().contains(TOKEN));

    let state_val = store::read_json(&super::state_path(&e.layout, "c1")).unwrap();
    assert!(state_val["tasks"]["1"].is_object());
    assert!(state_val["tasks"]["2"].is_object());
    assert!(state_val["tasks"]["1"]["last_synced_ms"].as_u64().unwrap() > 0);
    let archive = Archive::open(&e.root).unwrap();
    assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
    assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
    let c1_files = super::archive_dir(&e.layout, "c1").join("1").join("files");
    assert_eq!(fs::read(c1_files.join("题目.txt")).unwrap(), txt);
    assert_eq!(fs::read(c1_files.join("blob.bin")).unwrap(), blob);
    let c2_files = super::archive_dir(&e.layout, "c1").join("2").join("files");
    assert_eq!(fs::read(c2_files.join("readme.md")).unwrap(), readme);

    let harness_state =
        store::read_json(&store::harness_dir(&e.layout).join("state.json")).unwrap();
    let refresh = &harness_state["last_platform_refresh"];
    assert_eq!(refresh["ok"], true);
    assert_eq!(refresh["new"], 2);
    assert_eq!(refresh["needs_sync"], true);
    assert_eq!(refresh["auto_ingest"]["ok"], true);
    assert_eq!(refresh["auto_ingest"]["skipped"], false);
    assert_eq!(refresh["auto_ingest"]["created"], 2);
}

#[test]
fn auto_sync_automation_skips_resync_when_no_new_challenges() {
    let e = env("autoingest2");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();
    call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    let info1 = call(&e, "platform-info", json!({})).unwrap();
    let first_attempt = info1["config"]["auto_ingest"]["last_attempt_ms"]
        .as_u64()
        .unwrap();
    let first_sync = info1["config"]["last_sync_ms"].as_u64().unwrap();
    assert!(first_sync > 0);
    assert_eq!(info1["config"]["auto_ingest"]["files_imported"], 3);

    // 第二轮：平台无新题 -> needs_sync=false，不再触发完整同步
    let second = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(second["ok"], true);
    let info2 = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(
        info2["config"]["auto_ingest"]["last_attempt_ms"],
        first_attempt
    );
    assert_eq!(info2["config"]["last_sync_ms"], first_sync);
    assert_eq!(info2["config"]["auto_ingest"]["created"], 2);
    assert_eq!(info2["config"]["auto_ingest"]["files_downloaded"], 3);
    let harness_state =
        store::read_json(&store::harness_dir(&e.layout).join("state.json")).unwrap();
    let refresh = &harness_state["last_platform_refresh"];
    assert_eq!(refresh["new"], 0);
    assert_eq!(refresh["needs_sync"], false);
    assert!(
        refresh.get("auto_ingest").is_none(),
        "无新题时不得触发自动同步"
    );
    let archive = Archive::open(&e.root).unwrap();
    assert_eq!(archive.verify("c1", "ctfd-1").unwrap().records.len(), 3);
    assert_eq!(archive.verify("c1", "ctfd-2").unwrap().records.len(), 2);
}

#[test]
fn auto_sync_automation_rate_limits_and_ingests_later_new_challenge() {
    let e = env("autoingest3");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();
    call(&e, "harness-auto-tick", json!({"force": true})).unwrap();

    // 平台新增第 3 题（带附件）
    server.with_state(|st| {
        let mut c3 = MockChallenge::new("3", "新题", "Crypto", 300);
        c3.description = "<p>新题描述</p>".into();
        c3.files = vec!["/files/3/new.txt".into()];
        st.add_challenge(c3, vec![("/files/3/new.txt", b"new file body".to_vec())]);
    });
    let cfg_path = super::config_path(&e.layout);
    // 限频窗口内（把上次尝试时间设为刚刚）
    let mut cfg_val = store::read_json(&cfg_path).unwrap();
    cfg_val["auto_ingest"]["last_attempt_ms"] = json!(store::now_ms());
    store::write_json(&cfg_path, &cfg_val).unwrap();

    let limited = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(limited["ok"], true);
    let info = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info["counts"]["challenges"], 2, "限频窗口内不得拉新题");
    assert_eq!(info["config"]["auto_ingest"]["created"], 2);
    let harness_state =
        store::read_json(&store::harness_dir(&e.layout).join("state.json")).unwrap();
    let refresh = &harness_state["last_platform_refresh"];
    assert_eq!(refresh["new"], 1);
    assert_eq!(refresh["needs_sync"], true);
    assert_eq!(refresh["auto_ingest"]["skipped"], "interval");
    assert!(refresh["auto_ingest"]["retry_after_ms"].as_u64().unwrap() > 0);

    // 限频窗口已过（回拨 last_attempt_ms）：下一轮 auto_tick 自动拉新题 3 与附件
    let mut cfg_val = store::read_json(&cfg_path).unwrap();
    cfg_val["auto_ingest"]["last_attempt_ms"] = json!(0);
    store::write_json(&cfg_path, &cfg_val).unwrap();
    let tick = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick["ok"], true);
    let info2 = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info2["counts"]["challenges"], 3);
    assert_eq!(info2["counts"]["files"], 4);
    assert_eq!(info2["config"]["auto_ingest"]["ok"], true);
    assert_eq!(info2["config"]["auto_ingest"]["created"], 1);
    assert_eq!(info2["config"]["auto_ingest"]["files_downloaded"], 1);
    assert!(
        info2["config"]["last_sync_ms"].as_u64().unwrap()
            >= info["config"]["last_sync_ms"].as_u64().unwrap()
    );
    let archive = Archive::open(&e.root).unwrap();
    let bundle = archive.verify("c1", "ctfd-3").unwrap();
    assert_eq!(bundle.records.len(), 2);
    assert!(bundle.records.iter().any(|rec| rec.filename == "new.txt"));
    assert_eq!(
        fs::read(
            super::archive_dir(&e.layout, "c1")
                .join("3")
                .join("files")
                .join("new.txt")
        )
        .unwrap(),
        b"new file body"
    );
    let state_val = store::read_json(&super::state_path(&e.layout, "c1")).unwrap();
    assert_eq!(state_val["tasks"]["3"]["files"][0]["name"], "new.txt");
    assert_eq!(
        state_val["tasks"]["1"]["files"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        state_val["tasks"]["2"]["files"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn automation_auto_ingest_records_failure_and_respects_interval() {
    let e = env("autoingestfail");
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": "http://127.0.0.1:9",
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();
    // 清除令牌后自动拉题必然失败：错误必须落盘并暴露到 last_error，而不是静默
    call(&e, "platform-save", json!({"clear_token": true})).unwrap();
    let h = host(&e);
    let err = super::auto_ingest(&h).unwrap_err().to_string();
    assert!(err.contains("令牌"), "err={err}");
    let cfg = store::read_json(&super::config_path(&e.layout)).unwrap();
    assert_eq!(cfg["auto_ingest"]["ok"], false);
    assert_eq!(cfg["auto_ingest"]["running"], false);
    assert!(
        cfg["auto_ingest"]["error"]
            .as_str()
            .unwrap()
            .contains("令牌")
    );
    assert_eq!(cfg["auto_ingest"]["consecutive_failures"], 1);
    assert!(cfg["last_error"].as_str().unwrap().contains("令牌"));
    assert_eq!(cfg["last_sync_ms"], 0, "失败不得推进 last_sync_ms");

    // 限频窗口内不重复尝试
    let skipped = super::auto_ingest(&h).unwrap();
    assert_eq!(skipped["skipped"], "interval");
    assert!(skipped["retry_after_ms"].as_u64().unwrap() > 0);
    let cfg2 = store::read_json(&super::config_path(&e.layout)).unwrap();
    assert_eq!(cfg2["auto_ingest"]["consecutive_failures"], 1);
    assert_eq!(cfg2["last_sync_ms"], 0);
}

#[test]
fn automation_auto_ingest_decision_helpers() {
    assert!(super::needs_auto_ingest(1, 2, 1000));
    assert!(
        super::needs_auto_ingest(0, 2, 0),
        "从未完整同步（last_sync_ms=0）且有可见题时必须触发"
    );
    assert!(!super::needs_auto_ingest(0, 2, 1000));
    assert!(!super::needs_auto_ingest(0, 0, 0), "平台无可见题时不触发");
    assert_eq!(super::auto_ingest_wait_ms(10_000, 0, 60_000), 0);
    assert_eq!(super::auto_ingest_wait_ms(10_000, 10_000, 60_000), 60_000);
    assert_eq!(super::auto_ingest_wait_ms(40_000, 10_000, 60_000), 30_000);
    assert_eq!(super::auto_ingest_wait_ms(70_000, 10_000, 60_000), 0);
    assert_eq!(
        super::auto_ingest_wait_ms(5_000, 10_000, 60_000),
        60_000,
        "时钟回拨按刚开始等待处理"
    );
}

#[test]
fn automation_status_reports_platform_ready_after_auto_ingest() {
    let e = env("autostatus");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();
    let tick = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick["ok"], true);

    let status = call(&e, "automation-status", json!({})).unwrap();
    assert_eq!(status["ok"], true);
    assert!(status["last_auto_tick_ms"].as_u64().unwrap() > 0);
    let rules = status["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    let platform = rules
        .iter()
        .find(|r| r["id"] == "platform_auto_sync")
        .unwrap();
    assert_eq!(platform["enabled"], true);
    assert_eq!(platform["ready"], true);
    assert_eq!(platform["state"], "ok", "status={status}");
    assert!(platform["last_sync_ms"].as_u64().unwrap() > 0);
    assert!(
        platform["detail"]
            .as_str()
            .unwrap()
            .contains("自动拉题已生效")
    );
    assert!(platform["last_ms"].as_u64().unwrap() > 0);
    let handoff = rules
        .iter()
        .find(|r| r["id"] == "auto_handoff_btfly")
        .unwrap();
    // 第 9 条：全局自动交接默认开启；赛事未配置交接时规则为未就绪（blocked），不再显示“已关闭”。
    assert_eq!(handoff["enabled"], true);
    assert_eq!(handoff["state"], "blocked");
    assert!(
        handoff["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("未配置交接目录")
    );
    assert!(!status.to_string().contains(TOKEN), "状态不得泄露令牌");
    assert!(!status.to_string().contains("ctfd-local-test-token"));
}

#[test]
fn batch32_binding_gate_auto_blood_tick_and_backoff() {
    for op in ["platform-check", "platform-status", "platform-blood"] {
        assert!(crate::handles(op), "handles 缺少 {op}");
    }
    let mut state = MockState::new(TOKEN);
    state.add_challenge(MockChallenge::new("1", "签到题", "Web", 100), vec![]);
    state.add_challenge(MockChallenge::new("2", "困难题", "Pwn", 500), vec![]);
    let mock = MockServer::start(state);
    let e = env("batch32");
    let row = |team: &str, name: &str, date: &str| json!({"team_id": team, "team": {"id": team, "name": name}, "date": date});
    mock.set_solves(
        "1",
        vec![
            row("1", "甲队", "2026-12-26T01:00:01+00:00"),
            row("2", "乙队", "2026-12-26T01:00:02+00:00"),
            row("3", "本队", "2026-12-26T01:00:03+00:00"),
            row("4", "丁队", "2026-12-26T01:00:04+00:00"),
        ],
    );
    let saved = call(
        &e,
        "platform-save",
        json!({
            "contest": "c1",
            "kind": "ctfd",
            "base_url": mock.url(),
            "token": TOKEN,
            "auto_sync": true,
            "sync_interval_ms": 1000,
            "apply_swarm": false
        }),
    )
    .unwrap();
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["config"]["gate"]["status"], "unchecked");
    assert_eq!(saved["config"]["paused"], true);
    assert!(!saved.to_string().contains(TOKEN));
    let st0 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
    assert_eq!(st0["status"], "unchecked");
    assert_eq!(st0["connected"], false);

    let chk = call(&e, "platform-check", json!({"contest": "c1"})).unwrap();
    assert_eq!(chk["ok"], true, "check={chk}");
    assert_eq!(chk["status"], "ok");
    assert_eq!(chk["token_state"], "saved");
    assert_eq!(chk["blood_capability"], "ok");
    let checks = chk["checks"].as_array().unwrap();
    for id in [
        "url_reachable",
        "platform_recognized",
        "credential_format",
        "auth_identity",
        "challenges",
        "my_solves",
        "solves_board",
        "submit_permission",
        "contest_match",
    ] {
        assert!(
            checks.iter().any(|c| c["id"] == id),
            "缺少检查项 {id}: {chk}"
        );
    }
    assert!(!chk.to_string().contains(TOKEN), "自检结果不得包含令牌");
    let st1 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
    assert_eq!(st1["status"], "ok");
    assert_eq!(st1["connected"], true);
    assert_eq!(st1["sync_available"], true);
    let binfo = call(&e, "platform-info", json!({"contest": "c1"})).unwrap();
    assert_eq!(binfo["config"]["paused"], false);
    assert_eq!(binfo["config"]["token_state"], "saved");
    assert!(!binfo.to_string().contains(TOKEN));

    // 第一轮快同步：发现新题并自动入档
    let t1 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(t1["results"][0]["ok"], true, "tick1={t1}");
    assert_eq!(t1["results"][0]["new"], 2, "tick1={t1}");
    let info = call(&e, "platform-info", json!({"contest": "c1"})).unwrap();
    assert_eq!(info["tasks"].as_array().unwrap().len(), 2, "info={info}");
    // 未绑定赛事不得串用别的赛事的绑定/旧全局配置
    let other = call(&e, "platform-info", json!({"contest": "c9"})).unwrap();
    assert_eq!(other["config"]["kind"], "none", "other={other}");
    assert_eq!(other["config"]["has_token"], false);
    assert_eq!(other["config"]["base_url"], "");
    assert_eq!(other["config"]["paused"], true);
    let other_st = call(&e, "platform-status", json!({"contest": "c9"})).unwrap();
    assert_eq!(other_st["status"], "unconfigured", "other_st={other_st}");
    assert_eq!(other_st["configured"], false);
    assert_eq!(other_st["has_token"], false);
    let other_blood = call(&e, "platform-blood", json!({"contest": "c9"})).unwrap();
    assert_eq!(other_blood["counts"]["total"], 0);

    // 第二轮快同步：计算自动血位（本队第 3 → 三血）
    let t2 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(t2["results"][0]["ok"], true, "tick2={t2}");
    assert!(
        t2["results"][0]["changed"].as_u64().unwrap() >= 1,
        "tick2={t2}"
    );
    let blood = call(&e, "platform-blood", json!({"contest": "c1"})).unwrap();
    let entries = blood["entries"].as_object().unwrap();
    assert_eq!(entries.len(), 2);
    let mut saw_third = false;
    let mut saw_unsolved = false;
    for v in entries.values() {
        if v["status"] == "third" {
            saw_third = true;
            assert_eq!(v["our_blood"], "third");
            assert_eq!(v["our_rank"], 3);
            assert_eq!(v["top"].as_array().unwrap().len(), 3);
            assert_eq!(v["top"][0]["team"], "甲队");
        }
        if v["status"] == "unsolved" {
            saw_unsolved = true;
        }
    }
    assert!(saw_third && saw_unsolved, "blood={blood}");

    // 平台变化：解出数变化 + 本队解出 → 下一轮快同步更新血位与已解
    mock.set_solves(
        "1",
        vec![
            row("3", "本队", "2026-12-26T01:00:00+00:00"),
            row("1", "甲队", "2026-12-26T01:00:01+00:00"),
            row("2", "乙队", "2026-12-26T01:00:02+00:00"),
            row("4", "丁队", "2026-12-26T01:00:04+00:00"),
            row("5", "戊队", "2026-12-26T01:06:00+00:00"),
        ],
    );
    mock.set_solved_by_me("1", true);
    mock.set_solves("2", vec![row("3", "本队", "2026-12-26T01:10:00+00:00")]);
    mock.set_solved_by_me("2", true);
    let t3 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(t3["results"][0]["ok"], true, "tick3={t3}");
    let blood2 = call(&e, "platform-blood", json!({"contest": "c1"})).unwrap();
    let mut first_count = 0;
    for v in blood2["entries"].as_object().unwrap().values() {
        if v["status"] == "first" {
            first_count += 1;
            assert_eq!(v["our_blood"], "first");
            assert_eq!(v["top"][0]["team"], "本队");
        }
    }
    assert_eq!(first_count, 2, "blood2={blood2}");
    let info2 = call(&e, "platform-info", json!({"contest": "c1"})).unwrap();
    assert!(
        info2["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["solved_by_me"] == true),
        "info2={info2}"
    );

    // 429 + Retry-After：记录退避时间，不丢错误
    mock.set_challenges_retry_after(Some(3));
    let t4 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(t4["results"][0]["ok"], false);
    assert_eq!(t4["results"][0]["error_kind"], "rate_limited");
    let st4 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
    assert_eq!(st4["status"], "failed");
    assert_eq!(st4["connected"], false);
    assert_eq!(st4["health"]["retry_after_ms"], 3000);
    assert_eq!(st4["health"]["consecutive_failures"], 1);
    assert!(
        st4["health"]["next_attempt_ms"].as_u64().unwrap()
            >= st4["health"]["last_attempt_ms"].as_u64().unwrap() + 3000
    );
    assert!(
        st4["last_error"].as_str().unwrap_or("").contains("429"),
        "status={st4}"
    );
    mock.set_challenges_retry_after(None);
    let t5 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(t5["results"][0]["ok"], true, "tick5={t5}");
    let st5 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
    assert_eq!(st5["status"], "ok");
    assert_eq!(st5["health"]["last_error"], Value::Null);
    assert_eq!(st5["health"]["consecutive_failures"], 0);
    assert!(st5["last_ok_ms"].as_u64().unwrap() > 0);

    // 凭据失效：自检失败并暂停，令牌不回显
    mock.with_state(|state| state.token = "rotated-other-token-999".into());
    let bad = call(&e, "platform-check", json!({"contest": "c1"})).unwrap();
    assert_eq!(bad["ok"], false, "bad={bad}");
    assert_eq!(bad["status"], "failed");
    assert_eq!(bad["error_kind"], "auth_expired");
    assert_eq!(bad["token_state"], "expired");
    assert!(!bad.to_string().contains(TOKEN));
    let st6 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
    assert_eq!(st6["status"], "failed");
    assert_eq!(st6["paused"], true);
    assert_eq!(st6["connected"], false);
    assert_eq!(st6["sync_available"], false);
    let t6 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert!(
        t6["results"].as_array().unwrap().is_empty(),
        "暂停后不应再同步：{t6}"
    );
    let err = call(&e, "platform-sync", json!({"contest": "c1"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("自检未通过"), "err={err}");
    assert!(!err.contains(TOKEN));
}

#[test]
fn automation_paused_skips_auto_tick_and_status_tick_then_resumes() {
    let e = env("pausedtick");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": true,
            "apply_swarm": false
        }),
    )
    .unwrap();

    let saved = call(&e, "automation-set", json!({"patch": {"paused": true}})).unwrap();
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["automation"]["paused"], true);
    assert_eq!(saved["automation"]["auto_handoff_btfly"], true);
    assert_eq!(
        saved["automation"]["defaults_version"],
        store::AUTO_DEFAULTS_VERSION
    );
    assert_eq!(
        call(&e, "automation-get", json!({})).unwrap()["automation"]["paused"],
        true
    );

    // 暂停：auto_tick 直接返回明确 note，不拉题/不入档/不改状态时间戳
    let tick = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick["ok"], true);
    assert_eq!(tick["skipped"], "paused");
    assert_eq!(tick["paused"], true);
    assert_eq!(tick["note"], "自动值守已暂停");
    let info = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info["counts"]["challenges"], 0, "暂停时不得自动拉题");
    let hstate = store::read_state(&e.layout);
    assert_eq!(hstate["last_auto_tick_ms"], 0);
    assert_eq!(hstate["last_platform_refresh"], Value::Null);

    // 暂停：status-sync-tick 也跳过并带明确 note
    let st = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert_eq!(st["ok"], true);
    assert_eq!(st["skipped"], "paused");
    assert_eq!(st["paused"], true);
    assert_eq!(st["note"], "自动值守已暂停");
    assert!(st["results"].as_array().unwrap().is_empty());
    assert_eq!(
        call(&e, "platform-info", json!({})).unwrap()["counts"]["challenges"],
        0
    );

    // automation-status 明确反映暂停状态（不显示“默认关闭”）
    let ast = call(&e, "automation-status", json!({})).unwrap();
    assert_eq!(ast["paused"], true);
    assert_eq!(ast["note"], "自动值守已暂停");
    assert_eq!(ast["automation"]["paused"], true);
    assert_eq!(ast["automation"]["auto_handoff_btfly"], true);
    assert!(!ast.to_string().contains("默认关闭"));

    // 手动单次查询不受暂停影响
    assert_eq!(call(&e, "platform-info", json!({})).unwrap()["ok"], true);

    // 恢复：自动值守继续推进（拉题入档）
    let resumed = call(&e, "automation-set", json!({"patch": {"paused": false}})).unwrap();
    assert_eq!(resumed["automation"]["paused"], false);
    let tick2 = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick2["ok"], true);
    assert!(tick2.get("skipped").is_none(), "恢复后不应再跳过：{tick2}");
    let info2 = call(&e, "platform-info", json!({})).unwrap();
    assert_eq!(info2["counts"]["challenges"], 2, "恢复后自动拉题应继续");
    assert!(
        store::read_state(&e.layout)["last_auto_tick_ms"]
            .as_u64()
            .unwrap()
            > 0
    );
    let st2 = call(
        &e,
        "status-sync-tick",
        json!({"force": true, "active_contests": ["c1"]}),
    )
    .unwrap();
    assert!(
        st2.get("skipped").is_none(),
        "恢复后 status tick 应继续：{st2}"
    );
}

#[test]
fn automation_paused_blocks_auto_handoff_until_resumed() {
    let e = env("pausedhandoff");
    let (state, _txt, _blob, _readme) = two_challenge_mock();
    let server = MockServer::start(state);
    call(
        &e,
        "platform-save",
        json!({
            "kind": "ctfd",
            "base_url": server.url(),
            "token": TOKEN,
            "contest": "c1",
            "auto_sync": false,
            "apply_swarm": false
        }),
    )
    .unwrap();
    call(&e, "platform-sync", json!({})).unwrap();

    let bridge = TempDir::new("pausedbridge");
    let bridge_str = bridge.0.to_string_lossy().to_string();
    {
        let archive = Archive::open(&e.root).unwrap();
        archive.require_workspace(&e.workspace_id).unwrap();
        archive
            .handoff_config("c1", &bridge_str, &server.url(), "true", "cfg-paused", 0)
            .unwrap();
    }
    // 写入蜂群未解自报（自动交接的建单触发条件）
    let note = e._dir.0.join("swarm-unresolved.txt");
    fs::write(&note, b"swarm unresolved").unwrap();
    {
        let archive = Archive::open(&e.root).unwrap();
        let expected = archive.verify("c1", "ctfd-1").unwrap().records.len() as u64;
        archive
            .annotate(
                "c1",
                "ctfd-1",
                Annotation::ToolReport {
                    origin: Source::Swarm,
                    run: "r1".into(),
                    stage: "s1".into(),
                    claim: ToolClaim::Unresolved,
                },
                &note,
                "swarm-unresolved-1",
                expected,
            )
            .unwrap();
    }

    call(&e, "automation-set", json!({"patch": {"paused": true}})).unwrap();
    let tick = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick["skipped"], "paused");
    assert_eq!(tick["note"], "自动值守已暂停");
    {
        let archive = Archive::open(&e.root).unwrap();
        let view = archive.handoff_view("c1", "ctfd-1").unwrap();
        assert!(
            view["handoffs"].as_array().is_some_and(|v| v.is_empty()),
            "暂停时不得自动建交接单/派发：{view}"
        );
    }

    // 恢复后同一轮自动值守应继续建单并派发
    call(&e, "automation-set", json!({"patch": {"paused": false}})).unwrap();
    let tick2 = call(&e, "harness-auto-tick", json!({"force": true})).unwrap();
    assert_eq!(tick2["ok"], true);
    assert!(tick2.get("skipped").is_none(), "恢复后不应跳过：{tick2}");
    {
        let archive = Archive::open(&e.root).unwrap();
        let view = archive.handoff_view("c1", "ctfd-1").unwrap();
        let rows = view["handoffs"].as_array().unwrap();
        assert!(!rows.is_empty(), "恢复后应自动建交接单：{view}");
        assert_eq!(rows.last().unwrap()["state"], "dispatched");
    }
}
