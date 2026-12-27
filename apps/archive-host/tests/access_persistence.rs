//! 外部 MCP 会话授权持久性：授权后不再按 30 分钟自动过期，显式撤销后旧令牌立即失效。
use ccb_archive::Archive;
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, Write},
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

fn wait_for_host(h: &mut Host, id: &str) {
    let begin = Instant::now();
    loop {
        assert!(h.0.try_wait().unwrap().is_none(), "host exited");
        let out = Command::new(EXE)
            .args(["request", id, "ping"])
            .output()
            .unwrap();
        if out.status.success() {
            return;
        }
        assert!(
            begin.elapsed() < Duration::from_secs(10),
            "host unreachable"
        );
        sleep(Duration::from_millis(50));
    }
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
        let mut message = serde_json::json!({"jsonrpc":"2.0","method":method,"params":params});
        if !method.starts_with("notifications/") {
            message["id"] = serde_json::json!(1)
        }
        writeln!(self.input, "{message}").unwrap();
        if message.get("id").is_none() {
            return Value::Null;
        }
        let mut line = String::new();
        self.pipe.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn init(&mut self) {
        let response = self.rpc(
            "initialize",
            serde_json::json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"persist test","version":"1"}}),
        );
        assert_eq!(response["result"]["serverInfo"]["name"], "ccb-archive");
        self.rpc("notifications/initialized", serde_json::json!({}));
    }
    fn tasks(&mut self) -> Value {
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
fn granted_token_persists_until_revoked_and_old_token_is_rejected() {
    let dir = std::env::temp_dir().join(format!(
        "ccb-mcp-persist-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let a = Archive::init(&dir).unwrap();
    let id = a.workspace_id().unwrap().to_owned();
    a.contest("c", "persist contest").unwrap();
    a.task("c", "t", "misc", "persist task").unwrap();
    drop(a);
    let mut h = spawn(&dir, &id);
    wait_for_host(&mut h, &id);

    let mut mcp = Mcp::new(&id);
    mcp.init();
    let rows = call(&id, &["bridge-list"], true);
    let row = &rows[0];
    assert_eq!(row["ready"], true);
    let code = row["code"].as_str().unwrap().to_string();
    assert_eq!(row["contest"], Value::Null);
    assert_eq!(row["permanent"], false);

    // 授权一次：不再 30 分钟过期，显示为长期授权。
    call(&id, &["bridge-grant", &code, "c"], true);
    let rows = call(&id, &["bridge-list"], true);
    let row = &rows[0];
    assert_eq!(row["contest"], "c");
    assert_eq!(row["permanent"], true);
    let expires = row["expires_ms"].as_u64().unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(
        expires > now_ms + 365u64 * 24 * 3600 * 1000,
        "授权后有效期应远超 30 分钟：{expires} vs {now_ms}"
    );

    // 授权令牌持续可用（多次读取均成功）。
    for _ in 0..3 {
        let response = mcp.tasks();
        assert_eq!(response["result"]["isError"], false, "{response}");
    }

    // 手动结束授权：真实撤销会话，旧令牌立即被拒绝。
    call(&id, &["bridge-revoke", &code], true);
    assert_eq!(call(&id, &["bridge-list"], true), serde_json::json!([]));
    let denied = mcp.tasks();
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    assert!(
        denied.to_string().contains("未授权") || denied.to_string().contains("不可用"),
        "{denied}"
    );
    mcp.close();
    call(&id, &["shutdown"], true);
    assert!(h.0.wait().unwrap().success());
    fs::remove_dir_all(dir).unwrap();
}
