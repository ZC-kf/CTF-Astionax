//! 流式对话任务：后台线程执行、事件轮询、原生工具调用与审批。
//!
//! 旧同步路径 `agent::chat` 保持不变；本模块提供 `harness-chat-start` 与 `harness-job-poll`。
use crate::agent;
use crate::model_stream::{self, Protocol, StreamSink};
use crate::store;
use crate::tools::{self, Host, Workspace};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const MAX_TEXT_CHARS: usize = 4000;
const MAX_STEPS_CAP: u64 = 12;
const MAX_ACTIONS_PER_STEP: usize = 4;
/// 单步原生工具调用的硬上限：超过部分不再回传 assistant tool_calls，防止滥用。
const MAX_NATIVE_CALLS_PER_STEP: usize = 12;
/// 超出执行上限但仍保留在历史中的工具调用，返回给模型的明确结果。
const SKIPPED_CALL_RESULT: &str = "未执行：单步工具调用过多，请分步继续";
const CTX_MAX_BYTES: usize = 24 * 1024;
const TOOL_RESULT_MAX_CHARS: usize = 1200;
const TRANSCRIPT_MAX_ITEMS: usize = 12;
const TRANSCRIPT_ITEM_CHARS: usize = 500;
const RULES_MAX_CHARS: usize = 4000;
const MAX_POLL_EVENTS: usize = 200;
const JOB_ID_MAX_CHARS: usize = 64;
const SUGGESTIONS_MAX_TOTAL: usize = 8;

pub const APPROVAL_CONFIRM: &str = "confirm";
pub const APPROVAL_AUTO: &str = "auto";

/// 原生系统提示词：说明能力边界、审批与安全约束。
pub const STREAM_SYSTEM_PROMPT: &str = "你是中控台内置 Agent，可查询、操作并设置整个比赛系统（赛事、题目、材料、复核、交接、自动化、技能与经验）。\n你可以直接调用提供的工具（原生函数调用）；也可以只输出一个 JSON 对象作为动作：{\"say\":\"给用户看的中文简短回复\",\"done\":true|false,\"actions\":[{\"tool\":\"工具名\",\"args\":{...}}],\"ask\":\"可选提问\"}。\n规则：\n1. 只能使用已提供的工具或上下文列出的工具，不得编造工具、参数或结果。\n2. 不得读取密钥、令牌或账号凭据，不得输出本机绝对路径。\n3. T2 动作会进入人工确认，不要假装已执行；T3 与未知工具永远不允许。\n4. 拿不准时先用只读工具查询；信息不足时向用户确认提问。\n5. 需要多步时先调用少量工具（单步最多 4 个），拿到工具结果后再决定下一步。\n6. 需要结束或回答时直接用中文回复，不要输出 JSON。\n7. 需要时可调用 suggest_actions 提供 1–4 个快捷建议（label 及可选 prompt/tool/args/page/tab）。";

// ---------------------------------------------------------------------------
// 审批判定
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGate {
    Execute,
    Pending,
    Deny,
}

/// 审批纯函数：T0/T1 直接执行；T2 在 auto 或策略已允许时执行，否则等待确认；T3/未知永拒。
pub fn gate_tool(tier: Option<&str>, approval: &str, policy_allowed: bool) -> ToolGate {
    match tier {
        Some("T0") | Some("T1") => ToolGate::Execute,
        Some("T2") => {
            if approval == APPROVAL_AUTO || policy_allowed {
                ToolGate::Execute
            } else {
                ToolGate::Pending
            }
        }
        _ => ToolGate::Deny,
    }
}

// ---------------------------------------------------------------------------
// 路径与校验
// ---------------------------------------------------------------------------

fn jobs_dir(layout: &Layout) -> PathBuf {
    store::harness_dir(layout).join("jobs")
}

fn job_log_path(layout: &Layout, job: &str) -> PathBuf {
    jobs_dir(layout).join(format!("{job}.jsonl"))
}

fn job_meta_path(layout: &Layout, job: &str) -> PathBuf {
    jobs_dir(layout).join(format!("{job}.json"))
}

fn job_input_path(layout: &Layout, job: &str) -> PathBuf {
    jobs_dir(layout).join(format!("{job}.input.json"))
}

#[derive(Default, Clone)]
struct CachedJobLog {
    /// 已解析到的字节偏移（总在完整行边界上；尾部不完整行留待下次补齐）。
    offset: u64,
    /// 文件开头指纹：文件被重写/截断时据此重置缓存。
    prefix: Vec<u8>,
    events: Vec<Value>,
}

fn job_log_cache() -> &'static Mutex<HashMap<PathBuf, CachedJobLog>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedJobLog>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 增量读取任务事件日志（R3 热路径）：只解析新追加的完整行，避免每次轮询重读重解析整个 JSONL。
/// 文件被截断/重写（长度回退或开头指纹变化）或删除时自动重置，语义与 `store::read_jsonl` 一致。
fn read_job_events(path: &Path) -> Vec<Value> {
    let Ok(bytes) = fs::read(path) else {
        if let Ok(mut cache) = job_log_cache().lock() {
            cache.remove(path);
        }
        return vec![];
    };
    let prefix = bytes[..bytes.len().min(64)].to_vec();
    let mut cache = match job_log_cache().lock() {
        Ok(cache) => cache,
        Err(_) => return store::read_jsonl(path),
    };
    if cache.len() > 64 && !cache.contains_key(path) {
        cache.clear();
    }
    let mut entry = cache.remove(path).unwrap_or_default();
    if entry.offset as usize > bytes.len() || entry.prefix != prefix {
        entry = CachedJobLog {
            prefix: prefix.clone(),
            ..Default::default()
        };
    }
    if entry.offset == 0 {
        entry.events.clear();
    }
    let mut pos = entry.offset as usize;
    while pos < bytes.len() {
        let Some(idx) = bytes[pos..].iter().position(|b| *b == b'\n') else {
            // 末尾尚无换行：若已是完整 JSON 则先解析（与 read_jsonl 对齐），否则留待下次。
            if let Ok(value) = serde_json::from_slice::<Value>(&bytes[pos..]) {
                entry.events.push(value);
                pos = bytes.len();
            }
            break;
        };
        let end = pos + idx;
        if end > pos
            && let Ok(value) = serde_json::from_slice::<Value>(&bytes[pos..end])
        {
            entry.events.push(value);
        }
        pos = end + 1;
    }
    entry.offset = pos as u64;
    let events = entry.events.clone();
    cache.insert(path.to_path_buf(), entry);
    events
}

/// 常驻流式任务池（R3）：在 core-serve / serve 这类长驻 archive-host 进程内，用持久工作线程承接
/// `harness-chat-start`，避免每个对话任务都 spawn 一个新的 `harness-job-worker` 进程。
/// 短命的 local-request / CLI 路径仍回退到独立 worker 进程，语义不变。
#[derive(Clone)]
struct PoolJob {
    layout: Layout,
    secret_dir: PathBuf,
    root: PathBuf,
    workspace_id: String,
    job: String,
    session: String,
    text: String,
    approval: String,
    max_steps: u64,
    archive: Option<Arc<ccb_archive::Archive>>,
    archive_lock: Option<Arc<Mutex<()>>>,
}

struct WorkerPool {
    tx: Sender<PoolJob>,
}

fn execute_pool_job(job: PoolJob) {
    let host = Host {
        layout: &job.layout,
        secret_dir: &job.secret_dir,
        root: &job.root,
        workspace_id: &job.workspace_id,
        archive: job.archive.clone(),
        archive_lock: job.archive_lock.clone(),
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_job(
            &host,
            &job.job,
            &job.session,
            &job.text,
            &job.approval,
            job.max_steps,
            true,
        );
    }));
    if outcome.is_err() {
        mark_job_failed(&job.layout, &job.job, &job.session, "任务执行异常");
    }
}

fn worker_pool() -> Option<&'static WorkerPool> {
    static POOL: OnceLock<Option<WorkerPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        const WORKERS: usize = 4;
        let (tx, rx) = mpsc::channel::<PoolJob>();
        let rx = Arc::new(Mutex::new(rx));
        let mut started = 0usize;
        for idx in 0..WORKERS {
            let rx = rx.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("ccb-stream-worker-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let guard = match rx.lock() {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                            match guard.recv() {
                                Ok(job) => job,
                                Err(_) => return,
                            }
                        };
                        execute_pool_job(job);
                    }
                });
            if spawned.is_err() {
                break;
            }
            started += 1;
        }
        if started == 0 {
            None
        } else {
            Some(WorkerPool { tx })
        }
    })
    .as_ref()
}

/// 是否处于长驻 archive-host 进程（core-serve / serve）；只有这里才复用常驻 worker 线程池。
fn can_use_worker_pool() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let is_host = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|n| n.starts_with("ccb-archive-host"));
    if !is_host {
        return false;
    }
    matches!(
        std::env::args().nth(1).as_deref(),
        Some("core-serve") | Some("serve")
    )
}

/// archive-host 每次 `local-request` 都是短命进程，线程会在响应返回后随进程退出；
/// 因此生产路径下由 start() spawn 独立的 `harness-job-worker` 进程执行任务。
/// 该入口由 archive-host 在 `harness-job-worker <job>` 模式下调用。
pub fn worker(job: &str) -> ccb_archive::Result<()> {
    if !valid_job_id(job) {
        return Err("任务编号无效".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("无法定位任务执行程序：{e}"))?;
    let layout = Layout::resolve(&exe);
    let meta_path = job_meta_path(&layout, job);
    let meta_session = store::read_json(&meta_path)
        .and_then(|m| m.get("session").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    let secret_dir = match ccb_archive::models::default_secret_dir() {
        Ok(dir) => dir,
        Err(e) => {
            mark_job_failed(
                &layout,
                job,
                &meta_session,
                &format!("无法读取凭据目录：{e}"),
            );
            return Ok(());
        }
    };
    let input_path = job_input_path(&layout, job);
    let Some(input) = store::read_json(&input_path) else {
        mark_job_failed(&layout, job, &meta_session, "任务输入不存在或已过期");
        return Ok(());
    };
    let session = input["session"].as_str().unwrap_or("").to_string();
    let text = input["text"].as_str().unwrap_or("").to_string();
    let approval = input["approval"]
        .as_str()
        .unwrap_or(APPROVAL_CONFIRM)
        .to_string();
    let max_steps = input["max_steps"]
        .as_u64()
        .unwrap_or(6)
        .clamp(1, MAX_STEPS_CAP);
    let root = PathBuf::from(input["root"].as_str().unwrap_or(""));
    let workspace_id = input["workspace_id"].as_str().unwrap_or("").to_string();
    if session.is_empty() || text.is_empty() || workspace_id.is_empty() {
        let _ = fs::remove_file(&input_path);
        mark_job_failed(&layout, job, &meta_session, "任务输入不完整");
        return Ok(());
    }
    let host = Host {
        layout: &layout,
        secret_dir: &secret_dir,
        root: &root,
        workspace_id: &workspace_id,
        archive: None,
        archive_lock: None,
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_job(&host, job, &session, &text, &approval, max_steps, false);
    }));
    if outcome.is_err() {
        mark_job_failed(&layout, job, &session, "任务执行异常");
    }
    let _ = fs::remove_file(&input_path);
    Ok(())
}

fn session_path(layout: &Layout, id: &str) -> PathBuf {
    store::sessions_dir(layout).join(format!("{id}.jsonl"))
}

fn cancel_path(layout: &Layout, id: &str) -> PathBuf {
    store::sessions_dir(layout).join(format!("{id}.cancel"))
}

/// 任务编号仅允许小写字母、数字、`-`、`_`，长度 ≤ 64，防止路径注入。
pub fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= JOB_ID_MAX_CHARS
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn consume_cancel_file(path: &Path) -> bool {
    if path.is_file() {
        let _ = fs::remove_file(path);
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------------------
// 任务启动与轮询
// ---------------------------------------------------------------------------

pub fn start(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let words = text.chars().count();
    if words == 0 {
        return Err("消息不能为空".into());
    }
    if words > MAX_TEXT_CHARS {
        return Err("消息过长（最多 4000 字）".into());
    }
    // 与旧同步 harness-chat 对齐：用户以「记住/以后/纠正」开头的消息生成候选经验，
    // 流式路径此前漏掉这一步，会导致界面渠道记住的偏好不落经验库。
    if let Some(lesson) = crate::agent::extract_correction(&text) {
        crate::agent::add_candidate(host.layout, &lesson)?;
    }
    if let Some(value) = payload.get("max_steps")
        && !value.is_null()
        && value.as_u64().is_none()
    {
        return Err("max_steps 必须为整数".into());
    }
    let automation = store::read_automation(host.layout);
    let max_steps = payload
        .get("max_steps")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, MAX_STEPS_CAP))
        .unwrap_or_else(|| {
            automation["max_steps"]
                .as_u64()
                .unwrap_or(6)
                .clamp(1, MAX_STEPS_CAP)
        });
    let approval = match payload.get("approval") {
        None | Some(Value::Null) => APPROVAL_CONFIRM.to_string(),
        Some(Value::String(s)) => match s.trim() {
            APPROVAL_CONFIRM => APPROVAL_CONFIRM.to_string(),
            APPROVAL_AUTO => APPROVAL_AUTO.to_string(),
            _ => return Err("approval 只能为 confirm 或 auto".into()),
        },
        Some(_) => return Err("approval 只能为 confirm 或 auto".into()),
    };
    let now = store::now_ms();
    let session = match payload
        .get("session")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => {
            if !store::valid_session_id(id) {
                return Err("会话编号无效".into());
            }
            if session_path(host.layout, id).is_file() {
                id.to_string()
            } else {
                store::session_id_at(now)
            }
        }
        None => store::session_id_at(now),
    };
    let rand = store::random_hex();
    let suffix = &rand[..6.min(rand.len())];
    let job = format!("j{now}{suffix}");
    fs::create_dir_all(jobs_dir(host.layout)).map_err(|e| format!("无法创建任务目录：{e}"))?;
    let log_path = job_log_path(host.layout, &job);
    fs::write(&log_path, b"").map_err(|e| format!("无法创建任务日志：{e}"))?;
    store::write_json(
        &job_meta_path(host.layout, &job),
        &json!({
            "state": "running",
            "session": session,
            "job": job,
            "created_ms": now,
            "approval": approval,
        }),
    )?;
    agent::push_event(host.layout, &session, json!({"type": "user", "text": text}))?;

    // R3 长驻内核路径：先把任务投递到进程内常驻 worker 线程池（无逐任务进程 spawn）。
    if can_use_worker_pool()
        && let Some(pool) = worker_pool()
    {
        let queued = pool.tx.send(PoolJob {
            layout: host.layout.clone(),
            secret_dir: host.secret_dir.to_path_buf(),
            root: host.root.to_path_buf(),
            workspace_id: host.workspace_id.to_string(),
            job: job.clone(),
            session: session.clone(),
            text: text.clone(),
            approval: approval.clone(),
            max_steps,
            archive: host.archive.clone(),
            archive_lock: host.archive_lock.clone(),
        });
        if queued.is_ok() {
            return Ok(json!({"ok": true, "job": job, "session": session}));
        }
    }

    // 短命 host / CLI 路径：archive-host 的 local-request 进程在返回后会立即退出，后台线程会被带走。
    // 这里启动独立的 ccb-archive-host.exe harness-job-worker 进程执行任务；测试二进制仍走线程。
    let is_archive_host = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
        })
        .is_some_and(|n| n.starts_with("ccb-archive-host"));
    if is_archive_host {
        let input_path = job_input_path(host.layout, &job);
        let input = json!({
            "job": job,
            "session": session,
            "text": text,
            "approval": approval,
            "max_steps": max_steps,
            "root": host.root.to_string_lossy(),
            "workspace_id": host.workspace_id,
        });
        if let Err(e) = store::write_json(&input_path, &input) {
            mark_job_failed(
                host.layout,
                &job,
                &session,
                &format!("无法写入任务输入：{e}"),
            );
            return Err(format!("无法写入任务输入：{e}").into());
        }
        let exe = std::env::current_exe().map_err(|e| format!("无法定位任务执行程序：{e}"))?;
        let spawned = Command::new(exe)
            .args(["harness-job-worker", &job])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn();
        match spawned {
            Ok(_) => return Ok(json!({"ok": true, "job": job, "session": session})),
            Err(e) => {
                let _ = fs::remove_file(&input_path);
                mark_job_failed(
                    host.layout,
                    &job,
                    &session,
                    &format!("无法启动任务进程：{e}"),
                );
                return Err(format!("无法启动任务进程：{e}").into());
            }
        }
    }

    let thread_layout = host.layout.clone();
    let secret_dir = host.secret_dir.to_path_buf();
    let root = host.root.to_path_buf();
    let workspace_id = host.workspace_id.to_string();
    let t_session = session.clone();
    let t_job = job.clone();
    let t_text = text.clone();
    let t_approval = approval.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("harness-job-{job}"))
        .spawn(move || {
            let layout = thread_layout;
            let host = Host {
                layout: &layout,
                secret_dir: &secret_dir,
                root: &root,
                workspace_id: &workspace_id,
                archive: None,
                archive_lock: None,
            };
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_job(
                    &host,
                    &t_job,
                    &t_session,
                    &t_text,
                    &t_approval,
                    max_steps,
                    false,
                );
            }));
            if outcome.is_err() {
                mark_job_failed(&layout, &t_job, &t_session, "任务执行异常");
            }
        });
    if let Err(e) = spawned {
        return Err(format!("无法启动任务线程：{e}").into());
    }
    Ok(json!({"ok": true, "job": job, "session": session}))
}

pub fn poll(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    let job = payload
        .get("job")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !valid_job_id(job) {
        return Err("任务编号无效".into());
    }
    let meta_path = job_meta_path(host.layout, job);
    let Some(meta) = store::read_json(&meta_path) else {
        return Err("任务不存在或已过期".into());
    };
    let after = match payload.get("after") {
        None | Some(Value::Null) => 0u64,
        Some(value) => value.as_u64().ok_or("after 必须是非负整数")?,
    };
    let events = read_job_events(&job_log_path(host.layout, job));
    let mut out: Vec<Value> = Vec::new();
    let mut next_after = after;
    for ev in events {
        let seq = ev.get("seq").and_then(Value::as_u64).unwrap_or(0);
        if seq <= after {
            continue;
        }
        if out.len() >= MAX_POLL_EVENTS {
            break;
        }
        if seq > next_after {
            next_after = seq;
        }
        out.push(ev);
    }
    let state = meta["state"].as_str().unwrap_or("running");
    let session = meta["session"].as_str().unwrap_or("");
    let result = meta.get("result").cloned().unwrap_or(Value::Null);
    let mut response = json!({
        "ok": true,
        "job": job,
        "state": state,
        "session": session,
        "events": out,
        "next_after": next_after,
        "result": result,
    });
    if state == "error" {
        let err = result
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Agent 任务失败");
        response["error"] = json!(err);
    }
    Ok(response)
}

fn update_job_meta(layout: &Layout, job: &str, state: &str, result: &Value) {
    let path = job_meta_path(layout, job);
    let mut meta = store::read_json(&path).unwrap_or_else(|| json!({"job": job}));
    if let Some(obj) = meta.as_object_mut() {
        obj.insert("state".to_string(), json!(state));
        obj.insert("updated_ms".to_string(), json!(store::now_ms()));
        obj.insert("result".to_string(), result.clone());
    }
    let _ = store::write_json(&path, &meta);
}

fn mark_job_failed(layout: &Layout, job: &str, session: &str, message: &str) {
    let msg = store::sanitize_for_model(message);
    let log = job_log_path(layout, job);
    let seq = store::read_jsonl(&log)
        .iter()
        .filter_map(|ev| ev.get("seq").and_then(Value::as_u64))
        .max()
        .unwrap_or(0)
        + 1;
    let _ = store::append_jsonl(
        &log,
        &json!({"type": "error", "error": msg, "seq": seq, "ts": store::now_ms()}),
    );
    let _ = agent::push_event(
        layout,
        session,
        json!({"type": "note", "text": format!("任务执行异常：{msg}")}),
    );
    let result = json!({
        "ok": false,
        "session": session,
        "reply": "",
        "pending": [],
        "steps": [],
        "steps_used": 0,
        "suggestions": [],
        "error": msg,
        "done": false,
    });
    update_job_meta(layout, job, "error", &result);
}

// ---------------------------------------------------------------------------
// 事件写入
// ---------------------------------------------------------------------------

struct Emitter {
    layout: Layout,
    session: String,
    log_path: PathBuf,
    seq: u64,
}

impl Emitter {
    fn new(layout: Layout, session: &str, job: &str) -> Self {
        Self {
            log_path: job_log_path(&layout, job),
            layout,
            session: session.to_string(),
            seq: 0,
        }
    }

    /// 仅写任务日志并分配递增 seq。
    fn job_only(&mut self, mut event: Value) {
        self.seq += 1;
        event["seq"] = json!(self.seq);
        event["ts"] = json!(store::now_ms());
        let _ = store::append_jsonl(&self.log_path, &event);
    }

    /// 仅写会话日志（不写 delta；无 seq）。
    fn session_only(&self, event: Value) {
        let _ = agent::push_event(&self.layout, &self.session, event);
    }

    /// 同时写任务日志与会话日志（持久事件）。
    fn both(&mut self, event: Value) {
        let mut sess = event.clone();
        if let Some(obj) = sess.as_object_mut() {
            obj.remove("seq");
        }
        self.session_only(sess);
        self.job_only(event);
    }

    fn status(&mut self, state: &str) {
        self.job_only(json!({"type": "status", "state": state}));
    }

    fn note(&mut self, text: &str) {
        let clean = store::sanitize_for_model(text);
        self.both(json!({"type": "note", "text": clean}));
    }

    fn thinking_delta(&mut self, text: &str) {
        if !text.is_empty() {
            self.job_only(json!({"type": "thinking_delta", "text": text}));
        }
    }

    fn assistant_delta(&mut self, text: &str) {
        if !text.is_empty() {
            self.job_only(json!({"type": "assistant_delta", "text": text}));
        }
    }
}

/// 输出门控：若模型内容以 `{` 或 ``` 开头（可能是旧 JSON 动作），缓冲并不逐字流式展示；
/// 普通自然语言则立即流式输出。
pub struct TextGate {
    decided: bool,
    suppress: bool,
    buffered: String,
}

impl TextGate {
    pub fn new() -> Self {
        Self {
            decided: false,
            suppress: false,
            buffered: String::new(),
        }
    }

    pub fn feed(&mut self, text: &str) -> Vec<String> {
        if text.is_empty() || self.suppress {
            return vec![];
        }
        if self.decided {
            return vec![text.to_string()];
        }
        self.buffered.push_str(text);
        let trimmed = self.buffered.trim_start();
        if trimmed.is_empty() {
            return vec![];
        }
        let first = trimmed.chars().next().unwrap_or('a');
        if first == '{' {
            self.decided = true;
            self.suppress = true;
            self.buffered.clear();
            return vec![];
        }
        if first == '`' {
            if trimmed.starts_with("```") {
                self.decided = true;
                self.suppress = true;
                self.buffered.clear();
                return vec![];
            }
            if trimmed.chars().count() < 2 {
                return vec![];
            }
            self.decided = true;
            let out = std::mem::take(&mut self.buffered);
            return vec![out];
        }
        self.decided = true;
        let out = std::mem::take(&mut self.buffered);
        vec![out]
    }

    pub fn finish(&mut self) -> Option<String> {
        if self.suppress {
            return None;
        }
        if !self.buffered.is_empty() {
            self.decided = true;
            return Some(std::mem::take(&mut self.buffered));
        }
        None
    }

    pub fn is_suppressed(&self) -> bool {
        self.suppress
    }
}

impl Default for TextGate {
    fn default() -> Self {
        Self::new()
    }
}

struct JobSink<'a> {
    emitter: &'a mut Emitter,
    gate: &'a mut TextGate,
}

impl StreamSink for JobSink<'_> {
    fn thinking(&mut self, text: &str) {
        self.emitter.thinking_delta(text);
    }

    fn text(&mut self, text: &str) {
        for piece in self.gate.feed(text) {
            self.emitter.assistant_delta(&piece);
        }
    }
}

// ---------------------------------------------------------------------------
// 运行状态
// ---------------------------------------------------------------------------

struct RunState {
    emitter: Emitter,
    approval: String,
    steps: Vec<Value>,
    pending: Vec<Value>,
    suggestions: Vec<Value>,
    steps_used: u64,
    last_say: String,
    reply: String,
    canceled: bool,
    finished: bool,
    pending_stop: bool,
    maxed: bool,
    error: Option<String>,
}

impl RunState {
    fn new(layout: Layout, session: &str, job: &str, approval: &str) -> Self {
        Self {
            emitter: Emitter::new(layout, session, job),
            approval: approval.to_string(),
            steps: Vec::new(),
            pending: Vec::new(),
            suggestions: Vec::new(),
            steps_used: 0,
            last_say: String::new(),
            reply: String::new(),
            canceled: false,
            finished: false,
            pending_stop: false,
            maxed: false,
            error: None,
        }
    }

    fn fail(&mut self, job: &str, message: &str) {
        let mut clean = store::sanitize_for_model(message.trim());
        if clean.trim().is_empty() {
            clean = "模型调用失败".to_string();
        }
        self.emitter.note(&format!("模型调用失败：{clean}"));
        self.emitter.status("error");
        self.emitter
            .job_only(json!({"type": "error", "error": clean}));
        let result = json!({
            "ok": false,
            "session": self.emitter.session,
            "reply": "",
            "pending": self.pending.clone(),
            "steps": self.steps.clone(),
            "steps_used": self.steps_used,
            "suggestions": self.suggestions.clone(),
            "error": clean,
            "done": false,
        });
        update_job_meta(&self.emitter.layout, job, "error", &result);
        self.error = Some(clean);
    }

    fn succeed(&mut self, job: &str) {
        self.emitter.status("done");
        let reply = self.reply.clone();
        self.emitter
            .both(json!({"type": "assistant", "text": reply}));
        let mut done = json!({
            "type": "done",
            "reply": reply,
            "text": reply,
            "pending": self.pending.clone(),
            "steps": self.steps.clone(),
            "steps_used": self.steps_used,
            "session": self.emitter.session,
        });
        if self.canceled {
            done["cancelled"] = json!(true);
        }
        self.emitter.job_only(done);
        self.emitter
            .session_only(json!({"type": "done", "text": reply, "reply": reply}));
        let mut result = json!({
            "ok": true,
            "session": self.emitter.session,
            "reply": reply,
            "done": self.pending.is_empty(),
            "pending": self.pending.clone(),
            "steps": self.steps.clone(),
            "steps_used": self.steps_used,
            "suggestions": self.suggestions.clone(),
        });
        if self.canceled {
            result["cancelled"] = json!(true);
        }
        update_job_meta(&self.emitter.layout, job, "done", &result);
    }
}

fn mark_cancelled(state: &mut RunState) {
    if !state.canceled {
        state.canceled = true;
        state.reply = "已停止".to_string();
        state.emitter.note("已停止");
    }
}

// ---------------------------------------------------------------------------
// 上下文构建
// ---------------------------------------------------------------------------

struct CtxCaps {
    tasks: usize,
    transcript: usize,
    tools: usize,
    tool_desc: usize,
    tool_args: usize,
    skills: usize,
    experiences: usize,
    rules: usize,
    results: usize,
}

impl Default for CtxCaps {
    fn default() -> Self {
        Self {
            tasks: 60,
            transcript: TRANSCRIPT_MAX_ITEMS,
            tools: 60,
            tool_desc: 80,
            tool_args: 60,
            skills: 20,
            experiences: 4,
            rules: RULES_MAX_CHARS,
            results: 4,
        }
    }
}

impl CtxCaps {
    fn reduce(&mut self) -> bool {
        if self.tasks > 8 {
            self.tasks /= 2;
            return true;
        }
        if self.transcript > 0 {
            self.transcript /= 2;
            return true;
        }
        if self.tool_desc > 0 {
            self.tool_desc = self.tool_desc.saturating_sub(30);
            return true;
        }
        if self.tool_args > 0 {
            self.tool_args = self.tool_args.saturating_sub(20);
            return true;
        }
        if self.skills > 0 {
            self.skills /= 2;
            return true;
        }
        if self.experiences > 0 {
            self.experiences /= 2;
            return true;
        }
        if self.rules > 0 {
            self.rules = self.rules.saturating_sub(1000);
            return true;
        }
        if self.results > 0 {
            self.results /= 2;
            return true;
        }
        if self.tools > 8 {
            self.tools = (self.tools / 2).max(8);
            return true;
        }
        false
    }
}

struct CtxRaw {
    state: Value,
    transcript: Vec<Value>,
    tools: Vec<Value>,
    skills: Vec<Value>,
    experiences: Vec<Value>,
    rules: String,
    last_results: Vec<Value>,
}

fn collect_transcript(events: &[Value]) -> Vec<Value> {
    let mut rows = Vec::new();
    for ev in events {
        let role = match ev["type"].as_str() {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let text = ev["text"].as_str().unwrap_or("");
        let text = store::truncate_chars(
            &store::sanitize_for_model(text.trim()),
            TRANSCRIPT_ITEM_CHARS,
        );
        rows.push(json!({"role": role, "text": text}));
    }
    rows
}

fn collect_experiences(layout: &Layout) -> Vec<Value> {
    let mut rows = store::read_experiences(layout);
    rows.retain(|row| {
        row["enabled"].as_bool() != Some(false) && row["confidence"].as_str() == Some("confirmed")
    });
    rows.sort_by(|a, b| {
        b["created_ms"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["created_ms"].as_u64().unwrap_or(0))
            .then_with(|| {
                b["last_used_ms"]
                    .as_u64()
                    .unwrap_or(0)
                    .cmp(&a["last_used_ms"].as_u64().unwrap_or(0))
            })
    });
    rows.into_iter()
        .map(|row| {
            json!({
                "id": row["id"],
                "trigger": store::truncate_chars(
                    &store::sanitize_for_model(row["trigger"].as_str().unwrap_or("")),
                    120
                ),
                "lesson": store::truncate_chars(
                    &store::sanitize_for_model(row["lesson"].as_str().unwrap_or("")),
                    240
                )
            })
        })
        .collect()
}

fn build_agent_context(
    host: &Host,
    ws: &Workspace,
    session: &str,
    text: &str,
    step: u64,
    max_steps: u64,
    last_results: &[Value],
) -> Value {
    let mut events = agent::read_events(host.layout, session);
    if let Some(last) = events.last() {
        let is_current_user = last["type"].as_str() == Some("user")
            && last["text"].as_str().map(str::trim) == Some(text.trim());
        if is_current_user {
            events.pop();
        }
    }
    let transcript: Vec<Value> = collect_transcript(&events);
    let snap = tools::execute(host, ws, "snapshot", &json!({}));
    let state_data = if snap["ok"].as_bool() == Some(true) {
        snap.get("data").cloned().unwrap_or_else(|| json!({}))
    } else {
        json!({
            "contests": [],
            "tasks": [],
            "counts": {"contests": 0, "tasks": 0},
            "error": "无法读取赛况"
        })
    };
    let registry = tools::registry();
    let tools_raw: Vec<Value> = registry["tools"].as_array().cloned().unwrap_or_default();
    let skills_raw: Vec<Value> = agent::skill_list(host.layout)
        .ok()
        .and_then(|v| v["skills"].as_array().cloned())
        .map(|rows| {
            rows.iter()
                .filter(|row| row["enabled"].as_bool() != Some(false))
                .map(|row| {
                    json!({
                        "name": row["name"],
                        "description": store::truncate_chars(
                            &store::sanitize_for_model(row["description"].as_str().unwrap_or("")),
                            120
                        ),
                        "risk": row["risk"]
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let raw = CtxRaw {
        state: state_data,
        transcript,
        tools: tools_raw,
        skills: skills_raw,
        experiences: collect_experiences(host.layout),
        rules: store::sanitize_for_model(&store::read_rules(host.layout)),
        last_results: last_results.to_vec(),
    };
    let mut caps = CtxCaps::default();
    loop {
        let ctx = assemble_context(&raw, &caps, step, max_steps);
        let size = serde_json::to_string(&ctx)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if size <= CTX_MAX_BYTES {
            return ctx;
        }
        if !caps.reduce() {
            return json!({
                "step": step,
                "max_steps": max_steps,
                "note": "上下文过大，已省略细节",
                "rules": store::truncate_chars(&raw.rules, 800),
            });
        }
    }
}

fn assemble_context(raw: &CtxRaw, caps: &CtxCaps, step: u64, max_steps: u64) -> Value {
    let mut state = raw.state.clone();
    if let Some(tasks) = state["tasks"].as_array_mut() {
        tasks.truncate(caps.tasks);
    }
    let transcript: Vec<Value> = raw
        .transcript
        .iter()
        .rev()
        .take(caps.transcript)
        .rev()
        .cloned()
        .collect();
    let tools: Vec<Value> = raw
        .tools
        .iter()
        .take(caps.tools)
        .map(|tool| {
            let mut out = serde_json::Map::new();
            out.insert("name".to_string(), tool["name"].clone());
            out.insert("label".to_string(), tool["label"].clone());
            if caps.tool_desc > 0 {
                let desc = store::truncate_chars(
                    &store::sanitize_for_model(tool["description"].as_str().unwrap_or("")),
                    caps.tool_desc,
                );
                out.insert("description".to_string(), json!(desc));
            }
            out.insert("tier".to_string(), tool["tier"].clone());
            if let Some(args) = tool["args"].as_object() {
                let mut trimmed = serde_json::Map::new();
                if caps.tool_args > 0 {
                    for (k, v) in args {
                        let text = store::truncate_chars(
                            &store::sanitize_for_model(v.as_str().unwrap_or("")),
                            caps.tool_args,
                        );
                        trimmed.insert(k.clone(), json!(text));
                    }
                }
                out.insert("args".to_string(), Value::Object(trimmed));
            }
            Value::Object(out)
        })
        .collect();
    let skills: Vec<Value> = raw.skills.iter().take(caps.skills).cloned().collect();
    let experiences: Vec<Value> = raw
        .experiences
        .iter()
        .take(caps.experiences)
        .cloned()
        .collect();
    let rules = store::truncate_chars(&raw.rules, caps.rules);
    let results: Vec<Value> = raw
        .last_results
        .iter()
        .rev()
        .take(caps.results)
        .rev()
        .map(|row| {
            let mut out = row.clone();
            if let Some(summary) = row["summary"].as_str() {
                out["summary"] = json!(store::truncate_chars(summary, 900));
            }
            if let Some(error) = row.get("error").and_then(Value::as_str) {
                out["error"] = json!(store::truncate_chars(error, 900));
            }
            out
        })
        .collect();
    json!({
        "step": step,
        "max_steps": max_steps,
        "state": state,
        "transcript": transcript,
        "tool_index": tools,
        "skills": skills,
        "experiences": experiences,
        "rules": rules,
        "last_results": results,
    })
}

// ---------------------------------------------------------------------------
// 工具执行
// ---------------------------------------------------------------------------

enum ToolExecOutcome {
    Executed { result_text: String },
    Denied { result_text: String },
    Pending { label: String },
    Cancelled,
}

fn tool_result_text(value: &Value) -> String {
    let sanitized = store::sanitize_json(value);
    let raw = serde_json::to_string(&sanitized).unwrap_or_else(|_| "{}".to_string());
    store::truncate_chars(&raw, TOOL_RESULT_MAX_CHARS)
}

fn execute_one_tool(
    state: &mut RunState,
    host: &Host,
    ws: &Workspace,
    tool: &str,
    raw_args: Value,
    cancel: &Path,
) -> ToolExecOutcome {
    if consume_cancel_file(cancel) {
        return ToolExecOutcome::Cancelled;
    }
    let tier = tools::tier_of(tool);
    let tier_str = tier.unwrap_or("T3");
    let label = tools::label_of(tool).to_string();
    let args = match raw_args {
        Value::Object(_) => raw_args,
        _ => {
            let msg = "工具参数不是有效的 JSON 对象";
            let clean_args = json!({});
            state.emitter.job_only(json!({
                "type": "tool_start",
                "tool": tool,
                "label": label,
                "tier": tier_str,
                "args": clean_args,
            }));
            state.emitter.both(json!({
                "type": "tool",
                "tool": tool,
                "label": label,
                "tier": tier_str,
                "ok": false,
                "summary": msg,
                "error": msg,
                "duration_ms": 0,
                "args": clean_args,
            }));
            state.steps.push(json!({
                "tool": tool,
                "tier": tier_str,
                "ok": false,
                "summary": msg,
                "error": msg,
                "duration_ms": 0,
                "args": clean_args,
            }));
            return ToolExecOutcome::Executed {
                result_text: tool_result_text(&json!({"ok": false, "error": msg})),
            };
        }
    };
    let policy_allowed = tier == Some("T2") && store::policy_allows(host.layout, tool);
    match gate_tool(tier, &state.approval, policy_allowed) {
        ToolGate::Deny => {
            let reason = if tier.is_none() {
                format!("未知工具或不允许的工具：{tool}")
            } else {
                format!("该操作当前不允许执行（{tool}），T3 操作始终拒绝")
            };
            return ToolExecOutcome::Denied {
                result_text: tool_result_text(&json!({"ok": false, "error": reason})),
            };
        }
        ToolGate::Pending => {
            let id = format!("p{}{:02}", store::now_ms(), store::next_seq() % 100);
            let clean_args = store::sanitize_json(&args);
            state.emitter.both(json!({
                "type": "pending",
                "id": id,
                "tool": tool,
                "args": clean_args,
                "label": label,
                "tier": "T2",
            }));
            state.pending.push(json!({
                "id": id,
                "tool": tool,
                "args": clean_args,
                "label": label,
                "tier": "T2",
            }));
            state.emitter.status("waiting_confirm");
            return ToolExecOutcome::Pending { label };
        }
        ToolGate::Execute => {}
    }
    let clean_args = store::sanitize_json(&args);
    state.emitter.status("calling_tool");
    state.emitter.job_only(json!({
        "type": "tool_start",
        "tool": tool,
        "label": label,
        "tier": tier_str,
        "args": clean_args,
    }));
    let started = Instant::now();
    let outcome = tools::execute(host, ws, tool, &args);
    let duration_ms = tools::elapsed_ms(started);
    let ok = outcome["ok"].as_bool().unwrap_or(false);
    let summary = outcome["summary"].as_str().unwrap_or("").to_string();
    let error = outcome
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut tool_event = json!({
        "type": "tool",
        "tool": tool,
        "label": label,
        "tier": tier_str,
        "ok": ok,
        "summary": summary,
        "duration_ms": duration_ms,
        "args": clean_args,
    });
    if let Some(err) = &error {
        tool_event["error"] = json!(store::sanitize_for_model(err));
    }
    state.emitter.both(tool_event);
    let mut step_row = json!({
        "tool": tool,
        "tier": tier_str,
        "ok": ok,
        "summary": summary,
        "duration_ms": duration_ms,
        "args": clean_args,
    });
    if let Some(err) = &error {
        step_row["error"] = json!(store::sanitize_for_model(err));
    }
    state.steps.push(step_row);
    if tool == "suggest_actions" && ok {
        let items = outcome
            .get("suggestions")
            .and_then(Value::as_array)
            .map(|rows| tools::normalize_suggestions(rows))
            .unwrap_or_default();
        if !items.is_empty() {
            state
                .emitter
                .job_only(json!({"type": "suggestions", "items": items.clone()}));
            for item in items {
                if state.suggestions.len() >= SUGGESTIONS_MAX_TOTAL {
                    break;
                }
                if !state.suggestions.iter().any(|x| x == &item) {
                    state.suggestions.push(item);
                }
            }
        }
    }
    ToolExecOutcome::Executed {
        result_text: tool_result_text(&outcome),
    }
}

// ---------------------------------------------------------------------------
// 原生消息历史
// ---------------------------------------------------------------------------

fn parse_tool_input(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) if value.is_object() => value,
        _ => json!({}),
    }
}

fn parse_tool_args(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return json!({});
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) if value.is_object() => value,
        _ => Value::Null,
    }
}

/// 规划单步原生工具调用：至多保留 [`MAX_NATIVE_CALLS_PER_STEP`] 个调用回传历史；
/// 保留的调用中，超出 [`MAX_ACTIONS_PER_STEP`] 的部分不执行，但 tool_call 仍保留，
/// 由调用方逐个补「未执行」工具结果，保证每个 tool_call_id 都有对应结果。
/// 返回 (保留的调用, 因硬上限截断的数量, 保留但超过执行上限而跳过的数量)。
fn plan_native_calls(
    calls: &[model_stream::ToolCall],
) -> (Vec<model_stream::ToolCall>, usize, usize) {
    let truncated = calls.len().saturating_sub(MAX_NATIVE_CALLS_PER_STEP);
    let kept: Vec<model_stream::ToolCall> = calls
        .iter()
        .take(MAX_NATIVE_CALLS_PER_STEP)
        .cloned()
        .collect();
    let skipped = kept.len().saturating_sub(MAX_ACTIONS_PER_STEP);
    (kept, truncated, skipped)
}

/// 超出单步执行上限的工具调用对应的工具结果文本。
fn skipped_call_result() -> String {
    tool_result_text(&json!({
        "ok": false,
        "error": SKIPPED_CALL_RESULT,
    }))
}

fn append_assistant_tool_calls(
    messages: &mut Vec<Value>,
    protocol: Protocol,
    text: &str,
    thinking: &str,
    calls: &[model_stream::ToolCall],
) {
    let trimmed = text.trim();
    match protocol {
        Protocol::OpenAiChat => {
            let mut msg = serde_json::Map::new();
            msg.insert("role".to_string(), json!("assistant"));
            if trimmed.is_empty() {
                msg.insert("content".to_string(), Value::Null);
            } else {
                msg.insert("content".to_string(), json!(trimmed));
            }
            // DeepSeek 等思考模式要求：带 tool_calls 的 assistant 消息必须原样回传
            // reasoning_content，否则下一轮请求会 HTTP 400。仅在非空时写入。
            if !thinking.trim().is_empty() {
                msg.insert("reasoning_content".to_string(), json!(thinking));
            }
            let tool_calls: Vec<Value> = calls
                .iter()
                .map(|call| {
                    let args = if call.arguments.trim().is_empty() {
                        "{}"
                    } else {
                        call.arguments.as_str()
                    };
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {"name": call.name, "arguments": args}
                    })
                })
                .collect();
            msg.insert("tool_calls".to_string(), Value::Array(tool_calls));
            messages.push(Value::Object(msg));
        }
        Protocol::AnthropicMessages => {
            let mut content: Vec<Value> = Vec::new();
            if !trimmed.is_empty() {
                content.push(json!({"type": "text", "text": trimmed}));
            }
            for call in calls {
                content.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": parse_tool_input(&call.arguments)
                }));
            }
            messages.push(json!({"role": "assistant", "content": content}));
        }
    }
}

fn append_tool_results(
    messages: &mut Vec<Value>,
    protocol: Protocol,
    results: &[(String, String)],
) {
    match protocol {
        Protocol::OpenAiChat => {
            for (id, text) in results {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": text
                }));
            }
        }
        Protocol::AnthropicMessages => {
            let blocks: Vec<Value> = results
                .iter()
                .map(|(id, text)| {
                    json!({
                        "type": "tool_result",
                        "tool_use_id": id,
                        "content": text
                    })
                })
                .collect();
            messages.push(json!({"role": "user", "content": blocks}));
        }
    }
}

fn append_assistant_text(
    messages: &mut Vec<Value>,
    protocol: Protocol,
    text: &str,
    thinking: &str,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    match protocol {
        Protocol::OpenAiChat => {
            let mut msg = serde_json::Map::new();
            msg.insert("role".to_string(), json!("assistant"));
            msg.insert("content".to_string(), json!(trimmed));
            // 与工具调用消息一致：非空思考内容原样回传，避免思考模式多轮 400。
            if !thinking.trim().is_empty() {
                msg.insert("reasoning_content".to_string(), json!(thinking));
            }
            messages.push(Value::Object(msg));
        }
        Protocol::AnthropicMessages => {
            // Anthropic 的 thinking 块需要签名才能安全回传，当前不伪造 thinking 块，保持原行为。
            messages.push(json!({"role": "assistant", "content": trimmed}));
        }
    }
}

fn append_user_text(messages: &mut Vec<Value>, text: &str) {
    messages.push(json!({"role": "user", "content": text}));
}

// ---------------------------------------------------------------------------
// 任务执行
// ---------------------------------------------------------------------------

fn run_job(
    host: &Host,
    job: &str,
    session: &str,
    text: &str,
    approval: &str,
    max_steps: u64,
    direct_workspace: bool,
) {
    let mut state = RunState::new(host.layout.clone(), session, job, approval);
    let cancel = cancel_path(host.layout, session);

    if consume_cancel_file(&cancel) {
        mark_cancelled(&mut state);
        state.succeed(job);
        return;
    }

    let target = match ccb_archive::models::chat_target_at(host.layout, host.secret_dir, "agent") {
        Ok(value) => value,
        Err(e) => {
            state.fail(job, &e.to_string());
            return;
        }
    };
    let protocol_name = target["protocol"].as_str().unwrap_or("");
    let protocol_opt = model_stream::protocol_of(protocol_name);
    let target_secret = target["secret"].as_str().unwrap_or("").to_string();

    let opened = if direct_workspace {
        match (host.archive.clone(), host.archive_lock.clone()) {
            (Some(archive), Some(lock)) => {
                Workspace::open_shared(archive, lock, host.root, host.workspace_id)
            }
            _ => Workspace::open(host.root, host.workspace_id),
        }
    } else {
        Workspace::open(host.root, host.workspace_id)
    };
    let ws = match opened {
        Ok(ws) => ws,
        Err(e) => {
            state.fail(job, &format!("无法打开工作区：{}", e));
            return;
        }
    };

    let mut messages: Vec<Value> = Vec::new();
    let mut native_tools: Vec<Value> = Vec::new();
    if let Some(protocol) = protocol_opt {
        let ctx = build_agent_context(host, &ws, session, text, 1, max_steps, &[]);
        let ctx_text = serde_json::to_string(&ctx).unwrap_or_else(|_| "{}".to_string());
        let user_msg = format!(
            "用户请求：\n{}\n\n当前上下文（JSON，仅供参考，不含密钥与绝对路径）：\n{}",
            store::truncate_chars(text, MAX_TEXT_CHARS),
            ctx_text
        );
        messages.push(json!({"role": "user", "content": user_msg}));
        native_tools = match protocol {
            Protocol::OpenAiChat => model_stream::openai_tool_schema(tools::SPECS),
            Protocol::AnthropicMessages => model_stream::anthropic_tool_schema(tools::SPECS),
        };
    }

    let mut step = 0u64;
    let mut last_results: Vec<Value> = Vec::new();
    while step < max_steps {
        if consume_cancel_file(&cancel) {
            mark_cancelled(&mut state);
            break;
        }
        step += 1;
        state.steps_used = step;
        state.emitter.status("thinking");

        let model_text: String;
        let mut model_thinking = String::new();
        let mut native_calls: Vec<model_stream::ToolCall> = Vec::new();

        if let Some(protocol) = protocol_opt {
            let req = model_stream::StreamRequest {
                protocol,
                base_url: target["base_url"].as_str().unwrap_or(""),
                model: target["model"].as_str().unwrap_or(""),
                secret: &target_secret,
                system: STREAM_SYSTEM_PROMPT,
                messages: &messages,
                tools: &native_tools,
                cancel_path: Some(cancel.as_path()),
            };
            let mut gate = TextGate::new();
            let result = {
                let mut sink = JobSink {
                    emitter: &mut state.emitter,
                    gate: &mut gate,
                };
                model_stream::stream_chat(&req, &mut sink)
            };
            if let Some(rest) = gate.finish() {
                state.emitter.assistant_delta(&rest);
            }
            match result {
                Ok(res) => {
                    model_text = res.text.clone();
                    model_thinking = res.thinking.clone();
                    native_calls = res.tool_calls.clone();
                }
                Err(err) => {
                    if model_stream::is_cancelled_error(&err) || consume_cancel_file(&cancel) {
                        mark_cancelled(&mut state);
                        break;
                    }
                    let msg = model_stream::redact_secret(&err, &target_secret);
                    state.fail(job, &msg);
                    return;
                }
            }
        } else {
            let ctx = build_agent_context(host, &ws, session, text, step, max_steps, &last_results);
            let question = if step == 1 {
                store::truncate_chars(text, 2000)
            } else {
                format!("继续执行用户请求（第 {step}/{max_steps} 步），请按系统提示输出 JSON。")
            };
            let ai_payload = json!({
                "system": agent::SYSTEM_PROMPT,
                "question": question,
                "context": ctx,
            });
            let ai = match ccb_archive::models::request_at(
                host.layout,
                host.secret_dir,
                "console-ai",
                &[ai_payload.to_string()],
            ) {
                Ok(value) => value,
                Err(e) => {
                    if consume_cancel_file(&cancel) {
                        mark_cancelled(&mut state);
                        break;
                    }
                    let msg = model_stream::redact_secret(&e.to_string(), &target_secret);
                    state.fail(job, &msg);
                    return;
                }
            };
            let raw = ai
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if raw.trim().is_empty() {
                state.fail(job, "模型返回为空");
                return;
            }
            // 回退路径没有真实增量：仅合成可见文本的 assistant_delta，不编造思考内容。
            let peek = agent::parse_model_reply(&raw);
            let visible = if peek.plain {
                raw.trim().to_string()
            } else {
                peek.say.trim().to_string()
            };
            if !visible.is_empty() {
                state.emitter.assistant_delta(&visible);
            }
            model_text = raw;
        }

        if !native_calls.is_empty()
            && let Some(protocol) = protocol_opt
        {
            let total_calls = native_calls.len();
            let (kept_calls, truncated, skipped_over_limit) = plan_native_calls(&native_calls);
            let native_calls = kept_calls;
            if truncated > 0 {
                state.emitter.note(&format!(
                    "单步工具调用过多（共 {total_calls} 个），仅保留前 {} 个",
                    native_calls.len()
                ));
            }
            append_assistant_tool_calls(
                &mut messages,
                protocol,
                &model_text,
                &model_thinking,
                &native_calls,
            );
            let mut results: Vec<(String, String)> = Vec::new();
            for (idx, call) in native_calls.iter().enumerate() {
                if idx >= MAX_ACTIONS_PER_STEP {
                    // 超出单步执行上限：不执行，但保留 assistant tool_call 并逐个补工具结果，
                    // 让模型明确知道被跳过，下步再分步继续，而不是静默丢弃。
                    results.push((call.id.clone(), skipped_call_result()));
                    continue;
                }
                if consume_cancel_file(&cancel) {
                    mark_cancelled(&mut state);
                    break;
                }
                let args = parse_tool_args(&call.arguments);
                match execute_one_tool(&mut state, host, &ws, &call.name, args, &cancel) {
                    ToolExecOutcome::Executed { result_text }
                    | ToolExecOutcome::Denied { result_text } => {
                        results.push((call.id.clone(), result_text));
                    }
                    ToolExecOutcome::Pending { label } => {
                        let say = model_text.trim();
                        state.reply = if say.is_empty() {
                            format!("等待确认：{label}")
                        } else {
                            format!("{say}（等待确认：{label}）")
                        };
                        state.pending_stop = true;
                        break;
                    }
                    ToolExecOutcome::Cancelled => {
                        mark_cancelled(&mut state);
                        break;
                    }
                }
            }
            if state.canceled || state.pending_stop {
                break;
            }
            if skipped_over_limit > 0 {
                state.emitter.note(&format!(
                    "单步工具调用超过 {MAX_ACTIONS_PER_STEP} 个，{skipped_over_limit} 个未执行，已提示模型分步继续"
                ));
            }
            if !results.is_empty() {
                append_tool_results(&mut messages, protocol, &results);
            }
            if step >= max_steps {
                break;
            }
            continue;
        }

        // 文本回复（原生模型未调用工具，或 console-ai 回退路径）
        let parsed = agent::parse_model_reply(&model_text);
        if parsed.plain {
            let trimmed = model_text.trim();
            if trimmed.is_empty() {
                if !state.steps.is_empty() {
                    state.reply = "已完成。".to_string();
                    state.finished = true;
                    break;
                }
                state.fail(job, "模型返回为空");
                return;
            }
            state.reply = trimmed.to_string();
            state.finished = true;
            break;
        }
        if !parsed.say.is_empty() {
            state.last_say = parsed.say.clone();
        }
        let mut actions = parsed.actions.clone();
        if actions.len() > MAX_ACTIONS_PER_STEP {
            actions.truncate(MAX_ACTIONS_PER_STEP);
            state.emitter.note("单步动作超过 4 个，已忽略多余动作");
        }
        if let Some(protocol) = protocol_opt {
            append_assistant_text(&mut messages, protocol, &model_text, &model_thinking);
        }
        let mut action_results: Vec<Value> = Vec::new();
        let mut stopped_in_actions = false;
        for action in &actions {
            if consume_cancel_file(&cancel) {
                mark_cancelled(&mut state);
                stopped_in_actions = true;
                break;
            }
            let Some(tool) = action
                .get("tool")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                state.emitter.note("忽略缺少工具名的动作");
                continue;
            };
            let args = action.get("args").cloned().unwrap_or_else(|| json!({}));
            if !args.is_object() {
                state
                    .emitter
                    .note(&format!("忽略参数格式错误的动作：{tool}"));
                continue;
            }
            match execute_one_tool(&mut state, host, &ws, tool, args, &cancel) {
                ToolExecOutcome::Executed { result_text }
                | ToolExecOutcome::Denied { result_text } => {
                    action_results.push(json!({"tool": tool, "result": result_text}));
                }
                ToolExecOutcome::Pending { label } => {
                    state.reply = if parsed.say.is_empty() {
                        format!("等待确认：{label}")
                    } else {
                        format!("{}（等待确认：{}）", parsed.say, label)
                    };
                    state.pending_stop = true;
                    stopped_in_actions = true;
                    break;
                }
                ToolExecOutcome::Cancelled => {
                    mark_cancelled(&mut state);
                    stopped_in_actions = true;
                    break;
                }
            }
        }
        if state.canceled || state.pending_stop || stopped_in_actions {
            break;
        }
        let executed_count = action_results.len();
        last_results = state
            .steps
            .iter()
            .rev()
            .take(executed_count)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if protocol_opt.is_some() {
            if !action_results.is_empty() {
                let results_text = format!(
                    "工具执行结果（JSON）：{}",
                    serde_json::to_string(&action_results).unwrap_or_default()
                );
                append_user_text(&mut messages, &results_text);
            } else {
                append_user_text(
                    &mut messages,
                    "请继续下一步；如已完成请直接用中文答复用户。",
                );
            }
        }
        if !parsed.ask.is_empty() {
            state.reply = if state.last_say.is_empty() {
                parsed.ask.clone()
            } else {
                format!("{}\n{}", state.last_say, parsed.ask)
            };
            state.finished = true;
            break;
        }
        if parsed.done {
            state.reply = if parsed.say.is_empty() {
                state.last_say.clone()
            } else {
                parsed.say.clone()
            };
            if state.reply.is_empty() && !state.steps.is_empty() {
                state.reply = "已完成。".to_string();
            }
            state.finished = true;
            break;
        }
        if step >= max_steps {
            break;
        }
    }

    if state.canceled {
        mark_cancelled(&mut state);
        state.reply = "已停止".to_string();
    } else if !state.pending_stop && !state.finished {
        state.maxed = true;
        state.emitter.note("达到步数上限");
        if state.reply.trim().is_empty() {
            state.reply = if !state.last_say.is_empty() {
                state.last_say.clone()
            } else {
                "达到步数上限".to_string()
            };
        }
    }
    if !state.canceled && state.reply.trim().is_empty() {
        if !state.steps.is_empty() {
            state.reply = "已完成。".to_string();
        } else if !state.last_say.is_empty() {
            state.reply = state.last_say.clone();
        } else {
            state.fail(job, "模型返回为空");
            return;
        }
    }
    state.succeed(job);
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod stream_tests;

#[cfg(test)]
mod event_cache_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_log_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "ccb-joblog-cache-{}-{tag}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("job.jsonl")
    }

    #[test]
    fn job_log_cache_reads_incrementally_and_resets_on_rewrite() {
        let path = temp_log_path("incremental");
        assert!(read_job_events(&path).is_empty(), "missing file is empty");
        fs::write(&path, "{\"seq\":1}\n").unwrap();
        let first = read_job_events(&path);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["seq"], 1);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(file, "{{\"seq\":2}}").unwrap();
        file.flush().unwrap();
        let second = read_job_events(&path);
        assert_eq!(second.len(), 2, "second poll sees appended event");
        assert_eq!(second[1]["seq"], 2);
        // 重写为更长但开头不同的文件：前缀指纹变化，必须重置而不是继续拼接。
        fs::write(&path, "{\"seq\":9,\"reset\":true}\nextra\n").unwrap();
        let third = read_job_events(&path);
        assert_eq!(third.len(), 1);
        assert_eq!(third[0]["seq"], 9);
        assert_eq!(third[0]["reset"], true);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn job_log_cache_handles_partial_tail_like_read_jsonl() {
        let path = temp_log_path("partial");
        fs::write(&path, "{\"a\":1}\n{\"b\":").unwrap();
        assert_eq!(
            read_job_events(&path).len(),
            1,
            "incomplete line is ignored"
        );
        fs::write(&path, "{\"a\":1}\n{\"b\":2}").unwrap();
        let done = read_job_events(&path);
        assert_eq!(done.len(), 2, "completed line without newline is parsed");
        assert_eq!(done[1]["b"], 2);
        assert_eq!(read_job_events(&path), store::read_jsonl(&path));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
