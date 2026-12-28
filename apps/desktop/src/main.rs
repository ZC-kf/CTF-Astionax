#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// crypt32 DPAPI 的 extern 声明集中在 connector.rs，并在该模块内显式 allow(unsafe_code)。
#![deny(unsafe_code)]
mod connector;
mod obs;
mod recorder;
mod updater;
// 旧启动进度通道仍保留给独立 serve；常驻内核路径不再写文本进度。
#[allow(dead_code)]
mod startup;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    AppHandle, Emitter, Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_dialog::{DialogExt, FilePath, MessageDialogButtons, MessageDialogKind};
type R<T> = Result<T, String>;
#[derive(Clone)]
struct Session {
    id: String,
    root: PathBuf,
}
#[derive(Default)]
struct State(Mutex<Option<Session>>);
/// 主窗口 AppHandle，供常驻内核的 stdout 事件读取线程转发为 Tauri 事件。
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
fn exe(name: &str) -> R<Command> {
    let mut path = std::env::current_exe().map_err(|e| e.to_string())?;
    path.set_file_name(name);
    if !path.is_file() {
        return Err(format!("缺少配套程序 {name}，请检查安装目录"));
    }
    let mut command = Command::new(path);
    command
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .env_remove("CCB_EXPECT_WORKSPACE");
    Ok(command)
}
fn response(child: &mut Command) -> R<Value> {
    decode_response(child.output().map_err(|e| e.to_string())?)
}
fn decode_response(out: std::process::Output) -> R<Value> {
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let err = text
            .lines()
            .rev()
            .find_map(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v["error"].as_str().map(str::to_owned));
        return Err(err.unwrap_or_else(|| "本机服务未响应，请重新连接。".into()));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "无法识别后台响应".into())
}
const CORE_TIMEOUT: Duration = Duration::from_secs(300);
const CORE_START_TIMEOUT: Duration = Duration::from_secs(60);
enum CallError {
    Lost(String),
    Failed(String),
}
/// 常驻内核子进程：stdin/stdout 行分隔 JSON 协议，多个调用线程可并发送出请求。
struct CoreProc {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<u64, mpsc::Sender<R<Value>>>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    stderr_last: Arc<Mutex<String>>,
}
impl CoreProc {
    fn spawn(root: Option<&Path>, id: Option<&str>) -> R<Arc<Self>> {
        let mut command = exe("ccb-archive-host.exe")?;
        command.arg("core-serve");
        if let (Some(root), Some(id)) = (root, id) {
            command.arg(as_text(root.to_path_buf())?).arg(id);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("本机内核输入通道未连接")?;
        let stdout = child.stdout.take().ok_or("本机内核输出通道未连接")?;
        let stderr = child.stderr.take().ok_or("本机内核错误通道未连接")?;
        let proc = Arc::new(Self {
            child: Mutex::new(child),
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            stderr_last: Arc::new(Mutex::new(String::new())),
        });
        let err_proc = proc.clone();
        thread::Builder::new()
            .name("ccb-core-err".into())
            .spawn(move || {
                use std::io::BufRead;
                let mut reader = std::io::BufReader::new(stderr);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = line.trim();
                            if !text.is_empty()
                                && let Ok(mut last) = err_proc.stderr_last.lock()
                            {
                                *last = text.chars().take(4000).collect();
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let out_proc = proc.clone();
        thread::Builder::new()
            .name("ccb-core-out".into())
            .spawn(move || core_reader_loop(out_proc, stdout))
            .map_err(|e| e.to_string())?;
        Ok(proc)
    }
    fn call(
        &self,
        kind: &str,
        op: &str,
        args: &[String],
        wait: Duration,
    ) -> Result<Value, CallError> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(CallError::Lost("本机内核连接已断开。".into()));
        }
        let body = serde_json::to_vec(args)
            .map_err(|_| CallError::Failed("本机请求参数格式错误".into()))?;
        if body.len() > 1024 * 1024 {
            return Err(CallError::Failed("本机请求参数过大".into()));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let line = serde_json::to_string(&json!({
            "id": id,
            "kind": kind,
            "op": op,
            "args": args,
        }))
        .map_err(|_| CallError::Failed("本机请求参数格式错误".into()))?;
        let (tx, rx) = mpsc::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| CallError::Lost("本机内核状态异常。".into()))?;
            pending.insert(id, tx);
        }
        let sent = {
            let mut guard = self
                .stdin
                .lock()
                .map_err(|_| CallError::Lost("本机内核状态异常。".into()))?;
            match guard.as_mut() {
                Some(stdin) => {
                    use std::io::Write;
                    stdin
                        .write_all(line.as_bytes())
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush())
                }
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "内核输入已关闭",
                )),
            }
        };
        if sent.is_err() {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            self.alive.store(false, Ordering::SeqCst);
            return Err(CallError::Lost("本机内核连接已断开。".into()));
        }
        match rx.recv_timeout(wait) {
            Ok(result) => result.map_err(CallError::Failed),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut pending) = self.pending.lock() {
                    pending.remove(&id);
                }
                Err(CallError::Failed("本机内核响应超时，请稍后重试。".into()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(CallError::Lost("本机内核连接已断开。".into()))
            }
        }
    }
    fn stop(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut stdin) = self.stdin.lock() {
            stdin.take();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut exited = false;
        while Instant::now() < deadline {
            match self.child.lock() {
                Ok(mut child) => match child.try_wait() {
                    Ok(Some(_)) => {
                        exited = true;
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        exited = true;
                        break;
                    }
                },
                Err(_) => {
                    exited = true;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        if !exited && let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(mut pending) = self.pending.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err("本机内核已关闭。".into()));
            }
        }
    }
}
fn core_reader_loop(proc: Arc<CoreProc>, stdout: ChildStdout) {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                let Ok(reply) = serde_json::from_str::<Value>(text) else {
                    continue;
                };
                let Some(id) = reply.get("id").and_then(Value::as_u64) else {
                    // 常驻内核主动推送的后台事件：转发为 Tauri 事件，由 UI 订阅刷新。
                    if reply.get("event").and_then(Value::as_str) == Some("ccb-core-event")
                        && let Some(app) = APP_HANDLE.get()
                    {
                        let _ = app.emit("ccb-core-event", reply);
                    }
                    continue;
                };
                let sender = proc
                    .pending
                    .lock()
                    .ok()
                    .and_then(|mut pending| pending.remove(&id));
                if let Some(sender) = sender {
                    let message = match (reply.get("result"), reply.get("error")) {
                        (Some(result), Some(error)) if error.is_null() => Ok(result.clone()),
                        (_, Some(error)) => match error.as_str() {
                            Some(text) => Err(text.to_owned()),
                            None => Err("响应格式错误".into()),
                        },
                        (Some(result), None) => Ok(result.clone()),
                        (None, None) => Err("响应格式错误".into()),
                    };
                    let _ = sender.send(message);
                }
            }
            Err(_) => break,
        }
    }
    proc.alive.store(false, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(20));
    let message = proc
        .stderr_last
        .lock()
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "本机服务未响应，请重新连接。".into());
    if let Ok(mut pending) = proc.pending.lock() {
        for (_, sender) in pending.drain() {
            let _ = sender.send(Err(message.clone()));
        }
    }
}
struct CoreSession {
    root: PathBuf,
    id: String,
    proc: Arc<CoreProc>,
}
#[derive(Default)]
struct Cores {
    local: Option<Arc<CoreProc>>,
    session: Option<CoreSession>,
    /// 已显式关闭的会话；后台轮询或重试不得在关闭后重新拉起同一工作区。
    closed: Option<(PathBuf, String)>,
}
static CORES: Mutex<Option<Cores>> = Mutex::new(None);
fn with_cores<T>(f: impl FnOnce(&mut Cores) -> R<T>) -> R<T> {
    let mut guard = CORES.lock().map_err(|_| "本机内核管理锁异常".to_string())?;
    let cores = guard.get_or_insert_with(Cores::default);
    f(cores)
}
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |text: &str| {
        text.strip_prefix(r"\\?\")
            .unwrap_or(text)
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(&a.to_string_lossy()) == norm(&b.to_string_lossy())
}
fn live_session_core(root: &Path, id: &str) -> R<Option<Arc<CoreProc>>> {
    with_cores(|cores| {
        Ok(cores
            .session
            .as_ref()
            .filter(|entry| same_path(&entry.root, root) && entry.id == id)
            .map(|entry| entry.proc.clone())
            .filter(|proc| proc.alive.load(Ordering::SeqCst)))
    })
}
fn ensure_session_core(root: &Path, id: &str) -> R<Arc<CoreProc>> {
    if with_cores(|cores| {
        Ok(cores
            .closed
            .as_ref()
            .is_some_and(|(closed_root, closed_id)| {
                same_path(closed_root, root) && closed_id == id
            }))
    })? {
        return Err("工作区已关闭，请重新打开。".into());
    }
    if let Some(proc) = live_session_core(root, id)? {
        return Ok(proc);
    }
    let stale = with_cores(|cores| {
        let Some(entry) = cores.session.take() else {
            return Ok(None);
        };
        // 被其它工作区替换掉的会话不再自动重连，避免后台旧请求把新会话拉回旧档案。
        if !same_path(&entry.root, root) || entry.id != id {
            cores.closed = Some((entry.root.clone(), entry.id.clone()));
        }
        Ok(Some(entry.proc))
    })?;
    if let Some(stale) = stale {
        stale.stop();
    }
    let proc = CoreProc::spawn(Some(root), Some(id))?;
    let previous = with_cores(|cores| {
        Ok(cores.session.replace(CoreSession {
            root: root.to_path_buf(),
            id: id.to_string(),
            proc: proc.clone(),
        }))
    })?;
    if let Some(previous) = previous {
        previous.proc.stop();
    }
    // 会话内核接管后本地内核不再需要常驻，保持单一常驻内核。
    let local = with_cores(|cores| Ok(cores.local.take()))?;
    if let Some(local) = local {
        local.stop();
    }
    Ok(proc)
}
fn ensure_local_core() -> R<Arc<CoreProc>> {
    if let Some(proc) = with_cores(|cores| {
        Ok(cores
            .local
            .as_ref()
            .filter(|proc| proc.alive.load(Ordering::SeqCst))
            .cloned())
    })? {
        return Ok(proc);
    }
    let stale = with_cores(|cores| Ok(cores.local.take()))?;
    if let Some(stale) = stale {
        stale.stop();
    }
    let proc = CoreProc::spawn(None, None)?;
    let previous = with_cores(|cores| Ok(cores.local.replace(proc.clone())))?;
    if let Some(previous) = previous {
        previous.stop();
    }
    Ok(proc)
}
fn local_core() -> R<Arc<CoreProc>> {
    let session = with_cores(|cores| {
        Ok(cores
            .session
            .as_ref()
            .map(|entry| (entry.root.clone(), entry.id.clone())))
    })?;
    match session {
        Some((root, id)) => ensure_session_core(&root, &id),
        None => ensure_local_core(),
    }
}
fn session_call(s: &Session, kind: &str, op: &str, args: &[String], wait: Duration) -> R<Value> {
    let mut last = String::new();
    for attempt in 0..2 {
        let proc = ensure_session_core(&s.root, &s.id)?;
        match proc.call(kind, op, args, wait) {
            Ok(value) => return Ok(value),
            Err(CallError::Failed(e)) => return Err(e),
            Err(CallError::Lost(e)) => {
                last = e;
                if attempt == 1 {
                    break;
                }
            }
        }
    }
    Err(last)
}
fn request(s: &Session, op: &str, args: &[String]) -> R<Value> {
    session_call(s, "request", op, args, CORE_TIMEOUT)
}
fn local(op: &str, args: &[String]) -> R<Value> {
    let mut last = String::new();
    for attempt in 0..2 {
        let proc = local_core()?;
        match proc.call("local", op, args, CORE_TIMEOUT) {
            Ok(value) => return Ok(value),
            Err(CallError::Failed(e)) => return Err(e),
            Err(CallError::Lost(e)) => {
                last = e;
                if attempt == 1 {
                    break;
                }
            }
        }
    }
    Err(last)
}
/// 关闭当前会话的常驻内核并等待子进程退出；没有登记内核时按已停止返回。
fn shutdown_session(s: &Session) -> R<Value> {
    let proc = with_cores(|cores| {
        let same = cores
            .session
            .as_ref()
            .is_some_and(|entry| same_path(&entry.root, &s.root) && entry.id == s.id);
        let proc = if same {
            cores.session.take().map(|entry| entry.proc)
        } else {
            None
        };
        cores.closed = Some((s.root.clone(), s.id.clone()));
        Ok(proc)
    })?;
    let Some(proc) = proc else {
        return Ok(json!({"stopping":true}));
    };
    if !proc.alive.load(Ordering::SeqCst) {
        proc.stop();
        return Ok(json!({"stopping":true}));
    }
    let result = match proc.call("request", "shutdown", &[], CORE_TIMEOUT) {
        Ok(value) => Ok(value),
        Err(CallError::Lost(_)) => Ok(json!({"stopping":true})),
        Err(CallError::Failed(e)) => Err(e),
    };
    proc.stop();
    result
}
fn recording_flag() -> &'static str {
    match recorder::health() {
        Ok(v) if v["state"].as_str().is_some_and(recorder_running) => "1",
        _ => "0",
    }
}
fn recorder_running(state: &str) -> bool {
    matches!(state, "waiting" | "recording" | "finishing")
}

/// 旧录制独立进程能否在「保存并关闭」清理阶段被终止：录制/等待授权/收尾封存期间一律保留。
fn legacy_recorder_can_terminate(state: Option<&str>) -> bool {
    !state.is_some_and(recorder_running)
}

/// 关闭窗口/托盘退出时的处置结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseAction {
    /// 非录制：允许正常关闭/退出。
    AllowExit,
    /// 录制中（OBS 状态机非 idle 或录制操作持有状态锁）：拦截退出，隐藏到托盘并提示。
    HideToTray,
}

fn close_action_for(guard: &obs::GuardState) -> CloseAction {
    match guard {
        obs::GuardState::Idle => CloseAction::AllowExit,
        obs::GuardState::Active(_) | obs::GuardState::Busy => CloseAction::HideToTray,
    }
}

/// 拦截提示文案；非录制返回 None（允许退出，不提示）。
fn guard_message(guard: &obs::GuardState, action: &str) -> Option<String> {
    match guard {
        obs::GuardState::Idle => None,
        obs::GuardState::Active(phase) => Some(format!(
            "“{action}”已拦截：OBS 录像状态为「{}」，正在录制中，已最小化到托盘，录像继续。\n请先结束录制后再退出 CTF-Astionax中枢。",
            obs::phase_label(phase)
        )),
        obs::GuardState::Busy => Some(format!(
            "“{action}”已拦截：录制操作正在进行中，已最小化到托盘，录像继续。\n请等待当前录制操作结束后再退出 CTF-Astionax中枢。"
        )),
    }
}

/// 录制中拦截退出：隐藏主窗口到托盘，并用非阻塞确认框提示原因；返回 true 表示已拦截。
fn intercept_exit(app: &AppHandle, guard: &obs::GuardState, action: &str) -> bool {
    let Some(message) = guard_message(guard, action) else {
        return false;
    };
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    app.dialog()
        .message(message)
        .title("录像进行中，已拦截退出")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::Ok)
        .show(|_| {});
    true
}
fn storage_default(field: &str) -> Option<PathBuf> {
    let info = local("storage-info", &[]).ok()?;
    info.get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
fn require_local_disk(path: &std::path::Path) -> R<()> {
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请选择本机磁盘".into());
    }
    Ok(())
}
fn boot(app: &AppHandle) -> R<Value> {
    let recording = recording_flag().to_string();
    let v = local("boot-resolve", &[recording])?;
    if v.get("action").and_then(Value::as_str) != Some("open") {
        return Ok(v);
    }
    let (Some(workspace), Some(id)) = (v["workspace"].as_str(), v["workspace_id"].as_str()) else {
        return Ok(json!({
            "state": "error",
            "reason": "invalid",
            "message": "后台返回的启动结果缺少工作区信息",
            "path": v.get("workspace").cloned().unwrap_or(Value::Null),
        }));
    };
    let session = Session {
        id: id.to_owned(),
        root: PathBuf::from(workspace),
    };
    let same = {
        let state = app.state::<State>();
        let current = state.0.lock().map_err(|_| "工作区锁异常")?;
        current.as_ref().filter(|s| s.root == session.root).cloned()
    };
    let hello = match same {
        Some(existing) => request(&existing, "ping", &[]),
        None => connect(app, &session),
    };
    match hello {
        Ok(hello) => {
            *app.state::<State>().0.lock().map_err(|_| "工作区锁异常")? = Some(session);
            Ok(json!({
                "state": "opened",
                "session": hello,
                "workspace": v["workspace"].clone(),
                "created": v["created"].clone(),
                "external": v["external"].clone(),
                "last_contest": v["last_contest"].clone(),
                "notices": v["notices"].clone(),
            }))
        }
        Err(e) => Ok(json!({
            "state": "error",
            "reason": "connect",
            "message": e,
            "path": v["workspace"].clone(),
        })),
    }
}
fn local_open(app: &AppHandle, raw: &str, new: bool) -> R<Value> {
    if raw.is_empty() {
        return Err("请选择工作区目录".into());
    }
    let given = PathBuf::from(raw);
    if !given.is_absolute() {
        return Err("请使用本地磁盘绝对路径".into());
    }
    let target = if new {
        if given.try_exists().map_err(|e| e.to_string())? {
            if !given.is_dir() {
                return Err("目录必须为空".into());
            }
            let empty = fs::read_dir(&given)
                .map_err(|e| e.to_string())?
                .next()
                .is_none();
            if !empty {
                return Err("目录必须为空".into());
            }
            let canonical = given.canonicalize().map_err(|e| e.to_string())?;
            require_local_disk(&canonical)?;
            canonical
        } else {
            let name = given.file_name().ok_or("目录名称无效")?.to_os_string();
            let parent = given
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or("目录名称无效")?;
            let parent = parent
                .canonicalize()
                .map_err(|_| format!("上级目录不存在：{}", parent.display()))?;
            require_local_disk(&parent)?;
            parent.join(name)
        }
    } else {
        let canonical = given
            .canonicalize()
            .map_err(|_| format!("工作区目录不存在：{}", given.display()))?;
        require_local_disk(&canonical)?;
        if !canonical.is_dir() {
            return Err("所选路径不是目录".into());
        }
        canonical
    };
    {
        let state = app.state::<State>();
        let current = state.0.lock().map_err(|_| "工作区锁异常")?;
        if let Some(s) = current.as_ref()
            && s.root != target
        {
            return Err("请先在设置中关闭当前归档后台".into());
        }
    }
    if new {
        response(exe("ccb-archive-cli.exe")?.arg("init").arg(&target))?;
    }
    let root = target.canonicalize().map_err(|e| e.to_string())?;
    require_local_disk(&root)?;
    let marker = fs::read_to_string(root.join(".ccb")).map_err(|_| "目录不是已初始化的工作区")?;
    let id = marker
        .strip_prefix("CCB-LOCAL-ARCHIVE-2\n")
        .and_then(|v| v.strip_suffix('\n'))
        .ok_or("需要带稳定编号的第二版档案，旧档可用命令行读取。")?;
    if id.len() != 32 || !id.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err("工作区编号错误".into());
    }
    let session = Session {
        id: id.to_string(),
        root,
    };
    let hello = connect(app, &session)?;
    let root_text = as_text(session.root.clone())?;
    local("prefs-set-workspace", &[root_text, session.id.clone()])?;
    *app.state::<State>().0.lock().map_err(|_| "工作区锁异常")? = Some(session);
    Ok(hello)
}
fn connect(app: &AppHandle, s: &Session) -> R<Value> {
    let _progress = app.state::<startup::Startup>().start();
    // 用户显式打开/重连会解除先前的关闭标记。
    with_cores(|cores| {
        if cores
            .closed
            .as_ref()
            .is_some_and(|(root, id)| same_path(root, &s.root) && id == &s.id)
        {
            cores.closed = None;
        }
        Ok(())
    })?;
    let hello = session_call(s, "request", "ping", &[], CORE_START_TIMEOUT)?;
    if hello["workspace_id"] != s.id || !same_root(&hello["root"], &s.root) {
        return Err("已打开另一份同编号档案。请先关闭原后台，避免错写副本。".into());
    }
    Ok(hello)
}
/// Windows canonicalize 会加 `\\?\` 前缀：比较根路径时统一去前缀、小写、统一分隔符。
fn same_root(value: &Value, root: &std::path::Path) -> bool {
    let norm = |text: &str| {
        text.strip_prefix(r"\\?\")
            .unwrap_or(text)
            .replace('/', "\\")
            .to_lowercase()
    };
    value
        .as_str()
        .is_some_and(|text| norm(text) == norm(&root.to_string_lossy()))
}
fn folder(p: Option<FilePath>) -> R<Option<PathBuf>> {
    p.map(|v| v.into_path().map_err(|e| e.to_string()))
        .transpose()
}
fn choose(app: &AppHandle, new: bool) -> R<Value> {
    let title = if new {
        "选择新建档案的空目录"
    } else {
        "打开已有工作区"
    };
    let Some(root) = folder(app.dialog().file().set_title(title).blocking_pick_folder())? else {
        return Ok(Value::Null);
    };
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    if !matches!(root.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("请选择本机磁盘".into());
    }
    let state = app.state::<State>();
    let mut current = state.0.lock().map_err(|_| "工作区锁异常")?;
    if let Some(s) = current.as_ref()
        && s.root != root
    {
        return Err("请先在设置中关闭当前归档后台".into());
    }
    if new {
        response(exe("ccb-archive-cli.exe")?.arg("init").arg(&root))?;
    }
    let marker = fs::read_to_string(root.join(".ccb")).map_err(|_| "目录不是已初始化的工作区")?;
    let id = marker
        .strip_prefix("CCB-LOCAL-ARCHIVE-2\n")
        .and_then(|v| v.strip_suffix('\n'))
        .ok_or("需要带稳定编号的第二版档案，旧档可用命令行读取。")?;
    if id.len() != 32 || !id.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err("工作区编号错误".into());
    }
    let session = Session {
        id: id.to_string(),
        root,
    };
    let hello = connect(app, &session)?;
    let root_text = as_text(session.root.clone())?;
    local("prefs-set-workspace", &[root_text, session.id.clone()])?;
    *current = Some(session);
    Ok(hello)
}
fn selected(app: &AppHandle) -> R<Session> {
    app.state::<State>()
        .0
        .lock()
        .map_err(|_| "工作区锁异常")?
        .clone()
        .ok_or("请先打开工作区".into())
}
fn as_text(path: PathBuf) -> R<String> {
    path.into_os_string()
        .into_string()
        .map_err(|_| "路径编码无效".into())
}

fn migrate(app: &AppHandle, op: &str, args: &[String]) -> R<Value> {
    if app
        .state::<State>()
        .0
        .lock()
        .map_err(|_| "工作区锁异常")?
        .is_some()
    {
        return Err("请先关闭归档后台并断开。".into());
    }
    let backup = op == "backup";
    if (backup && !args.is_empty())
        || (!backup
            && (args.len() != 1
                || args[0].len() != 64
                || !args[0].bytes().all(|b| b.is_ascii_hexdigit())))
    {
        return Err("请填写独立保存的 64 位备份摘要".into());
    }
    let pick = |title: &str, default: Option<PathBuf>| -> R<Option<PathBuf>> {
        let mut dialog = app.dialog().file().set_title(title);
        if let Some(dir) = default {
            dialog = dialog.set_directory(dir);
        }
        let Some(p) = folder(dialog.blocking_pick_folder())? else {
            return Ok(None);
        };
        let p = p.canonicalize().map_err(|e| e.to_string())?;
        if !matches!(p.components().next(),Some(std::path::Component::Prefix(pref)) if matches!(pref.kind(),std::path::Prefix::VerbatimDisk(_)))
        {
            return Err("请选择本机目录".into());
        }
        Ok(Some(p))
    };
    let Some(input) = pick(
        if backup {
            "选择已关闭的私人档案工作区"
        } else {
            "选择含 backup.json 的私人备份目录"
        },
        if backup {
            None
        } else {
            storage_default("backups_dir")
        },
    )?
    else {
        return Ok(Value::Null);
    };
    let mut command = exe("ccb-archive-cli.exe")?;
    command.arg(op).arg(input);
    if !backup {
        command.arg(args[0].to_ascii_lowercase());
    }
    if op != "verify-backup" {
        let Some(dir) = pick(
            "选择保存位置，将新建目录，不覆盖现有文件",
            storage_default("backups_dir"),
        )?
        else {
            return Ok(Value::Null);
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        command.arg(dir.join(format!(
            "CCB-{}-{stamp}",
            if backup { "backup" } else { "restored" }
        )));
    }
    response(&mut command)
}
fn recorder_view(health: &R<Value>) -> (&'static str, String) {
    let Ok(v) = health else {
        return ("unchecked", "无法读取录像状态".to_string());
    };
    match v.get("state").and_then(Value::as_str) {
        Some("waiting") => ("running", "等待首帧".to_string()),
        Some("recording") => (
            "running",
            match v.get("remaining_seconds").and_then(Value::as_u64) {
                Some(secs) => format!("正在录制（剩余 {secs} 秒）"),
                None => "正在录制".to_string(),
            },
        ),
        Some("finishing") => ("running", "正在封段".to_string()),
        Some("stopped") => ("unchecked", "录制已结束".to_string()),
        Some("review") => ("unchecked", "录制需要复核".to_string()),
        Some("idle") => ("unchecked", "未在录制".to_string()),
        Some("lost") => ("unchecked", "录像状态信号已过期".to_string()),
        _ => ("unchecked", "录像状态未知".to_string()),
    }
}
fn merge_runtime_status(mut status: Value, ping: Option<R<Value>>, recorder: R<Value>) -> Value {
    let Some(components) = status.get_mut("components").and_then(Value::as_array_mut) else {
        return status;
    };
    for component in components.iter_mut() {
        let id = component
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        match id.as_str() {
            "console" => {
                component["state"] = json!("running");
                component["detail"] = json!("当前窗口");
            }
            "archive" => match ping.as_ref() {
                Some(Ok(hello)) => {
                    let instance = hello
                        .get("instance")
                        .and_then(Value::as_str)
                        .unwrap_or("未知");
                    component["state"] = json!("running");
                    component["detail"] = json!(format!("已连接（实例 {instance}）"));
                }
                Some(Err(_)) => {
                    component["state"] = json!("unresponsive");
                    component["detail"] = json!("归档后台未响应");
                }
                None => {}
            },
            "recorder" => {
                let (state, detail) = recorder_view(&recorder);
                component["state"] = json!(state);
                component["detail"] = json!(detail);
            }
            _ => {}
        }
    }
    status
}
fn local_models_op(op: &str) -> bool {
    matches!(
        op,
        "models-info"
            | "models-save-interface"
            | "models-delete-interface"
            | "models-set-secret"
            | "models-clear-secret"
            | "models-clear-app"
            | "models-preview-apply"
            | "models-apply"
            | "models-binding-set"
            | "models-binding-apply"
            | "models-undo"
            | "models-status"
            | "models-check"
            | "models-duplicates"
            | "models-merge"
            | "models-balance"
            | "billing-overview"
            | "models-probe-batch"
            | "models-check-draft"
            | "console-ai"
            | "adapters-info"
            | "adapters-record"
    )
}
fn local_tool_op(op: &str) -> bool {
    matches!(
        op,
        "knowledge-status"
            | "knowledge-search"
            | "knowledge-read"
            | "web-search"
            | "solved-list"
            | "sandbox-status"
            | "sandbox-prepare"
    )
}
fn local_harness_op(op: &str) -> bool {
    matches!(
        op,
        "harness-tools"
            | "harness-chat"
            | "harness-chat-start"
            | "harness-job-poll"
            | "harness-approve"
            | "harness-cancel"
            | "harness-session-list"
            | "harness-session-delete"
            | "harness-session"
            | "harness-status"
            | "harness-policy-get"
            | "harness-policy-set"
            | "harness-auto-tick"
            | "automation-status"
            | "handoff-ready"
            | "handoff-btfly-start"
            | "settings-list"
            | "settings-set"
            | "skill-list"
            | "skill-load"
            | "skill-save"
            | "experience-list"
            | "experience-search"
            | "experience-save"
            | "automation-get"
            | "automation-set"
            | "platform-info"
            | "platform-test"
            | "platform-save"
            | "platform-sync"
            | "platform-refresh"
            | "platform-check"
            | "platform-status"
            | "platform-blood"
            | "platform-dispatch-btfly"
            | "platform-apply-swarm"
            | "platform-clear-swarm"
            | "control-status"
            | "control-action"
    )
}
fn archive_op_arity(op: &str) -> Option<usize> {
    match op {
        "contest-plan"
        | "observe-state"
        | "observe-pause"
        | "observe-resume"
        | "blood-list"
        | "prepare-overview"
        | "prepare-scaffold"
        | "auto-review-contest"
        | "auto-review-requirements"
        | "collab-pool"
        | "collab-sync"
        | "collab-plan"
        | "collab-schedule" => Some(1),
        "contest-plan-set"
        | "contest-create"
        | "batch-tasks"
        | "batch-attach-dir"
        | "blood-clear"
        | "prepare-contest-create"
        | "auto-review-status"
        | "auto-review-run"
        | "auto-review-audit"
        | "auto-review-requirements-set"
        | "collab-prompt" => Some(2),
        "blood-set" => Some(5),
        "wp-ai" | "collab-human" | "collab-package" | "collab-assign" => Some(3),
        "collab-claim" => Some(4),
        "recovery-summary" | "rebuild" => Some(0),
        _ => None,
    }
}
fn direct_archive_op(op: &str, arg_count: usize) -> R<bool> {
    match archive_op_arity(op) {
        Some(n) if n == arg_count => Ok(true),
        Some(_) => Err("不支持此操作或参数错误".into()),
        None => Ok(false),
    }
}
fn window_hide_args(args: &[String]) -> R<()> {
    if args.is_empty() {
        Ok(())
    } else {
        Err("不支持此操作或参数错误".into())
    }
}
fn hide_main(app: &AppHandle) -> R<Value> {
    let Some(window) = app.get_webview_window("main") else {
        return Err("主窗口尚未创建".into());
    };
    window.hide().map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}
fn operate(app: &AppHandle, op: &str, mut args: Vec<String>) -> R<Value> {
    if op == "startup-status" && args.is_empty() {
        return Ok(app.state::<startup::Startup>().read());
    }
    if op == "window-hide" {
        window_hide_args(&args)?;
        return hide_main(app);
    }
    if matches!(op, "backup" | "restore-backup" | "verify-backup") {
        return migrate(app, op, &args);
    }
    if op == "open" || op == "new" {
        return choose(app, op == "new");
    }
    if matches!(
        op,
        "verify-media" | "verify-export" | "verify-contest" | "verify-logs" | "verify-review"
    ) && args.len() == 1
    {
        let Some(p) = folder(
            app.dialog()
                .file()
                .set_title("选择要核对的本地副本")
                .blocking_pick_folder(),
        )?
        else {
            return Ok(Value::Null);
        };
        return response(exe("ccb-archive-cli.exe")?.arg(op).arg(p).args(args));
    }
    match op {
        "boot" => {
            if !args.is_empty() {
                return Err("不支持此操作或参数错误".into());
            }
            return boot(app);
        }
        "open-workspace" => {
            if args.len() != 1 {
                return Err("不支持此操作或参数错误".into());
            }
            return local_open(app, &args[0], false);
        }
        "new-workspace" => {
            if args.len() != 1 {
                return Err("不支持此操作或参数错误".into());
            }
            return local_open(app, &args[0], true);
        }
        "storage-info" | "storage-reset" | "cache-clean" => {
            if !args.is_empty() {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &[]);
        }
        "env-report" | "env-run" => {
            return local(op, &args);
        }
        "diagnostics-status" | "diagnostics-export" => {
            if args.len() > 1 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        "fs-browse" => {
            if args.len() > 1 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        "fs-mkdir" => {
            if args.len() != 2 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        "runtime-status" => {
            if !args.is_empty() {
                return Err("不支持此操作或参数错误".into());
            }
            let status = local("runtime-status", &[])?;
            let session = app
                .state::<State>()
                .0
                .lock()
                .map_err(|_| "工作区锁异常")?
                .clone();
            let ping = session.as_ref().map(|s| request(s, "ping", &[]));
            let health = recorder::health();
            return Ok(merge_runtime_status(status, ping, health));
        }
        _ if local_models_op(op) => {
            return local(op, &args);
        }
        _ if local_tool_op(op) => {
            if args.len() > 3 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        _ if local_harness_op(op) => {
            if args.len() != 1 {
                return Err("不支持此操作或参数错误".into());
            }
            let s = selected(app)?;
            return local(
                op,
                &[as_text(s.root.clone())?, s.id.clone(), args[0].clone()],
            );
        }
        "storage-set-dir" => {
            if args.len() != 2 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        "migrate-preview" => {
            if args.len() != 1 {
                return Err("不支持此操作或参数错误".into());
            }
            return local(op, &args);
        }
        "migrate-run" => {
            if args.len() != 1 {
                return Err("不支持此操作或参数错误".into());
            }
            if app
                .state::<State>()
                .0
                .lock()
                .map_err(|_| "工作区锁异常")?
                .is_some()
            {
                return Err("请先关闭归档后台并断开。".into());
            }
            args.push(recording_flag().to_string());
            return local(op, &args);
        }
        _ => {}
    }
    let s = selected(app)?;
    if direct_archive_op(op, args.len())? {
        return request(&s, op, &args);
    }
    match (op, args.len()) {
        ("bridge-config", 0) => {
            let mut exe = std::env::current_exe().map_err(|e| e.to_string())?;
            exe.set_file_name("ccb-archive-host.exe");
            return Ok(json!({"mcpServers":{"ccb-archive":{"command":exe,"args":["mcp",s.id]}}}));
        }
        ("bridge-list" | "bridge-events", 0) | ("bridge-revoke", 1) | ("bridge-grant", 2) => (),
        ("reconnect", 0) => return connect(app, &s),
        ("shutdown", 0) => {
            let result = shutdown_session(&s)?;
            *app.state::<State>().0.lock().map_err(|_| "工作区锁异常")? = None;
            return Ok(result);
        }
        ("snapshot" | "ping" | "watch-status" | "preflight", 0)
        | ("unwatch" | "log-sequence" | "log-page", 4)
        | ("inbox" | "contest" | "status" | "snapshot", 2)
        | ("clock" | "profile" | "quota" | "statement", 4)
        | ("file-material" | "unfile" | "budget" | "excerpt" | "withdraw-excerpt", 5)
        | ("wallet" | "equipment", 10)
        | ("task", 4)
        | ("usage-summary" | "preview-contest", 1)
        | ("timeline" | "evidence" | "preview-logs" | "preview-review" | "search-logs", 3) => (),
        ("preview-media", 2) => (),
        ("export-media", 3) => {
            let Some(source) = folder(
                app.dialog()
                    .file()
                    .set_title("选择包含各 CCB-recording 子目录的录像保存位置")
                    .blocking_pick_folder(),
            )?
            else {
                return Ok(Value::Null);
            };
            let Some(dest) = folder(
                app.dialog()
                    .file()
                    .set_title("选择工作区外的私人保存位置，将复制预览中的完整录像片段")
                    .blocking_pick_folder(),
            )?
            else {
                return Ok(Value::Null);
            };
            let stage = request(
                &s,
                "stage-media",
                &[
                    args[0].clone(),
                    args[1].clone(),
                    as_text(dest)?,
                    args[2].clone(),
                ],
            )?;
            let p = stage["stage"].as_str().ok_or("没有取得单题副本")?;
            let sha = stage["task_sha256"].as_str().ok_or("没有取得清单摘要")?;
            return response(
                exe("ccb-archive-cli.exe")?
                    .arg("finish-media")
                    .args([p, sha])
                    .arg(source)
                    .arg(&args[2]),
            )
            .map_err(|e| format!("{e}。未完成的副本请检查 {p}"));
        }
        ("link-video", 6) | ("check-video", 3) => {
            let previous = if op == "check-video" {
                Some(request(&s, "video-index", &args)?)
            } else {
                None
            };
            let Some(dir) = folder(
                app.dialog()
                    .file()
                    .set_title("选择原始 CCB-recording 会话目录，核验所选区间的封存原片")
                    .blocking_pick_folder(),
            )?
            else {
                return Ok(Value::Null);
            };
            let (from, to) = match previous.as_ref() {
                Some(v) => (v["from_us"].to_string(), v["to_us"].to_string()),
                None => (args[2].clone(), args[3].clone()),
            };
            let index = ccb_capture::reference(
                &dir,
                from.parse().map_err(|_| "开始位置无效")?,
                to.parse().map_err(|_| "结束位置无效")?,
            )
            .map_err(|e| e.to_string())?;
            if let Some(v) = previous {
                if v != json!(index) {
                    return Err("该会话或原片与题目中的录像索引不一致".into());
                }
                return Ok(json!({"segments":index.parts.len()}));
            }
            return request(
                &s,
                "recording-index",
                &[
                    args[0].clone(),
                    args[1].clone(),
                    json!(index).to_string(),
                    args[4].clone(),
                    args[5].clone(),
                ],
            );
        }
        ("watch", 4) => {
            let Some(file) = folder(
                app.dialog()
                    .file()
                    .set_title("持续读取此文件直至解除关联或后台退出")
                    .blocking_pick_file(),
            )?
            else {
                return Ok(Value::Null);
            };
            args.push(as_text(file)?);
        }
        ("receive", 2)
        | ("review", 5)
        | ("import", 5)
        | ("import", 6)
        | ("receipt", 6)
        | ("tool-report" | "receipt-proof", 8)
        | ("usage", 4) => {
            let Some(p) = folder(
                app.dialog()
                    .file()
                    .set_title("选择已关闭的本地原件")
                    .blocking_pick_file(),
            )?
            else {
                return Ok(Value::Null);
            };
            if op == "receive" {
                args.push(as_text(p)?);
            } else {
                args.insert(args.len() - 2, as_text(p)?);
            }
        }
        ("bill-file" | "model-csv" | "statement-csv", 2) => {
            let ext = args.pop().ok_or("缺少类型")?;
            if (op != "bill-file" && ext != "csv")
                || !matches!(ext.as_str(), "xlsx" | "csv" | "json")
            {
                return Err("不支持的账单格式".into());
            }
            let mut dialog = app
                .dialog()
                .file()
                .set_title("保存本地用量汇总")
                .set_file_name(if op == "statement-csv" {
                    "账期核对.csv".to_owned()
                } else if op == "model-csv" {
                    "接口与模型明细.csv".to_string()
                } else {
                    format!("本地用量.{ext}")
                })
                .add_filter("用量文件", &[ext.as_str()]);
            if let Some(dir) = storage_default("exports_dir") {
                dialog = dialog.set_directory(dir);
            }
            let Some(p) = folder(dialog.blocking_save_file())? else {
                return Ok(Value::Null);
            };
            if p.extension().and_then(|e| e.to_str()) != Some(&ext) {
                return Err("文件名与选择的格式不符".into());
            }
            args.push(as_text(p)?);
        }
        ("report", 1) | ("wp-file", 3) => {
            let mut dialog = app
                .dialog()
                .file()
                .set_title("另存私人离线快照")
                .set_file_name(if op == "wp-file" {
                    "WP材料核对.html"
                } else {
                    "复核报告.html"
                });
            if let Some(dir) = storage_default("exports_dir") {
                dialog = dialog.set_directory(dir);
            }
            let Some(p) = folder(dialog.blocking_save_file())? else {
                return Ok(Value::Null);
            };
            args.push(as_text(p)?);
        }
        ("export-logs" | "export-review", 4) | ("export-contest", 2) | ("export", 2) => {
            let mut dialog = app.dialog().file().set_title(if op == "export-review" {
                "选择工作区外的位置，将仅保存预览过的文本和清单"
            } else {
                "选择工作区外的父目录，将新建私人副本"
            });
            if let Some(dir) = storage_default("exports_dir") {
                dialog = dialog.set_directory(dir);
            }
            let Some(dir) = folder(dialog.blocking_pick_folder())? else {
                return Ok(Value::Null);
            };
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            args.insert(
                match op {
                    "export" => 2,
                    "export-logs" | "export-review" => 4,
                    _ => 1,
                },
                as_text(dir.join(if op == "export-review" {
                    format!("CCB-review-{stamp}")
                } else {
                    format!("CCB-{stamp}")
                }))?,
            );
        }
        ("handoff-view", 2)
        | ("handoff-config", 6)
        | ("handoff-config", 7)
        | ("handoff-create", 5)
        | ("handoff-dispatch" | "handoff-collect", 4)
        | ("handoff-submit" | "handoff-cancel", 5)
        | ("handoff-token", 2)
        | ("handoff-forget" | "handoff-tick", 1) => (),
        _ => return Err("不支持此操作或参数错误".into()),
    }
    request(&s, op, &args)
}
#[tauri::command]
async fn archive(app: AppHandle, op: String, args: Vec<String>) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || operate(&app, &op, args))
        .await
        .map_err(|e| e.to_string())?
}
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}
/// 旧版录制窗口：由 `--recorder` 启动独立进程（与中控主进程互不依赖），
/// 关闭/重启中控不会终止正在进行的 FFmpeg 录制；此处只负责拉起并读取健康状态。
/// 只读探测：OBS 正在写入本机录像目录（最近 20 秒内有 mp4 更新），用于顶栏录制状态同步。
fn obs_recent_recording() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false; };
    let Some(root) = install_root_of(&exe) else { return false; };
    let recordings = root.join("02-Control").join("recordings");
    let Ok(contests) = fs::read_dir(&recordings) else { return false; };
    let now = std::time::SystemTime::now();
    for c in contests.flatten() {
        let Ok(entries) = fs::read_dir(c.path()) else { continue; };
        for e in entries.flatten() {
            let p = e.path();
            let Ok(meta) = fs::metadata(&p) else { continue; };
            if !meta.is_file() { continue; }
            if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                if let Ok(modified) = meta.modified() {
                    if let Ok(age) = now.duration_since(modified) {
                        if age.as_secs() <= 20 { return true; }
                    }
                }
            }
        }
    }
    false
}

#[tauri::command]
fn recording_panel(open: bool) -> R<Value> {
    if open {
        Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg("--recorder")
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    let health = recorder::health()?;
    if health["state"].as_str() != Some("recording") && obs_recent_recording() {
        return Ok(json!({
            "state": "recording",
            "warning": false,
            "remaining_seconds": null,
            "source": "obs"
        }));
    }
    Ok(health)
}
static SAVE_CLOSE_ACTIVE: AtomicBool = AtomicBool::new(false);

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

/// `current_exe()` 形如 `<root>/02-Control/app/ccb-desktop.exe`，向上 3 级得到 `<root>`。
#[tauri::command]
fn swarm_live_status() -> R<Value> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let root = install_root_of(&exe).ok_or_else(|| "无法定位安装目录".to_string())?;
    let ext = root.join("01-Swarm").join("extension");
    let mut plan_json = json!({});
    if let Ok(text) = fs::read_to_string(ext.join("collab-plan.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            plan_json = json!({
                "phase": v.get("phase").cloned().unwrap_or(Value::Null),
                "stage": v.get("stage").cloned().unwrap_or(Value::Null),
                "stage_label": v.get("stage_label").cloned().unwrap_or(Value::Null),
                "reason": v.get("reason").cloned().unwrap_or(Value::Null),
                "exported_ms": v.get("exported_ms").cloned().unwrap_or(Value::Null),
                "swarm_tasks_count": v.get("swarm_tasks").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                "human_tasks_count": v.get("human_tasks").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                "candidate_queue_count": v.get("candidate_queue").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
                "btfly_active_count": v.get("btfly_active_tasks").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
            });
        }
    }
    let mut traces: Vec<Value> = Vec::new();
    let logs = ext.join("logs");
    if let Ok(rd) = fs::read_dir(&logs) {
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("trace-") || !name.ends_with(".jsonl") {
                continue;
            }
            let meta = fs::metadata(&path).ok();
            let age_s = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .map(|d| d.as_secs())
                .unwrap_or(999_999);
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let data = fs::read_to_string(&path).unwrap_or_default();
            let lines = data.lines().filter(|l| !l.trim().is_empty()).count();
            let last = data
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .and_then(|l| serde_json::from_str::<Value>(l).ok());
            let stem = name
                .trim_start_matches("trace-")
                .trim_end_matches(".jsonl");
            let stem = stem.split("-2026").next().unwrap_or(stem);
            let (task, model) = stem.split_once('-').unwrap_or(("", stem));
            traces.push(json!({
                "task": task,
                "model": model,
                "age_s": age_s,
                "size": size,
                "lines": lines,
                "step": last.as_ref().and_then(|v| v.get("step")).cloned().unwrap_or(Value::Null),
                "last_type": last.as_ref().and_then(|v| v.get("type")).cloned().unwrap_or(Value::Null),
                "tool": last.as_ref().and_then(|v| v.get("tool")).cloned().unwrap_or(Value::Null),
            }));
        }
    }
    traces.sort_by_key(|t| t.get("age_s").and_then(Value::as_u64).unwrap_or(u64::MAX));
    let mut grouped: HashMap<String, Vec<Value>> = HashMap::new();
    for t in &traces {
        let age = t.get("age_s").and_then(Value::as_u64).unwrap_or(u64::MAX);
        let task = t.get("task").and_then(Value::as_str).unwrap_or("").to_string();
        if !task.is_empty() && age <= 300 {
            grouped.entry(task).or_default().push(t.clone());
        }
    }
    let mut active: Vec<Value> = grouped
        .into_iter()
        .map(|(task, ms)| {
            let latest = ms
                .iter()
                .filter_map(|m| m.get("age_s").and_then(Value::as_u64))
                .min()
                .unwrap_or(999_999);
            json!({ "task": task, "latest_age_s": latest, "models": ms })
        })
        .collect();
    active.sort_by_key(|a| a.get("latest_age_s").and_then(Value::as_u64).unwrap_or(u64::MAX));
    let mut platform_json = json!({});
    let settings = root.join("02-Control").join("settings");
    if let Ok(pt) = fs::read_to_string(settings.join("platform.json")) {
        if let Ok(pv) = serde_json::from_str::<Value>(&pt) {
            if let Some(contest) = pv.get("contest").and_then(Value::as_str) {
                let state_path = settings.join("platform").join(format!("state-{contest}.json"));
                if let Ok(st) = fs::read_to_string(state_path) {
                    if let Ok(sv) = serde_json::from_str::<Value>(&st) {
                        let tasks_map = sv.get("tasks").and_then(Value::as_object);
                        if let Some(map) = tasks_map {
                            let total = map.len();
                            let mut solved = 0usize;
                            let mut solved_by_me = 0usize;
                            let mut unsolved: Vec<String> = Vec::new();
                            let mut solved_titles: Vec<String> = Vec::new();
                            let mut recent: Vec<Value> = Vec::new();
                            for (_, t) in map {
                                let title = t.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                                let is_solved = t.get("solved").and_then(Value::as_bool).unwrap_or(false);
                                let by_me = t.get("solved_by_me").and_then(Value::as_bool).unwrap_or(false);
                                if is_solved {
                                    solved += 1;
                                    if by_me { solved_by_me += 1; }
                                    solved_titles.push(title.clone());
                                    recent.push(json!({
                                        "title": title,
                                        "solved_ms": t.get("solved_ms").cloned().unwrap_or(Value::Null),
                                        "by_me": by_me,
                                        "blood": t.get("blood").and_then(|b| b.get("label")).cloned().unwrap_or(Value::Null),
                                    }));
                                } else {
                                    unsolved.push(title);
                                }
                            }
                            recent.sort_by_key(|r| {
                                std::cmp::Reverse(r.get("solved_ms").and_then(Value::as_u64).unwrap_or(0))
                            });
                            recent.truncate(8);
                            platform_json = json!({
                                "total": total,
                                "solved": solved,
                                "solved_by_me": solved_by_me,
                                "unsolved": unsolved,
                                "solved_titles": solved_titles,
                                "recent_solved": recent,
                            });
                        }
                    }
                }
            }
        }
    }
    let mut online_unsolved: Vec<String> = Vec::new();
    let mut offline_unsolved: Vec<String> = Vec::new();
    let mut scene_running: Vec<String> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let bridge_state = std::path::Path::new(&local)
            .join("CCB-ZC")
            .join("platform-bridge")
            .join("state.json");
        if let Ok(txt) = fs::read_to_string(bridge_state) {
            if let Ok(bv) = serde_json::from_str::<Value>(&txt) {
                if let Some(map) = bv.get("challenges").and_then(Value::as_object) {
                    for (_, c) in map {
                        if c.get("solved").and_then(Value::as_bool).unwrap_or(false) {
                            continue;
                        }
                        let title = c.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                        if title.is_empty() { continue; }
                        if c.get("with_scene").and_then(Value::as_bool).unwrap_or(false) {
                            online_unsolved.push(title.clone());
                            if c.get("scene_running").and_then(Value::as_bool).unwrap_or(false) {
                                scene_running.push(title);
                            }
                        } else {
                            offline_unsolved.push(title);
                        }
                    }
                }
            }
        }
    }
    if let Some(obj) = platform_json.as_object_mut() {
        obj.insert("online_unsolved".into(), json!(online_unsolved));
        obj.insert("offline_unsolved".into(), json!(offline_unsolved));
        obj.insert("scene_running".into(), json!(scene_running));
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(json!({
        "ok": true,
        "as_of_ms": now_ms,
        "plan": plan_json,
        "active": active,
        "traces": traces,
        "platform": platform_json,
        "solved_flags": ext.join("solved-flags.jsonl").is_file(),
    }))
}

fn install_root_of(exe: &Path) -> Option<PathBuf> {
    if !exe.is_file() {
        return None;
    }
    let root = exe.parent()?.parent()?.parent()?;
    (!root.as_os_str().is_empty()).then(|| root.to_path_buf())
}

fn save_close_log(root: &Path, text: &str) {
    use std::io::Write;
    let dir = root.join("02-Control").join("logs");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("save-close.log"))
    {
        let _ = writeln!(file, "[{}] {text}", unix_ms());
    }
}

fn unfinished_contests(snapshot: &Value) -> Vec<String> {
    snapshot
        .get("contests")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|c| c.get("ended_ms").is_none_or(Value::is_null))
                .filter_map(|c| c.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn preflight_ok(v: &Value) -> bool {
    v["write_ok"].as_bool() == Some(true)
        && v["index_ok"].as_bool() == Some(true)
        && v["staging"].as_u64() == Some(0)
}

fn issues_text(v: &Value) -> String {
    match v.get("issues") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item.as_str() {
                Some(text) => text.to_string(),
                None => item.to_string(),
            })
            .collect::<Vec<_>>()
            .join("；"),
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn ps_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn ps_dir(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let mut lowered = text.strip_prefix(r"\\?\").unwrap_or(&text).to_lowercase();
    if !lowered.ends_with('\\') {
        lowered.push('\\');
    }
    lowered
}

fn stop_script(dirs: &[PathBuf], needles: &[(&str, &str)], self_pid: u32) -> String {
    let dirs: Vec<String> = dirs.iter().map(|dir| ps_quote(&ps_dir(dir))).collect();
    let mut needle_texts = Vec::new();
    let mut needle_procs = Vec::new();
    for (needle, process) in needles {
        needle_texts.push(ps_quote(&needle.to_lowercase()));
        needle_procs.push(ps_quote(&process.to_lowercase()));
    }
    let mut script = String::new();
    script.push_str("$ErrorActionPreference = 'SilentlyContinue'\n");
    script.push_str("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n");
    script.push_str(&format!("$selfId = {self_pid}\n"));
    script.push_str(&format!("$dirs = @({})\n", dirs.join(",")));
    script.push_str(&format!("$needleTexts = @({})\n", needle_texts.join(",")));
    script.push_str(&format!("$needleProcs = @({})\n", needle_procs.join(",")));
    script.push_str(
        r#"Get-CimInstance Win32_Process | ForEach-Object {
  $procId = [int]$_.ProcessId
  if ($procId -eq $PID -or $procId -eq $selfId) { return }
  $name = ''
  if ($_.Name) { $name = $_.Name.ToString().ToLowerInvariant() }
  $exe = ''
  if ($_.ExecutablePath) { $exe = $_.ExecutablePath.ToString().Replace('/', '\').ToLowerInvariant() }
  $cmd = ''
  if ($_.CommandLine) { $cmd = $_.CommandLine.ToString().ToLowerInvariant() }
  $hit = $false
  foreach ($dir in $dirs) {
    if ($dir -and $exe.StartsWith($dir)) { $hit = $true; break }
  }
  if (-not $hit) {
    for ($i = 0; $i -lt $needleTexts.Count; $i++) {
      $needle = $needleTexts[$i]
      $want = $needleProcs[$i]
      if ($needle -and $cmd.Contains($needle) -and ($want -eq '' -or $name -eq $want)) { $hit = $true; break }
    }
  }
  if ($hit) {
    try {
      Stop-Process -Id $procId -Force -ErrorAction Stop
      [Console]::Out.WriteLine("$procId`t$($_.Name)")
    } catch {
    }
  }
}
"#,
    );
    script
}

fn parse_stop_lines(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_start_matches('\u{feff}').trim();
            if line.is_empty() {
                return None;
            }
            let (pid, name) = line.split_once('\t')?;
            let (pid, name) = (pid.trim(), name.trim());
            if pid.is_empty() || name.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(format!("{name}({pid})"))
        })
        .collect()
}

fn run_stop_script(path: &Path) -> R<Vec<String>> {
    use std::io::Read;
    let mut child = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(path)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动进程终止脚本：{e}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "进程终止脚本输出通道未连接".to_string())?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("等待进程终止脚本失败：{e}"));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("进程终止脚本超时（30 秒）".into());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("读取进程终止脚本结果失败：{e}"))?;
    let stdout_bytes = reader.join().unwrap_or_default();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = stderr.trim().chars().take(200).collect();
        return Err(format!("进程终止脚本失败：{detail}"));
    }
    Ok(parse_stop_lines(&String::from_utf8_lossy(&stdout_bytes)))
}

fn stop_processes(dirs: &[PathBuf], needles: &[(&str, &str)]) -> R<Vec<String>> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let script = stop_script(dirs, needles, std::process::id());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ccb-stop-{}-{}-{seq}.ps1",
        std::process::id(),
        unix_ms()
    ));
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    fs::write(&path, bytes).map_err(|e| format!("无法写入进程终止脚本：{e}"))?;
    let result = run_stop_script(&path);
    let _ = fs::remove_file(&path);
    result
}

fn cancel_save_close(
    root: &Path,
    app: &AppHandle,
    session: Option<&Session>,
    paused: &[String],
    reason: &str,
) -> bool {
    save_close_log(root, &format!("已取消关闭：{reason}"));
    if let Some(s) = session {
        for id in paused {
            match request(s, "observe-resume", std::slice::from_ref(id)) {
                Ok(_) => save_close_log(root, &format!("已恢复观察：{id}")),
                Err(e) => save_close_log(root, &format!("恢复观察失败：{id}（{e}）")),
            }
        }
    }
    show(app);
    false
}

fn save_close(app: &AppHandle) -> bool {
    let Some(root) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(install_root_of)
    else {
        show(app);
        return false;
    };
    let log = |text: &str| save_close_log(&root, text);
    log("开始保存并关闭");
    let session = {
        let state = app.state::<State>();
        match state.0.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => return cancel_save_close(&root, app, None, &[], "工作区锁异常"),
        }
    };

    // 1. 暂停观察（所有未结束赛事）
    let mut paused: Vec<String> = Vec::new();
    match session.as_ref() {
        Some(s) => match request(s, "snapshot", &[]) {
            Ok(snapshot) => {
                let ids = unfinished_contests(&snapshot);
                if ids.is_empty() {
                    log("暂停观察：无未结束赛事");
                }
                for id in ids {
                    match request(s, "observe-pause", std::slice::from_ref(&id)) {
                        Ok(_) => paused.push(id),
                        Err(e) => {
                            return cancel_save_close(
                                &root,
                                app,
                                session.as_ref(),
                                &paused,
                                &format!("暂停观察失败（赛事 {id}）：{e}"),
                            );
                        }
                    }
                }
                if !paused.is_empty() {
                    log(&format!("已暂停观察赛事：{}", paused.join("、")));
                }
            }
            Err(e) => {
                return cancel_save_close(
                    &root,
                    app,
                    session.as_ref(),
                    &paused,
                    &format!("读取快照失败：{e}"),
                );
            }
        },
        None => log("未连接档案后台，跳过暂停观察"),
    }

    // 2. 停止录像并等待封段
    let health = recorder::health();
    let active = health
        .as_ref()
        .ok()
        .and_then(|v| v["state"].as_str())
        .is_some_and(recorder_running);
    if active {
        let current = health
            .as_ref()
            .ok()
            .and_then(|v| v["state"].as_str())
            .unwrap_or("unknown");
        log(&format!("停止录像并等待封段（当前状态：{current}）"));
        if let Err(e) = recorder::request_stop() {
            log(&format!("写入停止录像信号失败：{e}"));
        }
        let started = Instant::now();
        loop {
            let state = match recorder::health() {
                Ok(v) => v["state"].as_str().unwrap_or("unknown").to_string(),
                Err(e) => {
                    if started.elapsed() >= Duration::from_secs(45) {
                        return cancel_save_close(
                            &root,
                            app,
                            session.as_ref(),
                            &paused,
                            &format!("录像仍在封段，已取消关闭（状态读取失败：{e}）"),
                        );
                    }
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            if !recorder_running(&state) {
                log(&format!("录像已停止，最终状态：{state}"));
                break;
            }
            if started.elapsed() >= Duration::from_secs(45) {
                return cancel_save_close(
                    &root,
                    app,
                    session.as_ref(),
                    &paused,
                    "录像仍在封段，已取消关闭",
                );
            }
            thread::sleep(Duration::from_millis(500));
        }
    } else {
        match &health {
            Ok(v) => log(&format!(
                "录像未在运行（状态：{}），跳过停止",
                v["state"].as_str().unwrap_or("unknown")
            )),
            Err(e) => log(&format!("无法读取录像状态（{e}），跳过停止")),
        }
    }

    // 3. 重建索引、预检并保存进度，通知档案后台停止
    match session.as_ref() {
        Some(s) => {
            match request(s, "rebuild", &[]) {
                Ok(v) => log(&format!("重建索引完成：{v}")),
                Err(e) => {
                    return cancel_save_close(
                        &root,
                        app,
                        session.as_ref(),
                        &paused,
                        &format!("重建索引失败：{e}"),
                    );
                }
            }
            match request(s, "preflight", &[]) {
                Ok(v) => {
                    if !preflight_ok(&v) {
                        let issues = issues_text(&v);
                        let detail = if issues.is_empty() {
                            "未返回具体问题".to_string()
                        } else {
                            issues
                        };
                        return cancel_save_close(
                            &root,
                            app,
                            session.as_ref(),
                            &paused,
                            &format!("预检未通过：{detail}"),
                        );
                    }
                    log(&format!(
                        "进度已保存并检查通过（任务 {}，记录 {}）",
                        v["tasks"], v["records"]
                    ));
                }
                Err(e) => {
                    return cancel_save_close(
                        &root,
                        app,
                        session.as_ref(),
                        &paused,
                        &format!("预检失败：{e}"),
                    );
                }
            }
            match shutdown_session(s) {
                Ok(v) => {
                    log(&format!("已通知档案后台停止：{v}"));
                    let state = app.state::<State>();
                    if let Ok(mut slot) = state.0.lock() {
                        *slot = None;
                    }
                }
                Err(e) => log(&format!("关闭档案后台失败：{e}（继续清理残留进程）")),
            }
        }
        None => log("未连接档案后台，跳过重建索引与预检"),
    }

    // 4. 关闭蜂群
    let swarm = root.join("01-Swarm").join("extension");
    if swarm.is_dir() {
        match stop_processes(&[swarm], &[("启动蜂群.cmd", "cmd.exe")]) {
            Ok(list) if list.is_empty() => log("关闭蜂群：无运行中进程"),
            Ok(list) => log(&format!("关闭蜂群：已终止 {}", list.join("、"))),
            Err(e) => log(&format!("关闭蜂群失败：{e}")),
        }
    } else {
        log("未发现蜂群目录，跳过");
    }

    // 5. 关闭 BTFLy
    let btfly = root.join("03-BTFly").join("application");
    if btfly.is_dir() {
        match stop_processes(&[btfly], &[]) {
            Ok(list) if list.is_empty() => log("关闭 BTFLy：无运行中进程"),
            Ok(list) => log(&format!("关闭 BTFLy：已终止 {}", list.join("、"))),
            Err(e) => log(&format!("关闭 BTFLy 失败：{e}")),
        }
    } else {
        log("未发现 BTFLy 目录，跳过");
    }

    // 6. 清理中控台残留进程：旧 `--recorder` 录制窗口是独立进程，正在录制/等待/收尾时不得终止，
    //    否则「保存并关闭」会中断录像；仅在空闲/无状态时清理残留界面进程。
    let app_dir = root.join("02-Control").join("app");
    if app_dir.is_dir() {
        let legacy_state = recorder::health()
            .ok()
            .and_then(|v| v["state"].as_str().map(str::to_string));
        if !legacy_recorder_can_terminate(legacy_state.as_deref()) {
            log("旧录制窗口仍在录制：保留 --recorder 进程，录像继续");
        } else {
            match stop_processes(&[app_dir], &[("--recorder", "ccb-desktop.exe")]) {
                Ok(list) if list.is_empty() => log("清理中控台残留进程：无残留进程"),
                Ok(list) => log(&format!("清理中控台残留进程：已终止 {}", list.join("、"))),
                Err(e) => log(&format!("清理中控台残留进程失败：{e}")),
            }
        }
    }
    log("保存并关闭完成");
    true
}

fn deps_component(
    id: &str,
    label: &str,
    ok: bool,
    path: &Path,
    missing: Vec<String>,
    hint: &str,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "ok": ok,
        "path": path.to_string_lossy(),
        "missing": missing,
        "hint": hint,
    })
}

/// 本机安装包优先级：根目录 `04-Setup/Setup.exe`（完整安装器，自带修复组件，无需联网），
/// 其次根目录 `CTF-Astionax-Setup-*.exe`（多个取最新修改的一个）。
fn find_local_installer(root: &Path) -> Value {
    let setup = root.join("04-Setup").join("Setup.exe");
    if setup.is_file() {
        return json!({
            "path": setup.to_string_lossy(),
            "found": true,
            "source": "04-Setup/Setup.exe",
        });
    }
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(rd) = fs::read_dir(root) {
        for entry in rd.filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_lowercase();
            if (lower.starts_with("ctf-astionax-setup-")
                || lower.starts_with("ctf-astionax中枢-setup-")
                || lower.starts_with("astionax中枢-setup-"))
                && lower.ends_with(".exe")
            {
                let modified = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(t, _)| modified > *t) {
                    best = Some((modified, path));
                }
            }
        }
    }
    if let Some((_, path)) = best {
        return json!({
            "path": path.to_string_lossy(),
            "found": true,
            "source": "root",
        });
    }
    json!({"path": Value::Null, "found": false, "source": "none"})
}

/// 独立分发环境检查：仅按安装根目录（由可执行文件位置推导）检查文件是否存在，
/// 不读取 .env 内容、不返回任何密钥；本地路径只回给本机 UI，不写日志。
fn deps_status_at(root: &Path) -> Value {
    let swarm_dir = root.join("01-Swarm").join("extension");
    let swarm_entry = swarm_dir.join("启动蜂群.cmd");
    let swarm_env = swarm_dir.join(".env");
    let mut swarm_missing = Vec::new();
    if !swarm_entry.is_file() {
        swarm_missing.push("01-Swarm/extension/启动蜂群.cmd".to_string());
    }
    if !swarm_env.is_file() {
        swarm_missing.push("01-Swarm/extension/.env".to_string());
    }
    let swarm = deps_component(
        "swarm",
        "蜂群扩展（01-Swarm）",
        swarm_missing.is_empty(),
        &swarm_dir,
        swarm_missing,
        "重新运行本机安装包的“蜂群”组件，或在 01-Swarm/extension 补回启动入口与 .env 配置",
    );

    let py_candidates = [
        swarm_dir.join(".venv").join("Scripts").join("python.exe"),
        swarm_dir.join("pyvenv").join("Scripts").join("python.exe"),
        root.join("04-Setup")
            .join("runtime")
            .join("python")
            .join("python.exe"),
    ];
    let py_found = py_candidates.iter().find(|p| p.is_file());
    let py_path = py_found
        .cloned()
        .unwrap_or_else(|| py_candidates[0].clone());
    let python_env = deps_component(
        "python_env",
        "蜂群 Python 环境",
        py_found.is_some(),
        &py_path,
        if py_found.is_some() {
            Vec::new()
        } else {
            vec![
                "01-Swarm/extension/.venv/Scripts/python.exe 或 01-Swarm/extension/pyvenv/Scripts/python.exe 或 04-Setup/runtime/python/python.exe"
                    .to_string(),
            ]
        },
        "重新运行本机安装包，或在 01-Swarm/extension 中重建虚拟环境 / 确认 04-Setup/runtime/python 存在",
    );

    let runtime_dir = root.join("04-Setup").join("runtime");
    let runtime_py = runtime_dir.join("python").join("python.exe");
    let mut runtime_missing = Vec::new();
    if !runtime_py.is_file() {
        runtime_missing.push("04-Setup/runtime/python/python.exe".to_string());
    }
    let runtime = deps_component(
        "runtime",
        "运行环境（04-Setup/runtime）",
        runtime_missing.is_empty(),
        &runtime_dir,
        runtime_missing,
        "将完整安装包放入安装目录后执行一键修复",
    );

    let app_dir = root.join("03-BTFly").join("application");
    let env_in_app = app_dir.join("config").join(".env");
    let env_beside = root.join("03-BTFly").join("config").join(".env");
    let mut btfly_missing = Vec::new();
    if !app_dir.join("CTF-BTFly.exe").is_file() {
        btfly_missing.push("CTF-BTFly.exe".to_string());
    }
    if !app_dir.join("ctfagent-daemon.exe").is_file() {
        btfly_missing.push("ctfagent-daemon.exe".to_string());
    }
    if !env_in_app.is_file() && !env_beside.is_file() {
        btfly_missing.push("config/.env".to_string());
    }
    let btfly = deps_component(
        "btfly",
        "BTFLy（03-BTFly）",
        btfly_missing.is_empty(),
        &app_dir,
        btfly_missing,
        "重新运行本机安装包修复 BTFLy 应用与 config/.env 配置",
    );

    let control_dir = root.join("02-Control").join("app");
    let mut control_missing = Vec::new();
    for name in ["ccb-desktop.exe", "ccb-archive-host.exe"] {
        if !control_dir.join(name).is_file() {
            control_missing.push(name.to_string());
        }
    }
    let control = deps_component(
        "control",
        "中控台（02-Control）",
        control_missing.is_empty(),
        &control_dir,
        control_missing,
        "重新解压完整分发目录或运行本机安装包修复中控台",
    );

    let components = vec![swarm, python_env, runtime, btfly, control];
    let ready = components.iter().all(|c| c["ok"].as_bool() == Some(true));
    let installer = find_local_installer(root);
    let found = installer["found"].as_bool() == Some(true);
    let message = if ready {
        "独立分发环境完整：蜂群、Python 环境、运行环境与 BTFLy 均已就绪".to_string()
    } else if found {
        "发现缺失组件，可使用本机安装包一键修复（不会联网下载）".to_string()
    } else {
        "缺少组件且未找到本机安装包：请将完整安装包（04-Setup/Setup.exe 或 CTF-Astionax中枢-Setup-*.exe）放入安装目录后重试"
            .to_string()
    };
    json!({
        "ok": true,
        "root": root.to_string_lossy(),
        "ready": ready,
        "checked_ms": unix_ms() as u64,
        "components": components,
        "installer": installer,
        "repair_available": found,
        "message": message,
    })
}

/// 一键修复：只启动安装目录里已有的本机安装包（`--target <root> --no-pause`，不传 --launch），
/// dry_run 只返回计划；找不到安装包时明确报错，不伪造下载成功。
fn deps_repair_at(root: &Path, dry_run: bool) -> R<Value> {
    let installer = find_local_installer(root);
    if installer["found"].as_bool() != Some(true) {
        return Err(
            "未找到本机安装包：请将完整安装包（04-Setup/Setup.exe 或 CTF-Astionax中枢-Setup-*.exe）放入安装目录后重试"
                .into(),
        );
    }
    let path = installer["path"].as_str().unwrap_or("").to_string();
    let args = vec![
        "--target".to_string(),
        root.to_string_lossy().to_string(),
        "--no-pause".to_string(),
    ];
    if dry_run {
        return Ok(json!({
            "ok": true,
            "launched": false,
            "dry_run": true,
            "installer": installer,
            "args": args,
            "message": "预演：未启动安装程序，仅返回修复计划",
        }));
    }
    let mut cmd = Command::new(&path);
    cmd.args(&args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000);
    let child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本机安装包 {path}：{e}"))?;
    let pid = child.id();
    Ok(json!({
        "ok": true,
        "launched": true,
        "dry_run": false,
        "installer": installer,
        "args": args,
        "pid": pid,
        "message": "已启动本机安装包，请等待修复完成后重新检查",
    }))
}

fn current_install_root() -> R<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径：{e}"))?;
    install_root_of(&exe).ok_or_else(|| {
        "无法定位安装根目录：请从安装目录中的 02-Control/app 运行 CTF-Astionax中枢".to_string()
    })
}

/// 独立分发环境检查命令：返回根目录、各组件就绪情况与本机安装包位置（不返回任何密钥）。
#[tauri::command]
async fn deps_status() -> R<Value> {
    tauri::async_runtime::spawn_blocking(|| match current_install_root() {
        Ok(root) => Ok(deps_status_at(&root)),
        Err(e) => Ok(json!({
            "ok": false,
            "root": Value::Null,
            "ready": false,
            "checked_ms": unix_ms() as u64,
            "components": [],
            "installer": {"path": Value::Null, "found": false, "source": "none"},
            "repair_available": false,
            "message": e,
        })),
    })
    .await
    .map_err(|e| format!("环境检查任务异常：{e}"))?
}

/// 一键安装/修复缺失组件：异步启动本机安装包，不阻塞 UI；dry_run 只返回计划。
#[tauri::command]
async fn deps_repair(dry_run: Option<bool>) -> R<Value> {
    let dry = dry_run.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let root = current_install_root()?;
        deps_repair_at(&root, dry)
    })
    .await
    .map_err(|e| format!("环境修复任务异常：{e}"))?
}

/// 中枢内嵌 `<video>` 回放用的本地只读媒体协议名（Windows 下由 WebView2 映射为 http://ccbmedia.localhost/<path>）。
const MEDIA_SCHEME: &str = "ccbmedia";
/// 单次 Range 响应最多读取 1 MiB，避免把整段录制成片一次性读入内存。
const MEDIA_CHUNK_MAX: u64 = 1024 * 1024;

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `convertFileSrc` 会 encodeURIComponent 整个路径，这里做对应的百分号解码（不把 `+` 当空格）。
fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 只允许视频扩展名：录制成片为 mp4（hybrid_mp4），旧录像/测试片可能为 mkv 等。
fn media_content_type(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp4") | Some("m4v") => Some("video/mp4"),
        Some("mkv") => Some("video/x-matroska"),
        Some("webm") => Some("video/webm"),
        Some("mov") => Some("video/quicktime"),
        Some("avi") => Some("video/x-msvideo"),
        Some("ts") => Some("video/mp2t"),
        Some("flv") => Some("video/x-flv"),
        _ => None,
    }
}

/// 解析单段 `Range: bytes=start-end | start- | -suffix`；多段或非法返回 None。
fn parse_byte_range(header: &str, len: u64) -> Option<(u64, u64)> {
    if len == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = len.saturating_sub(suffix);
        return Some((start, len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= len {
        return None;
    }
    let end = if end_s.is_empty() {
        len - 1
    } else {
        end_s.parse::<u64>().ok()?.min(len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

/// 处理 `ccbmedia://`（Windows 为 http://ccbmedia.localhost/）请求：仅绝对路径的视频文件，
/// 支持 Range（206 + Content-Range，单次最多 1 MiB），供中枢内 `<video>` 播放与拖动进度。
fn media_protocol_response(
    request: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    use tauri::http::{Response, StatusCode, header};
    let fail = |code: StatusCode| {
        Response::builder()
            .status(code)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Vec::new())
            .unwrap_or_else(|_| Response::new(Vec::new()))
    };
    let raw = request.uri().path().trim_start_matches('/');
    let path = PathBuf::from(percent_decode_utf8(raw));
    let Some(mime) = media_content_type(&path) else {
        return fail(StatusCode::FORBIDDEN);
    };
    if !path.is_absolute() {
        return fail(StatusCode::FORBIDDEN);
    }
    let Ok(meta) = fs::metadata(&path) else {
        return fail(StatusCode::NOT_FOUND);
    };
    if !meta.is_file() {
        return fail(StatusCode::NOT_FOUND);
    }
    let len = meta.len();
    if len == 0 {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header("Access-Control-Allow-Origin", "*")
            .body(Vec::new())
            .unwrap_or_else(|_| Response::new(Vec::new()));
    }
    let range_header = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (start, mut end, partial) = match range_header.as_deref() {
        Some(h) => match parse_byte_range(h, len) {
            Some((s, e)) => (s, e, true),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                    .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(Vec::new())
                    .unwrap_or_else(|_| Response::new(Vec::new()));
            }
        },
        None => (0, len - 1, false),
    };
    if end > start + (MEDIA_CHUNK_MAX - 1) {
        end = start + (MEDIA_CHUNK_MAX - 1);
    }
    let nbytes = end - start + 1;
    let Ok(mut file) = fs::File::open(&path) else {
        return fail(StatusCode::NOT_FOUND);
    };
    let mut buf = vec![0u8; nbytes as usize];
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut buf).is_err() {
        return fail(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let mut builder = Response::builder()
        .status(if partial || nbytes < len {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, nbytes)
        .header("Access-Control-Allow-Origin", "*")
        .header(
            "Access-Control-Expose-Headers",
            "content-range, content-length, accept-ranges",
        );
    if partial || nbytes < len {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
    }
    builder
        .body(buf)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// 校验系统播放器目标：绝对路径、视频扩展名、存在且为文件。
fn system_player_target(raw: &str) -> R<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("缺少要打开的文件路径".into());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("只允许用系统播放器打开绝对路径".into());
    }
    if trimmed.contains('"')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains('\0')
    {
        return Err("文件路径包含非法字符".into());
    }
    if media_content_type(&path).is_none() {
        return Err("只允许打开视频文件（mp4/mkv/webm/mov/avi/ts/flv）".into());
    }
    let meta = fs::metadata(&path).map_err(|_| format!("文件不存在：{}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("不是文件：{}", path.display()));
    }
    Ok(path)
}

/// 用系统默认播放器打开录制成片：直接 ShellExecuteW("open")，不经 cmd `start`（避免引号转义与
/// cmd 的“无效的注册表值”弹窗）；失败时把 ShellExecute 错误原样返回，前端提示改用中枢内回放。
#[tauri::command]
fn open_system_player(path: String) -> R<Value> {
    let path = system_player_target(&path)?;
    obs::shell_execute_open(&path)?;
    Ok(json!({"opened": true, "path": path.to_string_lossy()}))
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--recorder") {
        // 旧录制窗口以独立进程运行：与中控主进程无父子依赖，中控关闭/重启不会终止其录制。
        recorder::run();
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol(MEDIA_SCHEME, |_ctx, request| {
            media_protocol_response(&request)
        })
        .manage(State::default())
        .manage(obs::ObsState::default())
        .manage(startup::Startup::default())
        .invoke_handler(tauri::generate_handler![
            archive,
            recording_panel,
            swarm_live_status,
            deps_status,
            deps_repair,
            obs::obs_op,
            open_system_player,
            connector::connector_login_open,
            connector::connector_password_login,
            connector::connector_session_status,
            connector::connector_session_clear,
            connector::connector_capture,
            updater::update_check,
            updater::update_download,
            updater::update_install,
            updater::update_open_release
        ])
        .setup(|app| {
            let _ = APP_HANDLE.set(app.handle().clone());
            let open = MenuItem::with_id(app, "open", "打开 CTF-Astionax中枢", true, None::<&str>)?;
            let save_close_item =
                MenuItem::with_id(app, "save_close", "保存并关闭", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出界面，保留后台", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &save_close_item, &quit])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().ok_or("缺少托盘图标")?.clone())
                .tooltip("CTF-Astionax中枢")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "open" => show(app),
                    "save_close" => {
                        let guard = obs::guard_state(app);
                        if close_action_for(&guard) == CloseAction::HideToTray {
                            intercept_exit(app, &guard, "保存并关闭");
                            return;
                        }
                        if SAVE_CLOSE_ACTIVE
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            return;
                        }
                        let app = app.clone();
                        thread::spawn(move || {
                            if save_close(&app) {
                                app.exit(0);
                            } else {
                                SAVE_CLOSE_ACTIVE.store(false, Ordering::Release);
                            }
                        });
                    }
                    "quit" => {
                        let guard = obs::guard_state(app);
                        if close_action_for(&guard) == CloseAction::HideToTray {
                            intercept_exit(app, &guard, "退出界面，保留后台");
                            return;
                        }
                        app.exit(0);
                    }
                    _ => (),
                })
                .on_tray_icon_event(|tray, e| {
                    if matches!(
                        e,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        show(tray.app_handle());
                    }
                })
                .build(app)?;
            // 自动值守已迁入常驻的归档后台（archive-host Ticker），
            // 桌面界面退出/隐藏到托盘不再中断平台自动拉题与自动交接。
            Ok(())
        })
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                // 仅主窗口关闭时走录制护栏；平台登录等独立窗口允许正常关闭。
                if w.label() == "main" {
                    let app = w.app_handle();
                    let guard = obs::guard_state(app);
                    match close_action_for(&guard) {
                        CloseAction::HideToTray => {
                            // 录制中：拦截关闭，默认最小化隐藏到托盘并提示
                            api.prevent_close();
                            let _ = intercept_exit(app, &guard, "关闭窗口");
                        }
                        CloseAction::AllowExit => {} // 非录制：正常关闭退出
                    }
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("无法启动 CTF-Astionax中枢");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_status() -> Value {
        json!({
            "checked_ms": 1,
            "components": [
                {"id": "console", "state": "installed", "detail": "已安装（未验证运行）"},
                {"id": "archive", "state": "installed", "detail": "已安装（未验证运行）"},
                {"id": "btfly", "state": "offline", "detail": "守护端口无响应"},
                {"id": "recorder", "state": "unchecked", "detail": "由中控台核验"}
            ]
        })
    }

    #[test]
    fn runtime_status_merge_overlays_process_state() {
        let merged = merge_runtime_status(
            local_status(),
            Some(Ok(json!({"instance": "abc123", "online": true}))),
            Ok(json!({"state": "recording", "remaining_seconds": 55, "warning": false})),
        );
        let c = merged["components"].as_array().unwrap();
        assert_eq!(c[0]["state"], "running");
        assert_eq!(c[0]["detail"], "当前窗口");
        assert_eq!(c[1]["state"], "running");
        assert_eq!(c[1]["detail"], "已连接（实例 abc123）");
        assert_eq!(c[2]["state"], "offline");
        assert_eq!(c[3]["state"], "running");
        assert!(
            c[3]["detail"]
                .as_str()
                .unwrap()
                .contains("正在录制（剩余 55 秒）")
        );
    }

    #[test]
    fn runtime_status_merge_maps_failures_and_inactive_recorder() {
        let merged = merge_runtime_status(
            local_status(),
            Some(Err("未响应".into())),
            Ok(json!({"state": "idle"})),
        );
        let c = merged["components"].as_array().unwrap();
        assert_eq!(c[1]["state"], "unresponsive");
        assert_eq!(c[3]["state"], "unchecked");
        assert_eq!(c[3]["detail"], "未在录制");

        // 未打开工作区时没有可探测的后台：保留 local 结果
        let merged = merge_runtime_status(local_status(), None, Err("bad".into()));
        let c = merged["components"].as_array().unwrap();
        assert_eq!(c[1]["state"], "installed");
        assert_eq!(c[3]["state"], "unchecked");
        assert_eq!(c[3]["detail"], "无法读取录像状态");

        for (phase, state, detail) in [
            ("waiting", "running", "等待首帧"),
            ("recording", "running", "正在录制"),
            ("finishing", "running", "正在封段"),
            ("stopped", "unchecked", "录制已结束"),
            ("review", "unchecked", "录制需要复核"),
            ("idle", "unchecked", "未在录制"),
            ("lost", "unchecked", "录像状态信号已过期"),
            ("unknown", "unchecked", "录像状态未知"),
            ("weird", "unchecked", "录像状态未知"),
        ] {
            let merged = merge_runtime_status(local_status(), None, Ok(json!({"state": phase})));
            let recorder = &merged["components"][3];
            assert_eq!(recorder["state"], state, "{phase}");
            assert_eq!(recorder["detail"], detail, "{phase}");
        }
    }

    #[test]
    fn legacy_recorder_can_terminate_only_when_not_recording() {
        for active in ["waiting", "recording", "finishing"] {
            assert!(
                !legacy_recorder_can_terminate(Some(active)),
                "旧录制状态 {active} 时保存并关闭不得终止 --recorder 进程"
            );
        }
        for idle in ["idle", "stopped", "expired", ""] {
            assert!(
                legacy_recorder_can_terminate(Some(idle)),
                "旧录制空闲状态 {idle} 时允许清理残留界面进程"
            );
        }
        assert!(
            legacy_recorder_can_terminate(None),
            "无健康状态时应允许清理残留"
        );
    }

    #[test]
    fn close_guard_blocks_recording_and_allows_idle_exit() {
        for phase in [
            "preview",
            "testing",
            "tested",
            "starting",
            "recording",
            "stopping",
        ] {
            let guard = obs::GuardState::Active(phase.to_string());
            assert_eq!(close_action_for(&guard), CloseAction::HideToTray, "{phase}");
            let msg = guard_message(&guard, "关闭窗口").expect("录制中应给出拦截提示");
            assert!(msg.contains("拦截") && msg.contains("关闭窗口"), "{msg}");
            assert!(msg.contains(obs::phase_label(phase)), "{msg}");
            assert!(msg.contains("最小化到托盘"), "{msg}");
        }
        for phase in ["idle", "stopped", "error"] {
            assert!(!obs::phase_active(phase), "{phase}");
            assert_eq!(
                close_action_for(&obs::GuardState::Idle),
                CloseAction::AllowExit
            );
            assert!(guard_message(&obs::GuardState::Idle, "关闭窗口").is_none());
        }
        // 录制操作持有状态锁时按录制中处理
        assert_eq!(
            close_action_for(&obs::GuardState::Busy),
            CloseAction::HideToTray
        );
        assert!(
            guard_message(&obs::GuardState::Busy, "退出界面，保留后台")
                .unwrap()
                .contains("拦截")
        );
        // 托盘其它菜单文字同样适用
        let recording = obs::GuardState::Active("recording".into());
        assert!(
            guard_message(&recording, "保存并关闭")
                .unwrap()
                .contains("正式录制中")
        );
    }

    #[test]
    fn batch05_ops_and_models_clear_app_are_routed() {
        assert!(local_models_op("models-clear-app"));
        assert!(local_models_op("models-info"));
        assert!(local_models_op("console-ai"));
        assert!(local_models_op("billing-overview"));
        assert!(!local_models_op("snapshot"));
        for op in [
            "harness-tools",
            "harness-chat",
            "harness-approve",
            "harness-cancel",
            "harness-session-list",
            "harness-session",
            "harness-status",
            "harness-policy-get",
            "harness-policy-set",
            "harness-auto-tick",
            "settings-list",
            "settings-set",
            "skill-list",
            "skill-load",
            "skill-save",
            "experience-list",
            "experience-search",
            "experience-save",
            "automation-get",
            "automation-set",
        ] {
            assert!(local_harness_op(op), "{op}");
        }
        assert!(!local_harness_op("snapshot"));
        assert!(!local_harness_op("models-info"));
        assert!(!local_harness_op("harness-tool"));
        assert!(!local_harness_op("settings"));
        assert!(!local_harness_op("skill-delete"));
        assert!(!local_harness_op("experience-candidates"));
        assert!(!local_harness_op("automation"));
        assert!(!local_harness_op("harness-auto"));
        for (op, n) in [
            ("contest-plan", 1),
            ("contest-plan-set", 2),
            ("contest-create", 2),
            ("observe-state", 1),
            ("observe-pause", 1),
            ("observe-resume", 1),
            ("recovery-summary", 0),
            ("batch-tasks", 2),
        ] {
            assert_eq!(direct_archive_op(op, n), Ok(true), "{op}");
            assert!(direct_archive_op(op, n + 1).is_err(), "{op}");
        }
        for (op, n) in [
            ("batch-attach-dir", 2),
            ("blood-list", 1),
            ("blood-set", 5),
            ("blood-clear", 2),
            ("wp-ai", 3),
            ("rebuild", 0),
        ] {
            assert_eq!(direct_archive_op(op, n), Ok(true), "{op}");
            assert!(direct_archive_op(op, n + 1).is_err(), "{op}");
            assert!(archive_op_arity(op) == Some(n), "{op}");
        }
        assert_eq!(direct_archive_op("snapshot", 0), Ok(false));
        assert!(window_hide_args(&[]).is_ok());
        assert!(window_hide_args(&["extra".to_owned()]).is_err());
    }

    #[test]
    fn install_root_of_needs_three_levels_and_existing_exe() {
        let base = std::env::temp_dir().join(format!(
            "ccb-install-root-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let root = base.join("CCB-Test-Root");
        let app_dir = root.join("02-Control").join("app");
        fs::create_dir_all(&app_dir).unwrap();
        let exe = app_dir.join("ccb-desktop.exe");
        fs::write(&exe, b"").unwrap();
        assert_eq!(install_root_of(&exe), Some(root.clone()));
        assert_eq!(install_root_of(&app_dir.join("missing.exe")), None);
        assert_eq!(install_root_of(Path::new("ccb-desktop.exe")), None);
        assert_eq!(install_root_of(&base), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ps_quote_escapes_single_quotes() {
        assert_eq!(ps_quote("plain"), "'plain'");
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert_eq!(ps_quote("中文'路径'"), "'中文''路径'''");
    }

    #[test]
    fn stop_script_normalizes_dirs_and_carries_needles() {
        let dirs = vec![
            PathBuf::from(r"C:\中文 路径\蜂群"),
            PathBuf::from(r"C:\It's O'Clock\app"),
            PathBuf::from("C:/Mixed/Case/App"),
        ];
        let script = stop_script(
            &dirs,
            &[
                ("启动蜂群.cmd", "CMD.EXE"),
                ("--recorder", "ccb-desktop.exe"),
            ],
            4321,
        );
        assert!(script.contains(r"'c:\中文 路径\蜂群\'"));
        assert!(script.contains(r"'c:\it''s o''clock\app\'"));
        assert!(script.contains(r"'c:\mixed\case\app\'"));
        assert!(script.contains("'启动蜂群.cmd'"));
        assert!(script.contains("'cmd.exe'"));
        assert!(script.contains("'--recorder'"));
        assert!(script.contains("'ccb-desktop.exe'"));
        assert!(script.contains("$selfId = 4321"));
        assert!(script.contains("$PID"));
        assert!(script.contains("Win32_Process"));
        assert!(script.contains("Stop-Process"));
    }

    #[test]
    fn parse_stop_lines_handles_tabs_blank_and_malformed_lines() {
        let output = "\u{feff}123\tpython.exe\r\n\r\nbadline\n\t\n456\t\n789\tcmd.exe\nabc\tx.exe\n900\tctf agent.exe\n";
        assert_eq!(
            parse_stop_lines(output),
            vec!["python.exe(123)", "cmd.exe(789)", "ctf agent.exe(900)"]
        );
        assert!(parse_stop_lines("").is_empty());
    }

    #[test]
    fn save_close_log_creates_and_appends_timestamped_lines() {
        let base = std::env::temp_dir().join(format!(
            "ccb-saveclose-log-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        save_close_log(&base, "first");
        save_close_log(&base, "second");
        let text = fs::read_to_string(base.join("02-Control").join("logs").join("save-close.log"))
            .unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("] first"), "{:?}", lines[0]);
        assert!(lines[1].ends_with("] second"), "{:?}", lines[1]);
        let stamp = lines[0]
            .strip_prefix('[')
            .unwrap()
            .split(']')
            .next()
            .unwrap();
        assert!(stamp.bytes().all(|b| b.is_ascii_digit()));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn unfinished_contests_and_preflight_gate() {
        let snapshot = json!({
            "contests": [
                {"id": "c1", "ended_ms": null},
                {"id": "c2", "ended_ms": 123},
                {"id": "c3"},
                {"ended_ms": null},
                {"id": "c4", "ended_ms": null}
            ]
        });
        assert_eq!(unfinished_contests(&snapshot), vec!["c1", "c3", "c4"]);
        assert!(unfinished_contests(&json!({})).is_empty());
        assert!(preflight_ok(
            &json!({"write_ok": true, "index_ok": true, "staging": 0})
        ));
        assert!(!preflight_ok(
            &json!({"write_ok": true, "index_ok": true, "staging": 1})
        ));
        assert!(!preflight_ok(
            &json!({"write_ok": false, "index_ok": true, "staging": 0})
        ));
        assert!(!preflight_ok(
            &json!({"write_ok": true, "index_ok": null, "staging": 0})
        ));
        assert_eq!(issues_text(&json!({"issues": ["甲", "乙"]})), "甲；乙");
        assert_eq!(issues_text(&json!({"issues": "丙"})), "丙");
        assert_eq!(issues_text(&json!({})), "");
    }

    #[test]
    fn stop_processes_terminates_process_in_target_directory() {
        let dir = std::env::temp_dir().join(format!("ccb-saveclose-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        let source = Path::new(r"C:\Windows\System32\ping.exe");
        let copied = dir.join("ccb-test-ping.exe");
        fs::copy(source, &copied).unwrap();
        let mut child = Command::new(&copied)
            .args(["-n", "300", "127.0.0.1"])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(300));
        let result = stop_processes(std::slice::from_ref(&dir), &[]);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut exited = false;
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&dir);
        let list = result.unwrap();
        assert!(
            list.iter().any(|row| row.contains("ccb-test-ping.exe")),
            "{list:?}"
        );
        assert!(exited, "子进程未被终止");
    }

    #[test]
    fn deps_status_reports_missing_components_and_never_leaks_env_values() {
        let root = std::env::temp_dir().join(format!(
            "ccb-deps-status-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let v = deps_status_at(&root);
        assert_eq!(v["ok"], true);
        assert_eq!(v["ready"], false);
        assert_eq!(v["repair_available"], false);
        assert_eq!(v["installer"]["found"], false);
        let ids: Vec<&str> = v["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["swarm", "python_env", "runtime", "btfly", "control"]
        );
        for c in v["components"].as_array().unwrap() {
            assert_eq!(c["ok"], false, "{c}");
            assert!(!c["missing"].as_array().unwrap().is_empty(), "{c}");
        }
        assert!(v["message"].as_str().unwrap().contains("未找到本机安装包"));

        let files = [
            "01-Swarm/extension/启动蜂群.cmd",
            "01-Swarm/extension/.env",
            "01-Swarm/extension/.venv/Scripts/python.exe",
            "04-Setup/runtime/python/python.exe",
            "03-BTFly/application/CTF-BTFly.exe",
            "03-BTFly/application/ctfagent-daemon.exe",
            "03-BTFly/config/.env",
            "02-Control/app/ccb-desktop.exe",
            "02-Control/app/ccb-archive-host.exe",
        ];
        for rel in files {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            let body = if rel.ends_with(".env") {
                "SECRET_TOKEN=must-not-leak-dummy"
            } else {
                "dummy"
            };
            fs::write(&p, body).unwrap();
        }
        let v = deps_status_at(&root);
        assert_eq!(v["ready"], true, "{v}");
        for c in v["components"].as_array().unwrap() {
            assert_eq!(c["ok"], true, "{c}");
            assert!(c["missing"].as_array().unwrap().is_empty());
        }
        assert!(v["message"].as_str().unwrap().contains("完整"));
        let text = v.to_string();
        assert!(!text.contains("must-not-leak-dummy"));
        assert!(!text.contains("SECRET_TOKEN"));

        // pyvenv 备用路径同样被识别
        fs::remove_dir_all(root.join("01-Swarm/extension/.venv")).unwrap();
        let pyvenv = root.join("01-Swarm/extension/pyvenv/Scripts/python.exe");
        fs::create_dir_all(pyvenv.parent().unwrap()).unwrap();
        fs::write(&pyvenv, "dummy").unwrap();
        let v = deps_status_at(&root);
        let py = v["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "python_env")
            .unwrap();
        assert_eq!(py["ok"], true);
        assert!(
            py["path"]
                .as_str()
                .unwrap()
                .replace('\\', "/")
                .ends_with("01-Swarm/extension/pyvenv/Scripts/python.exe")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deps_status_prefers_setup_exe_and_falls_back_to_root_installer() {
        let root = std::env::temp_dir().join(format!(
            "ccb-deps-installer-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let setup = root.join("04-Setup").join("Setup.exe");
        fs::create_dir_all(setup.parent().unwrap()).unwrap();
        fs::write(&setup, b"MZ").unwrap();
        fs::write(root.join("CTF-Astionax中枢-Setup-2026.12.1.exe"), b"MZ").unwrap();
        let inst = find_local_installer(&root);
        assert_eq!(inst["found"], true);
        assert_eq!(inst["source"], "04-Setup/Setup.exe");
        assert!(
            inst["path"]
                .as_str()
                .unwrap()
                .replace('\\', "/")
                .ends_with("04-Setup/Setup.exe")
        );
        fs::remove_file(&setup).unwrap();
        let inst = find_local_installer(&root);
        assert_eq!(inst["found"], true);
        assert_eq!(inst["source"], "root");
        assert!(
            inst["path"]
                .as_str()
                .unwrap()
                .contains("CTF-Astionax中枢-Setup-2026.12.1.exe")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deps_repair_dry_run_plans_args_and_missing_installer_errors() {
        let root = std::env::temp_dir().join(format!(
            "ccb-deps-repair-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let err = deps_repair_at(&root, true).unwrap_err();
        assert!(err.contains("未找到本机安装包"), "{err}");
        assert!(err.contains("04-Setup/Setup.exe"), "{err}");
        let err = deps_repair_at(&root, false).unwrap_err();
        assert!(err.contains("未找到本机安装包"), "{err}");

        let setup = root.join("04-Setup").join("Setup.exe");
        fs::create_dir_all(setup.parent().unwrap()).unwrap();
        fs::write(&setup, b"MZ").unwrap();
        let plan = deps_repair_at(&root, true).unwrap(); // dry_run 只返回计划，不启动安装器
        assert_eq!(plan["ok"], true);
        assert_eq!(plan["launched"], false);
        assert_eq!(plan["dry_run"], true);
        assert_eq!(plan["installer"]["source"], "04-Setup/Setup.exe");
        let args: Vec<&str> = plan["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(args[0], "--target");
        assert_eq!(Path::new(args[1]), root.as_path());
        assert_eq!(&args[2..], &["--no-pause"]);
        let _ = fs::remove_dir_all(&root);
    }

    fn encode_uri_component(s: &str) -> String {
        let mut out = String::new();
        for b in s.as_bytes() {
            match b {
                b'A'..=b'Z'
                | b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'_'
                | b'.'
                | b'!'
                | b'~'
                | b'*'
                | b'\''
                | b'('
                | b')' => out.push(*b as char),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }

    fn media_req(uri: &str, range: Option<&str>) -> tauri::http::Request<Vec<u8>> {
        let mut b = tauri::http::Request::builder().uri(uri);
        if let Some(r) = range {
            b = b.header("range", r);
        }
        b.body(Vec::new()).unwrap()
    }

    #[test]
    fn percent_decode_handles_convert_file_src_paths() {
        assert_eq!(
            percent_decode_utf8("C%3A%5CUsers%5C%E4%B8%AD%E6%96%87%20a+b.mp4"),
            "C:\\Users\\中文 a+b.mp4"
        );
        assert_eq!(percent_decode_utf8("plain.mp4"), "plain.mp4");
        assert_eq!(percent_decode_utf8("bad%2"), "bad%2");
    }

    #[test]
    fn media_protocol_serves_video_ranges_and_rejects_other_paths() {
        let dir = std::env::temp_dir().join(format!("ccb-media-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("录像 01.mp4");
        let data: Vec<u8> = (0..2000u32).map(|i| (i % 251) as u8).collect();
        fs::write(&mp4, &data).unwrap();
        let txt = dir.join("secret.txt");
        fs::write(&txt, b"secret").unwrap();
        let uri = format!(
            "http://ccbmedia.localhost/{}",
            encode_uri_component(&mp4.to_string_lossy())
        );

        let full = media_protocol_response(&media_req(&uri, None));
        assert_eq!(full.status(), 200);
        assert_eq!(
            full.headers()["content-type"].to_str().unwrap(),
            "video/mp4"
        );
        assert_eq!(full.headers()["accept-ranges"].to_str().unwrap(), "bytes");
        assert_eq!(full.body().as_slice(), data.as_slice());

        let r1 = media_protocol_response(&media_req(&uri, Some("bytes=0-9")));
        assert_eq!(r1.status(), 206);
        assert_eq!(
            r1.headers()["content-range"].to_str().unwrap(),
            "bytes 0-9/2000"
        );
        assert_eq!(r1.body().as_slice(), &data[..10]);

        let r2 = media_protocol_response(&media_req(&uri, Some("bytes=100-")));
        assert_eq!(r2.status(), 206);
        assert_eq!(r2.body().len(), 1900);
        assert_eq!(r2.body().as_slice(), &data[100..]);

        let r3 = media_protocol_response(&media_req(&uri, Some("bytes=-5")));
        assert_eq!(r3.status(), 206);
        assert_eq!(r3.body().as_slice(), &data[1995..]);

        let r4 = media_protocol_response(&media_req(&uri, Some("bytes=9999-")));
        assert_eq!(r4.status(), 416);
        assert_eq!(
            r4.headers()["content-range"].to_str().unwrap(),
            "bytes */2000"
        );

        let other = format!(
            "http://ccbmedia.localhost/{}",
            encode_uri_component(&txt.to_string_lossy())
        );
        assert_eq!(
            media_protocol_response(&media_req(&other, None)).status(),
            403
        );
        let missing = format!(
            "http://ccbmedia.localhost/{}",
            encode_uri_component(&dir.join("nope.mp4").to_string_lossy())
        );
        assert_eq!(
            media_protocol_response(&media_req(&missing, None)).status(),
            404
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_protocol_caps_large_ranges_to_one_chunk() {
        let dir = std::env::temp_dir().join(format!("ccb-media-chunk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("big.mp4");
        let total = MEDIA_CHUNK_MAX + 100;
        fs::write(&mp4, vec![7u8; total as usize]).unwrap();
        let uri = format!(
            "http://ccbmedia.localhost/{}",
            encode_uri_component(&mp4.to_string_lossy())
        );
        let r = media_protocol_response(&media_req(&uri, Some("bytes=0-")));
        assert_eq!(r.status(), 206);
        assert_eq!(r.body().len() as u64, MEDIA_CHUNK_MAX);
        assert_eq!(
            r.headers()["content-range"].to_str().unwrap(),
            format!("bytes 0-{}/{}", MEDIA_CHUNK_MAX - 1, total)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_player_target_validates_path_and_rejects_bad_input() {
        let dir = std::env::temp_dir().join(format!("ccb-open-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("测试 成片.mp4");
        fs::write(&mp4, b"fake").unwrap();
        let p = system_player_target(&mp4.to_string_lossy()).unwrap();
        assert_eq!(p, mp4);
        assert!(system_player_target("").is_err());
        assert!(system_player_target("relative\\a.mp4").is_err());
        assert!(system_player_target(&dir.join("no.mp4").to_string_lossy()).is_err());
        let txt = dir.join("a.txt");
        fs::write(&txt, b"x").unwrap();
        assert!(
            system_player_target(&txt.to_string_lossy())
                .unwrap_err()
                .contains("视频")
        );
        assert!(system_player_target(&format!("{}\" & calc", mp4.to_string_lossy())).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
