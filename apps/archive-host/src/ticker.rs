//! 后台调度线程：自动交接值守、平台状态同步与 Harness 自动值守。
//! 所有周期性工作都在独立线程里执行，不阻塞本机请求处理；同一类任务用忙标志防止重入。
use ccb_archive::Archive;
use serde_json::{Value, json};
use std::{
    env,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// 自动交接值守的间隔，来自本机环境变量，默认 20 秒；低于 200 毫秒会夹到下限。
fn tick_interval() -> Duration {
    Duration::from_millis(
        env::var("CCB_HANDOFF_TICK_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(20_000)
            .clamp(200, 3_600_000),
    )
}

struct Reset(Arc<AtomicBool>);
impl Drop for Reset {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 启动一个受忙标志保护的任务线程；线程启动失败时立即归还忙标志。
fn spawn_busy<F: FnOnce() + Send + 'static>(name: &str, busy: Arc<AtomicBool>, f: F) {
    let release = busy.clone();
    let spawned = thread::Builder::new().name(name.to_owned()).spawn(move || {
        let _reset = Reset(busy);
        f();
    });
    if spawned.is_err() {
        release.store(false, Ordering::SeqCst);
    }
}

static TICKER_REV: AtomicU64 = AtomicU64::new(0);

/// 更新调度快照；内容确有变化时递增序号并通知桌面端转发 Tauri 事件。
fn update(state: &Mutex<Value>, apply: impl FnOnce(&mut Value)) {
    let event = match state.lock() {
        Ok(mut snapshot) => {
            let before = snapshot.clone();
            apply(&mut snapshot);
            if *snapshot != before {
                let rev = TICKER_REV.fetch_add(1, Ordering::SeqCst) + 1;
                Some(json!({
                    "rev": rev,
                    "changed": snapshot
                        .as_object()
                        .map(|o| o.keys().cloned().collect::<Vec<_>>())
                        .unwrap_or_default(),
                }))
            } else {
                None
            }
        }
        Err(_) => None,
    };
    if let Some(data) = event {
        crate::core_event("ticker", data);
    }
}

type Handoff = Arc<(Mutex<bool>, Condvar)>;

struct HandoffDone(Handoff);
impl Drop for HandoffDone {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        let mut running = lock.lock().unwrap_or_else(|e| e.into_inner());
        *running = false;
        drop(running);
        cv.notify_all();
    }
}

fn scheduler_loop(
    a: Arc<Archive>,
    state: Arc<Mutex<Value>>,
    stop: Arc<AtomicBool>,
    handoff: Handoff,
) {
    let interval = tick_interval();
    let mut last = Instant::now();
    let mut harness_last = Instant::now();
    let mut status_last = Instant::now();
    let harness_busy = Arc::new(AtomicBool::new(false));
    let status_busy = Arc::new(AtomicBool::new(false));
    let review_busy = Arc::new(AtomicBool::new(false));
    while !stop.load(Ordering::SeqCst) {
        if last.elapsed() >= interval {
            last = Instant::now();
            let paused = ccb_harness::automation::paused_current();
            update(&state, |s| {
                s["paused"] = json!(paused);
                if paused {
                    s["note"] = json!("自动值守已暂停");
                } else if s["note"] == json!("自动值守已暂停") {
                    s["note"] = Value::Null;
                }
            });
            if !paused {
                let start = {
                    let (lock, _) = &*handoff;
                    let mut running = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *running {
                        false
                    } else {
                        *running = true;
                        true
                    }
                };
                if start {
                    let archive = a.clone();
                    let snapshot = state.clone();
                    let ctl = handoff.clone();
                    let failure = handoff.clone();
                    let review_archive = a.clone();
                    let review_flag = review_busy.clone();
                    let spawned = thread::Builder::new()
                        .name("ccb-handoff-tick".into())
                        .spawn(move || {
                            let _done = HandoffDone(ctl);
                            match archive.handoff_tick_all() {
                                Ok(v)
                                    if v["results"]
                                        .as_array()
                                        .is_some_and(|rows| !rows.is_empty()) =>
                                {
                                    update(&snapshot, |s| s["last"] = v);
                                }
                                Ok(_) => {}
                                Err(e) => {
                                    update(&snapshot, |s| s["last_error"] = json!(e.to_string()))
                                }
                            }
                            // D1：候选池自动进池（仅本地档案状态分类：蜂群未解/困难题入池/已解移出；
                            // 只读档案 + 必要时写 candidate_pool.json，不派发、不提交、不触碰蜂群/BTFLy）。
                            let active_ids = archive.active_contest_ids();
                            if active_ids.is_empty() {
                                archive.clear_collab_plan_export();
                            } else {
                                for contest in &active_ids {
                                    let _ = archive.collab_sync(contest);
                                    let _ = archive.collab_schedule(contest);
                                    if let Ok(v) = archive.collab_dispatch_active(contest)
                                        && v["actions"]
                                            .as_array()
                                            .is_some_and(|rows| !rows.is_empty())
                                    {
                                        update(&snapshot, |s| s["collab_dispatch"] = v);
                                    }
                                    if let Ok(plan) = archive.collab_plan(contest) {
                                        let _ = archive.export_collab_plan(contest, &plan);
                                    }
                                }
                            }
                            // 自动复核独立线程执行，不占住交接 tick 完成点，避免拖慢快照对齐。
                            // 测试夹具可用 CCB_AUTO_REVIEW=0 关闭，避免后台自动通过干扰固定状态断言。
                            let review_enabled =
                                env::var("CCB_AUTO_REVIEW").ok().as_deref() != Some("0");
                            if review_enabled && !review_flag.swap(true, Ordering::SeqCst) {
                                let flag = review_flag.clone();
                                let spawned = thread::Builder::new()
                                    .name("ccb-auto-review".into())
                                    .spawn(move || {
                                        let _ = review_archive.auto_review_all();
                                        flag.store(false, Ordering::SeqCst);
                                    });
                                if spawned.is_err() {
                                    review_flag.store(false, Ordering::SeqCst);
                                }
                            }
                        });
                    if spawned.is_err() {
                        let (lock, cv) = &*failure;
                        let mut running = lock.lock().unwrap_or_else(|e| e.into_inner());
                        *running = false;
                        drop(running);
                        cv.notify_all();
                    }
                }
            }
        }
        if status_last.elapsed() >= Duration::from_millis(500) {
            status_last = Instant::now();
            let paused = ccb_harness::automation::paused_current();
            if !paused {
                update(&state, |s| {
                    if s["paused"] == json!(true) {
                        s["paused"] = json!(false);
                        if s["note"] == json!("自动值守已暂停") {
                            s["note"] = Value::Null;
                        }
                    }
                });
            }
            if !paused && !status_busy.swap(true, Ordering::SeqCst) {
                match a.workspace_id().map(str::to_string) {
                    Some(workspace_id) => {
                        let root = a.directory().to_string_lossy().to_string();
                        let active = a.active_contest_ids();
                        let status_state = state.clone();
                        spawn_busy("ccb-status-tick", status_busy.clone(), move || {
                            let payload = json!({"active_contests": active}).to_string();
                            match ccb_harness::request(
                                "status-sync-tick",
                                &[root, workspace_id, payload],
                            ) {
                                Ok(v) => {
                                    let rows = v["results"].as_array();
                                    let meaningful = rows.is_some_and(|r| {
                                        r.iter().any(|row| {
                                            row["changed"].as_u64().unwrap_or(0) > 0
                                                || row["needs_ingest"].as_bool() == Some(true)
                                                || row["error"].is_string()
                                        })
                                    });
                                    if meaningful {
                                        update(&status_state, |s| s["status_sync"]["last"] = v);
                                    }
                                }
                                Err(e) => {
                                    let msg = e.to_string();
                                    update(&status_state, |s| {
                                        s["status_sync"]["last_error"] = json!(msg)
                                    });
                                }
                            }
                        });
                    }
                    None => {
                        status_busy.store(false, Ordering::SeqCst);
                        update(&state, |s| {
                            s["status_sync"]["last_error"] =
                                json!("工作区尚未初始化，跳过平台状态同步")
                        });
                    }
                }
            }
        }
        if harness_last.elapsed() >= Duration::from_secs(5) {
            harness_last = Instant::now();
            if ccb_harness::automation::paused_current() {
                // 自动值守已暂停：跳过 Harness 自动值守（手动操作与单次查询不受影响）。
            } else if !harness_busy.swap(true, Ordering::SeqCst) {
                match a.workspace_id().map(str::to_string) {
                    Some(workspace_id) => {
                        let root = a.directory().to_string_lossy().to_string();
                        spawn_busy("ccb-harness-tick", harness_busy.clone(), move || {
                            // 即使桌面界面退出/最小化到托盘，只要归档后台常驻，自动值守仍会按 automation.json 推进。
                            let _ = ccb_harness::request(
                                "harness-auto-tick",
                                &[root, workspace_id, "{}".to_string()],
                            );
                        });
                    }
                    None => {
                        harness_busy.store(false, Ordering::SeqCst);
                        update(&state, |s| {
                            s["harness"]["last_error"] = json!("工作区尚未初始化，跳过自动值守")
                        });
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) struct Ticker {
    state: Arc<Mutex<Value>>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
    handoff: Handoff,
}

impl Ticker {
    /// 在独立后台线程中启动周期调度，返回可随时读取快照的句柄。
    pub(super) fn start(a: Arc<Archive>) -> Self {
        let state = Arc::new(Mutex::new(json!({
            "interval_ms": tick_interval().as_millis() as u64,
            "last": null,
            "harness": {"interval_ms": 5000, "last": null},
            "status_sync": {"interval_ms": 500, "last": null}
        })));
        let stop = Arc::new(AtomicBool::new(false));
        let handoff: Handoff = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_state = state.clone();
        let worker_stop = stop.clone();
        let worker_handoff = handoff.clone();
        let join = thread::Builder::new()
            .name("ccb-archive-ticker".into())
            .spawn(move || scheduler_loop(a, worker_state, worker_stop, worker_handoff))
            .ok();
        Self {
            state,
            stop,
            join: Mutex::new(join),
            handoff,
        }
    }

    pub(super) fn snapshot(&self) -> Value {
        self.state
            .lock()
            .map(|value| value.clone())
            .unwrap_or(Value::Null)
    }

    /// 快照读取前与正在执行的自动交接任务对齐（最多等待 wait），
    /// 使快照内的交接状态与 handoff_tick 结果来自同一轮完成点。
    pub(super) fn settle_handoff(&self, wait: Duration) {
        let (lock, cv) = &*self.handoff;
        let mut running = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !*running {
            return;
        }
        let deadline = Instant::now() + wait;
        while *running {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (guard, _) = match cv.wait_timeout(running, remaining) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            running = guard;
        }
    }

    /// 通知调度线程退出并等待其结束；正在执行的联网任务由进程退出回收。
    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.join.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}
