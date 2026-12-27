#![deny(unsafe_op_in_unsafe_fn)]
mod access;
mod bridge;
mod pages;
mod ticker;
mod watch;
mod win;
use ccb_archive::{Archive, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer},
    time::timeout,
};
const MAX: usize = 1024 * 1024;
const IO: Duration = Duration::from_secs(4);
const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_CORE_WORKERS: usize = 128;
const HELP: &str = "CCB 本机档案后台\n  serve <工作区路径> <工作区编号>\n  core-serve [<工作区路径> <工作区编号>]\n  request <工作区编号> <ping | shutdown | 档案命令> [参数，不重复填写工作区路径]\n  local-request <存储操作>\n文件参数仅接受本地绝对路径。此通道仅供当前登录会话内的本机操作员。";
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
static CORE_OUT: OnceLock<Arc<Mutex<std::io::Stdout>>> = OnceLock::new();

fn core_output() -> Arc<Mutex<std::io::Stdout>> {
    CORE_OUT
        .get_or_init(|| Arc::new(Mutex::new(std::io::stdout())))
        .clone()
}

/// 常驻内核模式下向桌面端推送后台事件（仅 core-serve 初始化了输出通道）。
/// 事件与响应共用同一 stdout 锁，保证行分隔 JSON 不被撕开；serve/CLI 模式静默丢弃。
fn core_event_line(topic: &str, data: Value) -> Option<Vec<u8>> {
    let value = json!({
        "event": "ccb-core-event",
        "topic": topic,
        "at_ms": now(),
        "data": data,
    });
    let mut bytes = serde_json::to_vec(&value).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

pub(crate) fn core_event(topic: &str, data: Value) {
    use std::io::Write;
    let Some(out) = CORE_OUT.get() else {
        return;
    };
    let Some(bytes) = core_event_line(topic, data) else {
        return;
    };
    if let Ok(mut guard) = out.lock() {
        let _ = guard.write_all(&bytes);
        let _ = guard.flush();
    }
}

fn key() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    major: u32,
    minor: u32,
    id: String,
    workspace: String,
    expected_root: Option<std::path::PathBuf>,
    deadline_ms: u64,
    command: String,
    args: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    id: String,
    result: Option<Value>,
    error: Option<String>,
}
async fn receive<T: AsyncRead + Unpin>(io: &mut T) -> Result<Vec<u8>> {
    let n = io.read_u32_le().await? as usize;
    if n == 0 || n > MAX {
        return Err("管道消息超出限制".into());
    }
    let mut data = vec![0; n];
    io.read_exact(&mut data).await?;
    Ok(data)
}
async fn send<T: AsyncWrite + Unpin>(io: &mut T, data: &[u8]) -> Result<()> {
    if data.is_empty() || data.len() > MAX {
        return Err("管道消息超出限制".into());
    }
    io.write_u32_le(data.len() as u32).await?;
    io.write_all(data).await?;
    io.flush().await?;
    Ok(())
}
fn local(name: &str) -> bool {
    let p = Path::new(name);
    p.is_absolute()
        && matches!(p.components().next(),Some(std::path::Component::Prefix(d)) if matches!(d.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
}
fn dispatch(
    a: &Archive,
    r: &Request,
    instance: &str,
    watches: &mut watch::Watches,
    access: &mut access::Access,
    peer: Option<win::Peer>,
    ticker_state: &Value,
) -> Result<Value> {
    if r.major != 1
        || r.minor != 0
        || r.id.len() != 32
        || !r.id.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err("协议或请求编号无效".into());
    }
    a.require_workspace(&r.workspace)?;
    if let Some(p) = r.expected_root.as_ref() {
        // Windows canonicalize 会带 `\\?\` 前缀，而调用方可能传普通路径：归一化后比较。
        let norm = |text: &str| {
            text.strip_prefix(r"\\?\")
                .unwrap_or(text)
                .replace('/', "\\")
                .to_lowercase()
        };
        if norm(&p.to_string_lossy()) != norm(&a.directory().to_string_lossy()) {
            return Err("工作区路径与已连接实例不匹配".into());
        }
    }
    let time = now();
    if r.deadline_ms < time || r.deadline_ms > time + 30000 {
        return Err("请求已过期或时限无效".into());
    }
    if r.command == "shutdown" && r.args.is_empty() {
        return Ok(json!({"stopping":true}));
    }
    if r.command == "ping" && r.args.is_empty() {
        return Ok(
            json!({"workspace_id":a.workspace_id(),"root":a.directory(),"instance":instance,"pid":std::process::id(),"protocol":1,"online":true}),
        );
    }
    if r.command.starts_with("bridge-") {
        return access.handle(a, r, peer);
    }
    if matches!(r.command.as_str(), "watch" | "unwatch" | "watch-status") {
        return watches.command(a, r);
    }
    let path_index = match r.command.as_str() {
        "preview-media"
        | "recording-index"
        | "video-index"
        | "preflight"
        | "clock"
        | "equipment"
        | "profile"
        | "statement"
        | "quota"
        | "wallet"
        | "budget"
        | "snapshot"
        | "evidence"
        | "timeline"
        | "list"
        | "identity"
        | "contest"
        | "contest-create"
        | "task"
        | "status"
        | "verify"
        | "usage-summary"
        | "rebuild"
        | "excerpt"
        | "inbox"
        | "unfile"
        | "file-material"
        | "withdraw-excerpt"
        | "preview-contest"
        | "log-sequence"
        | "search-logs"
        | "log-page"
        | "preview-logs"
        | "preview-review"
        | "handoff-view"
        | "handoff-tick"
        | "handoff-config"
        | "handoff-ready"
        | "handoff-create"
        | "handoff-dispatch"
        | "handoff-collect"
        | "handoff-submit"
        | "handoff-cancel"
        | "handoff-token"
        | "handoff-forget"
        | "contest-plan"
        | "contest-plan-set"
        | "observe-state"
        | "observe-pause"
        | "observe-resume"
        | "recovery-summary"
        | "batch-tasks"
        | "batch-attach-dir"
        | "blood-list"
        | "blood-set"
        | "blood-clear"
        | "prepare-overview"
        | "prepare-scaffold"
        | "prepare-contest-create"
        | "auto-review-status"
        | "auto-review-run"
        | "auto-review-audit"
        | "auto-review-contest"
        | "auto-review-requirements"
        | "auto-review-requirements-set"
        | "collab-pool"
        | "collab-sync"
        | "collab-plan"
        | "collab-schedule"
        | "collab-human"
        | "collab-assign"
        | "collab-claim"
        | "collab-prompt"
        | "collab-package"
        | "wp-ai" => None,
        "review" | "import" | "wp-file" => Some(3),
        "tool-report" | "receipt-proof" => Some(6),
        "receipt" | "export-logs" | "export-review" => Some(4),
        "receive" | "stage-media" | "usage" | "export" => Some(2),
        "statement-csv" | "model-csv" | "bill-file" | "report" | "export-contest" => Some(1),
        _ => return Err("无此本机档案命令".into()),
    };
    if let Some(i) = path_index
        && !r.args.get(i).is_some_and(|p| local(p))
    {
        return Err("请使用本地磁盘绝对路径".into());
    }
    a.check_root()?;
    let mut value = ccb_commands::dispatch(a, &r.command, &r.args)?;
    if r.command == "snapshot" {
        value["watchers"] = watches.list();
        value["handoff_tick"] = ticker_state.clone();
    }
    Ok(value)
}
/// 本机内核：档案命令共享一个串行状态，后台调度与资料通道共用同一 Archive 实例。
struct KernelState {
    watches: watch::Watches,
    access: access::Access,
}
struct Kernel {
    archive: Option<Arc<Archive>>,
    root: Option<String>,
    workspace: Option<String>,
    instance: String,
    ticker: Option<ticker::Ticker>,
    state: Mutex<KernelState>,
    /// 串行化共享 Archive 的并发 dispatch（内核请求与流式任务工具调用共用）。
    archive_lock: Arc<Mutex<()>>,
    /// 平台桥子进程（仅已安装布局存在 04-Setup/bridge 时启动）。
    bridge_child: Mutex<Option<std::process::Child>>,
}

fn start_platform_bridge(root: &str) -> Option<std::process::Child> {
    #[cfg(not(windows))]
    {
        let _ = root;
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        if std::env::var("CCB_NO_BRIDGE").is_ok() {
            return None;
        }
        let workspace = Path::new(root);
        let mut script = None;
        let mut python = None;
        for base in workspace.ancestors().take(8) {
            let s = base
                .join("04-Setup")
                .join("bridge")
                .join("platform_bridge.py");
            let py = base
                .join("04-Setup")
                .join("runtime")
                .join("python")
                .join("python.exe");
            if s.is_file() && py.is_file() {
                script = Some(s);
                python = Some(py);
                break;
            }
        }
        let (Some(script), Some(python)) = (script, python) else {
            return None;
        };
        // 已有桥在监听则复用（例如桌面重启或两个宿主实例）。
        if std::net::TcpStream::connect_timeout(
            &"127.0.0.1:17890".parse().ok()?,
            Duration::from_millis(80),
        )
        .is_ok()
        {
            return None;
        }
        Command::new(python)
            .arg(&script)
            .arg("serve")
            .arg("--port")
            .arg("17890")
            .current_dir(script.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .ok()
    }
}
impl Kernel {
    fn new(archive: Arc<Archive>, instance: String, root: String, workspace: String) -> Self {
        let ticker = ticker::Ticker::start(archive.clone());
        let bridge_child = start_platform_bridge(&root);
        Self {
            archive: Some(archive),
            root: Some(root),
            workspace: Some(workspace),
            instance,
            ticker: Some(ticker),
            state: Mutex::new(KernelState {
                watches: watch::Watches::default(),
                access: access::Access::default(),
            }),
            archive_lock: Arc::new(Mutex::new(())),
            bridge_child: Mutex::new(bridge_child),
        }
    }
    fn local_only() -> Self {
        Self {
            archive: None,
            root: None,
            workspace: None,
            instance: String::new(),
            ticker: None,
            state: Mutex::new(KernelState {
                watches: watch::Watches::default(),
                access: access::Access::default(),
            }),
            archive_lock: Arc::new(Mutex::new(())),
            bridge_child: Mutex::new(None),
        }
    }
    fn request(&self, r: &Request, peer: Option<win::Peer>) -> Result<Value> {
        let Some(a) = self.archive.as_deref() else {
            return Err("工作区尚未打开".into());
        };
        if r.command == "snapshot"
            && let Some(ticker) = &self.ticker
        {
            ticker.settle_handoff(Duration::from_millis(1000));
        }
        let _archive_guard = self
            .archive_lock
            .lock()
            .map_err(|_| "本机档案锁不可用，请重试".to_string())?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| "本机内核状态不可用".to_string())?;
        let ticker_state = self
            .ticker
            .as_ref()
            .map(ticker::Ticker::snapshot)
            .unwrap_or(Value::Null);
        let KernelState { watches, access } = &mut *state;
        dispatch(a, r, &self.instance, watches, access, peer, &ticker_state)
    }
    fn watches_tick(&self) -> Duration {
        let Some(a) = self.archive.as_deref() else {
            return Duration::from_millis(80);
        };
        match self.state.lock() {
            Ok(mut state) => state.watches.tick(a),
            Err(_) => Duration::from_millis(80),
        }
    }
    fn stop(&self) {
        if let Some(ticker) = &self.ticker {
            ticker.stop();
        }
        if let Ok(mut child) = self.bridge_child.lock()
            && let Some(mut proc) = child.take()
        {
            let _ = proc.kill();
            let _ = proc.wait();
        }
    }
    fn archive_request(&self, req: &CoreRequest) -> Result<Value> {
        let (Some(root), Some(workspace)) = (self.root.as_deref(), self.workspace.as_deref())
        else {
            return Err("工作区尚未打开".into());
        };
        let r = Request {
            major: 1,
            minor: 0,
            id: key()?,
            workspace: workspace.to_owned(),
            expected_root: Some(PathBuf::from(root)),
            deadline_ms: now() + 25000,
            command: req.op.clone(),
            args: req.args.clone(),
        };
        self.request(&r, None)
    }
    fn local_request(&self, op: &str, args: &[String]) -> Result<Value> {
        if ccb_harness::handles(op) {
            let wrapped: Vec<String>;
            let values: &[String] = match args {
                [payload] => {
                    let (Some(root), Some(workspace)) =
                        (self.root.as_deref(), self.workspace.as_deref())
                    else {
                        return Err(
                            "Harness 操作参数错误：需要 [root, workspace_id, payload]".into()
                        );
                    };
                    wrapped = vec![root.to_owned(), workspace.to_owned(), payload.clone()];
                    &wrapped
                }
                [root, workspace, _] => {
                    if let (Some(bound_root), Some(bound_workspace)) =
                        (self.root.as_deref(), self.workspace.as_deref())
                        && (norm_root(root) != norm_root(bound_root)
                            || workspace != bound_workspace)
                    {
                        return Err("工作区身份不匹配".into());
                    }
                    args
                }
                _ => {
                    return Err("Harness 操作参数错误：需要 [root, workspace_id, payload]".into());
                }
            };
            ccb_harness::request_with_shared(
                op,
                values,
                self.archive.clone(),
                Some(self.archive_lock.clone()),
            )
        } else {
            ccb_archive::storage::local_request(op, args)
        }
    }
}
fn norm_root(text: &str) -> String {
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    text.replace('/', "\\").to_lowercase()
}
#[derive(Serialize, Deserialize)]
struct CoreRequest {
    id: Value,
    kind: String,
    op: String,
    #[serde(default)]
    args: Vec<String>,
}
#[derive(Serialize)]
struct CoreResponse {
    id: Value,
    result: Option<Value>,
    error: Option<String>,
}
fn write_core_line(out: &Mutex<std::io::Stdout>, response: &CoreResponse) -> Result<()> {
    use std::io::Write;
    let mut bytes = serde_json::to_vec(response)?;
    if bytes.len() > MAX_LINE {
        let fallback = CoreResponse {
            id: response.id.clone(),
            result: None,
            error: Some("结果过大，请缩小查询范围".into()),
        };
        bytes = serde_json::to_vec(&fallback)?;
    }
    bytes.push(b'\n');
    let mut guard = out.lock().map_err(|_| "本机内核输出不可用".to_string())?;
    guard.write_all(&bytes)?;
    guard.flush()?;
    Ok(())
}
fn handle_core_request(kernel: &Kernel, req: &CoreRequest) -> (CoreResponse, bool) {
    let answer = match req.kind.as_str() {
        "request" => kernel.archive_request(req),
        "local" => kernel.local_request(&req.op, &req.args),
        _ => Err("未知的本机内核请求类型".into()),
    };
    match answer {
        Ok(value) => {
            let stop = req.kind == "request" && req.op == "shutdown";
            (
                CoreResponse {
                    id: req.id.clone(),
                    result: Some(value),
                    error: None,
                },
                stop,
            )
        }
        Err(e) => (
            CoreResponse {
                id: req.id.clone(),
                result: None,
                error: Some(e.to_string()),
            },
            false,
        ),
    }
}
struct WorkerSlot(Arc<AtomicUsize>);
impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
fn core_stdio_loop(
    kernel: Arc<Kernel>,
    done: std::sync::mpsc::Sender<()>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    use std::io::{BufRead, BufReader, Read};
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = core_output();
    let active = Arc::new(AtomicUsize::new(0));
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 || stop.load(Ordering::SeqCst) {
            break;
        }
        if line.len() > MAX_LINE || !line.ends_with(b"\n") {
            if !line.ends_with(b"\n") {
                let mut scratch = Vec::new();
                loop {
                    scratch.clear();
                    let n = (&mut reader)
                        .take(1 << 20)
                        .read_until(b'\n', &mut scratch)?;
                    if n == 0 || scratch.ends_with(b"\n") {
                        break;
                    }
                }
            }
            let response = CoreResponse {
                id: Value::Null,
                result: None,
                error: Some("本机内核请求超过大小上限".into()),
            };
            let _ = write_core_line(&stdout, &response);
            continue;
        }
        let text = match std::str::from_utf8(&line) {
            Ok(text) => text.trim(),
            Err(_) => {
                let response = CoreResponse {
                    id: Value::Null,
                    result: None,
                    error: Some("本机内核请求不是有效 UTF-8".into()),
                };
                let _ = write_core_line(&stdout, &response);
                continue;
            }
        };
        if text.is_empty() {
            continue;
        }
        let req: CoreRequest = match serde_json::from_str(text) {
            Ok(req) => req,
            Err(_) => {
                let response = CoreResponse {
                    id: Value::Null,
                    result: None,
                    error: Some("本机内核请求格式错误".into()),
                };
                let _ = write_core_line(&stdout, &response);
                continue;
            }
        };
        if active.load(Ordering::SeqCst) >= MAX_CORE_WORKERS {
            let response = CoreResponse {
                id: req.id.clone(),
                result: None,
                error: Some("本机内核繁忙，请稍后重试".into()),
            };
            let _ = write_core_line(&stdout, &response);
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let request_id = req.id.clone();
        let fallback_id = req.id.clone();
        let kernel = kernel.clone();
        let out = stdout.clone();
        let count = active.clone();
        let done = done.clone();
        let stop = stop.clone();
        let spawned = std::thread::Builder::new()
            .name("ccb-core-worker".into())
            .spawn(move || {
                let _slot = WorkerSlot(count);
                let (response, shutdown) =
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_core_request(&kernel, &req)
                    })) {
                        Ok(pair) => pair,
                        Err(_) => (
                            CoreResponse {
                                id: request_id,
                                result: None,
                                error: Some("本机内核处理失败".into()),
                            },
                            false,
                        ),
                    };
                let _ = write_core_line(&out, &response);
                if shutdown {
                    stop.store(true, Ordering::SeqCst);
                    let _ = done.send(());
                }
            });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::SeqCst);
            let response = CoreResponse {
                id: fallback_id,
                result: None,
                error: Some("本机内核无法处理请求".into()),
            };
            let _ = write_core_line(&stdout, &response);
        }
    }
    Ok(())
}
async fn handle_pipe(pipe: &mut NamedPipeServer, kernel: &Kernel) -> Result<bool> {
    let peer = win::peer(pipe, true)?;
    let r: Request = serde_json::from_slice(&timeout(IO, receive(pipe)).await??)?;
    let answer = kernel.request(&r, Some(peer));
    let stop = r.command == "shutdown" && answer.is_ok();
    let mut response = match answer {
        Ok(v) => Response {
            id: r.id,
            result: Some(v),
            error: None,
        },
        Err(e) => Response {
            id: r.id,
            result: None,
            error: Some(e.to_string()),
        },
    };
    let mut bytes = serde_json::to_vec(&response)?;
    if bytes.len() > MAX {
        response.result = None;
        response.error = Some("结果超过 1 MiB，请缩小查询范围".into());
        bytes = serde_json::to_vec(&response)?;
    }
    timeout(IO, send(pipe, &bytes)).await??;
    // DisconnectNamedPipe can discard unread data. Wait for receipt before recycling.
    if timeout(IO, pipe.read_u8()).await?? != 1 {
        return Err("无效的读取确认".into());
    }
    Ok(stop)
}
async fn serve(root: &str, id: &str) -> Result<Value> {
    let a = Archive::open(Path::new(root))?;
    a.require_workspace(id)?;
    let instance = key()?;
    let mut server = win::server(&win::pipe_name(id)?)?;
    // Recover pending writes on startup. Failed recovery leaves the original files in place.
    let reporting = env::var("CCB_STARTUP_PROGRESS").as_deref() == Ok("1");
    if reporting {
        // Display only. A slow or closed desktop must never block archive recovery.
        use std::io::Write;
        let (tx, rx) = std::sync::mpsc::sync_channel::<(&'static str, usize, usize)>(16);
        let _ = std::thread::Builder::new().spawn(move || {
            let mut output = std::io::stdout().lock();
            for (phase, done, total) in rx {
                if writeln!(output, "{phase} {done} {total}").is_err() {
                    break;
                }
            }
        });
        let mut last = std::time::Instant::now();
        a.rebuild_reporting(|phase, done, total| {
            if done == 0 || done == total || last.elapsed() >= Duration::from_millis(120) {
                let _ = tx.try_send((phase, done, total));
                last = std::time::Instant::now();
            }
        })?;
    } else {
        a.rebuild()?;
    }
    let kernel = Kernel::new(Arc::new(a), instance, root.to_owned(), id.to_owned());
    loop {
        let wait = kernel.watches_tick();
        if let Ok(result) = timeout(wait, server.connect()).await {
            result?;
        } else {
            continue;
        }
        let result = handle_pipe(&mut server, &kernel).await;
        let _ = server.disconnect();
        match result {
            Ok(true) => break,
            Ok(false) => (),
            Err(_) => eprintln!("本地请求中断或身份校验失败，已断开。"),
        }
    }
    kernel.stop();
    Ok(if reporting {
        Value::Null
    } else {
        json!({"stopped":true})
    })
}

/// 本机内核的资料命名管道：与常驻 stdio 协议共用同一 Archive 与访问状态，
/// 保留 `request` / `request-stdin` 与 MCP 桥接等旧入口的兼容。
fn core_pipe_loop(kernel: Arc<Kernel>, id: &str, stop: Arc<AtomicBool>) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let mut server = win::server(&win::pipe_name(id)?)?;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let wait = kernel.watches_tick();
            if let Ok(result) = timeout(wait, server.connect()).await {
                result?;
            } else {
                continue;
            }
            let result = handle_pipe(&mut server, &kernel).await;
            let _ = server.disconnect();
            match result {
                Ok(true) => break,
                Ok(false) => (),
                Err(_) => eprintln!("本地请求中断或身份校验失败，已断开。"),
            }
        }
        Ok(())
    })
}

/// 常驻内核：stdin/stdout 行分隔 JSON 协议，桌面端通过持久子进程管道调用；
/// 不带参数时只处理本机存储/Harness 操作。
fn core_serve(root: Option<&str>, id: Option<&str>) -> Result<Value> {
    // 事件通道在后台调度线程启动前就绪，避免首轮事件丢失。
    let _ = core_output();
    let (kernel, workspace_id) = match (root, id) {
        (Some(root), Some(id)) => {
            let a = Archive::open(Path::new(root))?;
            a.require_workspace(id)?;
            // 标准输出专用于 JSON 行协议，启动恢复不向它写文本进度。
            a.rebuild()?;
            (
                Arc::new(Kernel::new(
                    Arc::new(a),
                    key()?,
                    root.to_owned(),
                    id.to_owned(),
                )),
                Some(id.to_owned()),
            )
        }
        (None, None) => (Arc::new(Kernel::local_only()), None),
        _ => return Err("core-serve 需要同时提供工作区路径与编号".into()),
    };
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let stop = Arc::new(AtomicBool::new(false));
    if let Some(id) = workspace_id {
        let pipe_kernel = kernel.clone();
        let pipe_stop = stop.clone();
        std::thread::Builder::new()
            .name("ccb-core-pipe".into())
            .spawn(move || {
                if let Err(e) = core_pipe_loop(pipe_kernel, &id, pipe_stop) {
                    eprintln!("{}", json!({"error": format!("本机资料通道中断：{e}")}));
                }
            })?;
    }
    let stdio_kernel = kernel.clone();
    let stdio_stop = stop.clone();
    let stdio_done = done_tx.clone();
    std::thread::Builder::new()
        .name("ccb-core-stdio".into())
        .spawn(move || {
            if let Err(e) = core_stdio_loop(stdio_kernel, stdio_done.clone(), stdio_stop) {
                eprintln!("{}", json!({"error": e.to_string()}));
            }
            let _ = stdio_done.send(());
        })?;
    drop(done_tx);
    // 标准输入关闭或显式 shutdown 都会结束本函数，进程退出时回收全部后台线程。
    let _ = done_rx.recv();
    kernel.stop();
    Ok(Value::Null)
}

async fn request(id: &str, command: &str, args: &[String]) -> Result<Value> {
    let name = win::pipe_name(id)?;
    let mut attempt = 0u32;
    let mut pipe = loop {
        match ClientOptions::new().open(&name) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(231) && attempt < 40 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e.into()),
        }
    };
    win::peer(&pipe, false)?;
    let req = Request {
        major: 1,
        minor: 0,
        id: key()?,
        workspace: id.to_owned(),
        expected_root: env::var_os("CCB_EXPECT_ROOT").map(Into::into),
        deadline_ms: now() + 25000,
        command: command.to_owned(),
        args: args.to_vec(),
    };
    timeout(IO, send(&mut pipe, &serde_json::to_vec(&req)?)).await??;
    let reply: Response =
        serde_json::from_slice(&timeout(Duration::from_secs(300), receive(&mut pipe)).await??)?;
    if reply.id != req.id {
        return Err("响应编号错误".into());
    }
    pipe.write_u8(1).await?;
    pipe.flush().await?;
    match (reply.result, reply.error) {
        (Some(result), None) => Ok(result),
        (None, Some(e)) => Err(e.into()),
        _ => Err("响应格式错误".into()),
    }
}
async fn run(args: &[String]) -> Result<Value> {
    match args {
        [mode, id] if mode == "mcp" => {
            bridge::run(id).await?;
            Ok(Value::Null)
        }
        [mode, root, id] if mode == "serve" => serve(root, id).await,
        [mode] if mode == "core-serve" => core_serve(None, None),
        [mode, root, id] if mode == "core-serve" => core_serve(Some(root), Some(id)),
        [mode, id, cmd] if mode == "request-stdin" => {
            use std::io::Read;
            let mut body = Vec::new();
            std::io::stdin()
                .lock()
                .take(MAX as u64 + 1)
                .read_to_end(&mut body)?;
            if body.len() > MAX {
                return Err("请求参数超过上限".into());
            }
            let values: Vec<String> =
                serde_json::from_slice(&body).map_err(|_| "本机请求参数格式错误")?;
            request(id, cmd, &values).await
        }
        [mode, job] if mode == "harness-job-worker" => {
            ccb_harness::stream_agent::worker(job)?;
            Ok(Value::Null)
        }
        [mode, op] if mode == "local-request" => {
            use std::io::Read;
            let mut body = Vec::new();
            std::io::stdin()
                .lock()
                .take(MAX as u64 + 1)
                .read_to_end(&mut body)?;
            if body.len() > MAX {
                return Err("请求参数超过上限".into());
            }
            let values: Vec<String> = if body.iter().all(u8::is_ascii_whitespace) {
                Vec::new()
            } else {
                serde_json::from_slice(&body).map_err(|_| "本机请求参数格式错误")?
            };
            if ccb_harness::handles(op) {
                ccb_harness::request(op, &values)
            } else {
                ccb_archive::storage::local_request(op, &values)
            }
        }
        [mode, id, cmd, rest @ ..] if mode == "request" => request(id, cmd, rest).await,
        _ => Err(HELP.into()),
    }
}
fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
        .and_then(|rt| rt.block_on(run(&args)));
    match result {
        Ok(v) => {
            if !v.is_null() {
                println!("{v}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", json!({"error":e.to_string()}));
            if args.first().map(String::as_str) == Some("local-request") {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod core_event_tests {
    use super::*;

    #[test]
    fn core_event_line_is_single_line_event_without_request_id() {
        let bytes = core_event_line("ticker", json!({"rev": 7})).expect("event line");
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        assert!(bytes.ends_with(b"\n"));
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["event"], "ccb-core-event");
        assert_eq!(value["topic"], "ticker");
        assert_eq!(value["data"]["rev"], 7);
        assert!(
            value.get("id").is_none(),
            "event must not collide with response ids"
        );
        assert!(value["at_ms"].as_u64().is_some());
    }
}
