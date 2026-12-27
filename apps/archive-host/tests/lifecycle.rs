use ccb_archive::Archive;
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
const EXE: &str = env!("CARGO_BIN_EXE_ccb-archive-host");
struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn spawn(path: &Path, id: &str) -> Host {
    Host(
        Command::new(EXE)
            .arg("serve")
            .arg(path)
            .arg(id)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}
fn call(id: &str, cmd: &[&str], success: bool) -> Value {
    let out = Command::new(EXE)
        .args(["request", id])
        .args(cmd)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{cmd:?} {out:?}");
    serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
}
fn wait_for_host(h: &mut Host, id: &str) -> Value {
    let begin = Instant::now();
    loop {
        assert!(h.0.try_wait().unwrap().is_none(), "host exited");
        let out = Command::new(EXE)
            .args(["request", id, "ping"])
            .output()
            .unwrap();
        if out.status.success() {
            return serde_json::from_slice(&out.stdout).unwrap();
        }
        assert!(
            begin.elapsed() < Duration::from_secs(10),
            "host unreachable {out:?}"
        );
        sleep(Duration::from_millis(50));
    }
}
#[test]
fn operator_reconnects_and_only_one_writer_survives() {
    let mut b = [0; 16];
    getrandom::fill(&mut b).unwrap();
    let dir = std::env::temp_dir().join(format!("ccb-host-{:x}", u128::from_le_bytes(b)));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("后台 档案");
    let a = Archive::init(&path).unwrap();
    let id = a.workspace_id().unwrap().to_owned();
    drop(a);
    let mut h = spawn(&path, &id);
    let hello = wait_for_host(&mut h, &id);
    assert_eq!(hello["pid"], h.0.id());
    for (input, ok) in [("[]", true), ("[private-marker", false)] {
        use std::io::Write;
        let mut process = Command::new(EXE)
            .args(["request-stdin", &id, "snapshot"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = process.wait_with_output().unwrap();
        assert_eq!(output.status.success(), ok);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-marker"));
        if ok {
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap()["workspace_id"],
                id
            );
        }
    }
    assert!(
        !Command::new(EXE)
            .args(["request", &id, "shutdown"])
            .env("CCB_EXPECT_ROOT", &dir)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        call(&id, &["snapshot"], true)["tasks"],
        serde_json::json!([])
    );
    assert!(Archive::open(&path).is_err());
    assert!(
        !Command::new(EXE)
            .arg("serve")
            .arg(&path)
            .arg(&id)
            .output()
            .unwrap()
            .status
            .success()
    );
    call(&id, &["contest", "c", "后台复核"], true);
    call(&id, &["task", "c", "t", "分类", "材料复核"], true);
    call(&id, &["init", "other"], false);
    call(
        &id,
        &["import", "c", "t", "note", "relative", "k", "0"],
        false,
    );
    let src = dir.join("外部说明.txt");
    fs::write(&src, "保存后脱离来源").unwrap();
    let import = ["import", "c", "t", "note", src.to_str().unwrap(), "k", "0"];
    assert_eq!(call(&id, &import, true), call(&id, &import, true));
    assert_eq!(call(&id, &["ping"], true), hello);
    // A renamed copy belongs to the same user but is not the paired executable.
    let copy = dir.join("unexpected.exe");
    fs::copy(EXE, &copy).unwrap();
    assert!(
        !Command::new(copy)
            .args(["request", &id, "shutdown"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(call(&id, &["ping"], true), hello);
    let log = dir.join("日志.log");
    fs::write(&log, "first\nsec").unwrap();
    let watch = ["watch", "c", "t", "note", "run", log.to_str().unwrap()];
    assert_eq!(call(&id, &watch, true)["status"]["pending_bytes"], 3);
    assert_eq!(
        call(&id, &["watch-status"], true).as_array().unwrap().len(),
        1
    );
    fs::write(&log, "first\nsecond\n").unwrap();
    let deadline = Instant::now();
    while call(&id, &["snapshot"], true)["tasks"][0]["revision"] != 3 {
        assert!(deadline.elapsed() < Duration::from_secs(10));
        sleep(Duration::from_millis(400));
    }
    assert_eq!(
        call(&id, &["unwatch", "c", "t", "note", "run"], true)["detached"],
        true
    );
    assert_eq!(call(&id, &watch, true)["status"]["added"], false);
    let hidden = dir.join("暂时移出.log");
    fs::rename(&log, &hidden).unwrap();
    let started = Instant::now();
    let last_sync = loop {
        let status = call(&id, &["watch-status"], true);
        if status[0]["status"]["error"].is_string() {
            break status[0]["last_sync_ms"].as_u64().expect("last known sync");
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        sleep(Duration::from_millis(200));
    };
    assert_eq!(call(&id, &["snapshot"], true)["tasks"][0]["revision"], 3);
    fs::rename(&hidden, &log).unwrap();
    let other = dir.join("另一来源.log");
    fs::write(&other, "一条记录\n").unwrap();
    let second_origin = ["watch", "c", "t", "btfly", "run", other.to_str().unwrap()];
    call(&id, &second_origin, true);
    let started = Instant::now();
    loop {
        let status = call(&id, &["watch-status"], true);
        if status[0]["last_sync_ms"].as_u64().unwrap() > last_sync
            && status[0]["status"]["error"].is_null()
        {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        sleep(Duration::from_millis(200));
    }
    let snap = call(&id, &["snapshot", "c", "t"], true);
    assert_eq!(snap["tasks"][0]["runs"], 2);
    assert_eq!(snap["tasks"][0]["origins"]["04-人工记录"], 3);
    assert_eq!(snap["timeline"]["items"][0]["run"], "run");
    fs::remove_file(src).unwrap();
    drop(h);
    let mut second = spawn(&path, &id);
    let restarted = wait_for_host(&mut second, &id);
    assert_ne!(restarted["instance"], hello["instance"]);
    assert_eq!(call(&id, &["status", "c", "t"], true)["revision"], 4);
    assert_eq!(call(&id, &["watch-status"], true), serde_json::json!([]));
    call(&id, &["shutdown"], true);
    let start = Instant::now();
    while second.0.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        sleep(Duration::from_millis(25));
    }
    drop(second);
    let a = Archive::open(&path).unwrap();
    assert_eq!(a.verify("c", "t").unwrap().records.len(), 4);
    drop(a);
    assert_eq!(dir.parent(), Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(dir).unwrap();
}

struct Mcp {
    child: Host,
    pipe: std::io::BufReader<std::process::ChildStdout>,
    input: std::process::ChildStdin,
}
impl Mcp {
    fn new(id: &str) -> Self {
        let mut child = Host(
            Command::new(EXE)
                .args(["mcp", id])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let pipe = std::io::BufReader::new(child.0.stdout.take().unwrap());
        let input = child.0.stdin.take().unwrap();
        Self { child, pipe, input }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        use std::io::{BufRead, Write};
        let mut message = serde_json::json!({"jsonrpc":"2.0","method":method,"params":params});
        if !method.starts_with("notifications/") {
            message["id"] = serde_json::json!(1)
        }
        writeln!(self.input, "{message}").unwrap();
        if message.get("id").is_none() {
            return Value::Null;
        }
        let mut s = String::new();
        self.pipe.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }
    fn init(&mut self) {
        let response=self.rpc("initialize",serde_json::json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"same name","version":"1"}}));
        assert_eq!(response["result"]["serverInfo"]["name"], "ccb-archive");
        self.rpc("notifications/initialized", serde_json::json!({}));
    }
    fn read(&mut self) -> Value {
        self.rpc(
            "tools/call",
            serde_json::json!({"name":"tasks_list","arguments":{}}),
        )
    }
    fn close(mut self) {
        drop(self.input);
        assert!(self.child.0.wait().unwrap().success());
    }
}
#[test]
fn two_stdio_clients_scoped_grant_and_revocation() {
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!(
        "ccb-mcp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let a = Archive::init(&dir).unwrap();
    let id = a.workspace_id().unwrap().to_owned();
    a.contest("c", "private contest").unwrap();
    a.task("c", "t", "private category", "private title")
        .unwrap();
    drop(a);
    let mut h = spawn(&dir, &id);
    wait_for_host(&mut h, &id);
    let mut negotiating = Mcp::new(&id);
    negotiating.rpc("initialize",json!({"protocolVersion":"2025-06-18","clientInfo":{"name":"same name","version":"client-5"}}));
    let waiting = call(&id, &["bridge-list"], true);
    assert_eq!(waiting[0]["ready"], false);
    assert_eq!(waiting[0]["protocol"], "2025-06-18");
    call(
        &id,
        &["bridge-grant", waiting[0]["code"].as_str().unwrap(), "c"],
        false,
    );
    negotiating.close();
    let mut first = Mcp::new(&id);
    assert!(first.read()["error"].is_object());
    first.init();
    assert_eq!(first.read()["result"]["isError"], true);
    assert_eq!(call(&id, &["bridge-list"], true)[0]["ready"], true);
    let code = call(&id, &["bridge-list"], true)[0]["code"]
        .as_str()
        .unwrap()
        .to_string();
    let mut second = Mcp::new(&id);
    second.init();
    call(&id, &["bridge-grant", &code, "c"], true);
    let response = first.read();
    assert_eq!(response["result"]["isError"], false);
    assert!(!response.to_string().contains("private"));
    assert_eq!(second.read()["result"]["isError"], true);
    let invalid = first.rpc(
        "tools/call",
        json!({"name":"tasks_list","arguments":{"contest":"other"}}),
    );
    assert_eq!(invalid["result"]["isError"], true);
    for name in ["shutdown", "search-logs", "log-sequence"] {
        assert!(first.rpc("tools/call", json!({"name":name}))["error"].is_object());
    }
    let mut third = Mcp::new(&id);
    third.init();
    assert_eq!(third.read()["result"]["isError"], true);
    let rows = call(&id, &["bridge-list"], true);
    assert_eq!(rows.as_array().unwrap().len(), 3);
    third.child.0.kill().unwrap();
    third.child.0.wait().unwrap();
    assert_eq!(
        call(&id, &["bridge-list"], true).as_array().unwrap().len(),
        2
    );
    assert_eq!(first.read()["result"]["isError"], false);
    let events = call(&id, &["bridge-events"], true);
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "disconnected")
    );
    assert!(!events.to_string().contains("same name"));
    call(&id, &["bridge-revoke", &code], true);
    assert_eq!(first.read()["result"]["isError"], true);
    first.close();
    second.close();
    assert_eq!(call(&id, &["bridge-list"], true), json!([]));
    let log = dir.join("audit/access.jsonl");
    let saved = fs::read(&log).unwrap();
    let mut forged = vec![b'x'; 65537];
    forged.push(b'\n');
    for ms in 1..=55 {
        forged.extend_from_slice(
            json!({"ms":ms,"client":"0123456789ab","action":"closed","extra":"private"})
                .to_string()
                .as_bytes(),
        );
        forged.push(b'\n');
    }
    forged.extend_from_slice(
        br#"{"ms":1234,"client":"0123456789ab","action":"unrecognized"}
{"ms":1235,"client":"private","action":"initialized"}
{"ms":1"#,
    );
    fs::write(&log, forged).unwrap();
    let events = call(&id, &["bridge-events"], true);
    assert_eq!(events.as_array().unwrap().len(), 50);
    assert_eq!(events[0]["ms"], 55);
    assert_eq!(events[49]["ms"], 6);
    assert!(!events.to_string().contains("private"));
    fs::write(log, saved).unwrap();
    call(&id, &["shutdown"], true);
    assert!(h.0.wait().unwrap().success());
    let audit = fs::read_to_string(dir.join("audit/access.jsonl")).unwrap();
    assert!(
        audit.contains("revoked") && !audit.contains("private") && !audit.contains("same name")
    );
    assert_eq!(dir.parent(), Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_progress_is_counts_only_and_optional() {
    use std::io::Read;
    let mut b = [0; 16];
    getrandom::fill(&mut b).unwrap();
    let path = std::env::temp_dir().join(format!("ccb-start-{:x}", u128::from_le_bytes(b)));
    let a = Archive::init(&path).unwrap();
    a.contest("c", "private event").unwrap();
    a.task("c", "t", "private", "private name").unwrap();
    let id = a.workspace_id().unwrap().to_owned();
    drop(a);
    for detached in [false, true] {
        let mut child = Host(
            Command::new(EXE)
                .arg("serve")
                .arg(&path)
                .arg(&id)
                .env("CCB_STARTUP_PROGRESS", "1")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut stream = child.0.stdout.take();
        if detached {
            drop(stream.take());
        }
        wait_for_host(&mut child, &id);
        assert_eq!(
            call(&id, &["snapshot"], true)["tasks"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        call(&id, &["shutdown"], true);
        assert!(child.0.wait().unwrap().success());
        if let Some(mut stream) = stream {
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            assert_eq!(
                text.lines().collect::<Vec<_>>(),
                [
                    "scan 0 0",
                    "verify 0 1",
                    "verify 1 1",
                    "links 1 1",
                    "index 1 1",
                    "confirm 0 1",
                    "confirm 1 1",
                    "ready 1 1"
                ]
            );
        }
    }
    fs::remove_dir_all(&path).unwrap();
}
