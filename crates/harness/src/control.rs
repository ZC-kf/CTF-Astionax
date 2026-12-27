//! P1.5 统一状态栏 + 一键总控：真实探测蜂群/BTFLy/平台配置，并执行拉起/暂停/恢复/关闭。
//!
//! 约束：
//! - 中控台自身永远保留，任何控制动作都不会触碰 ccb-desktop / ccb-archive-host；
//! - 蜂群协调器为主：控制层只做进程生命周期与用户显式指令，不暂停/改派/限流蜂群任务，
//!   也不向蜂群消息端口发送消息；
//! - 所有状态来自真实进程、端口与 HTTP 心跳，探测失败如实返回 unknown / detail，不猜测成功。
use crate::adapters;
use crate::platform;
use crate::store;
use crate::tools::Host;
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CONTROL_STATE_SCHEMA: &str = "ccb-harness-control-state/1";
const PLATFORM_SCHEMA: &str = "ccb-platform/1";
const SWARM_PAUSE_NOTE: &str =
    "蜂群无原生暂停：已停止蜂群进程；恢复=重新拉起（start/resume）；平台已解进度由同步器记录";
const ACTION_NAMES: &[&str] = &[
    "start-all",
    "pause-all",
    "resume-all",
    "stop-all",
    "start",
    "pause",
    "resume",
    "stop",
];

#[derive(Clone, Copy)]
enum Op {
    Start,
    Pause,
    Resume,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskRow {
    id: String,
    status: String,
}

/// 生产入口：返回统一状态栏快照（只读，不启动/停止任何进程）。
pub fn status(host: &Host) -> ccb_archive::Result<Value> {
    control_status_at(host)
}

/// 统一状态栏：中控台、平台配置、蜂群、BTFLy 的真实状态。
pub fn control_status_at(host: &Host) -> ccb_archive::Result<Value> {
    let layout = host.layout;
    let systems = json!({
        "console": {
            "running": true,
            "pid": std::process::id(),
            "workspace": host.root.to_string_lossy(),
            "workspace_id": host.workspace_id,
        },
        "platform": platform_status(layout),
        "swarm": swarm_snapshot(layout),
        "btfly": btfly_snapshot(layout),
    });
    Ok(json!({
        "ok": true,
        "at_ms": store::now_ms(),
        "systems": systems,
        "actions": ACTION_NAMES,
        "notes": control_notes(),
    }))
}

fn control_notes() -> Vec<&'static str> {
    vec![
        "中控台自身始终保留：一键操作只作用于蜂群与 BTFLy 进程",
        "蜂群无原生暂停：暂停=停止蜂群进程，恢复=重新拉起；平台已解进度由同步器记录",
        "控制层不向蜂群协调器发送指令，不改派、不暂停、不限流蜂群任务",
        "BTFLy 暂停/恢复通过守护进程任务接口执行；关闭=中止非终态任务并停止守护进程与桌面端",
        "平台同步 sync-now 已接线：可执行带附件的平台同步；自动周期由后台自动值守读取平台配置推进",
    ]
}

// ---------------------------------------------------------------------------
// 状态探测
// ---------------------------------------------------------------------------

fn platform_status(layout: &Layout) -> Value {
    let path = layout.settings_dir().join("platform.json");
    let empty = json!({
        "configured": false,
        "auto_sync": false,
        "last_sync_ms": null,
        "last_error": null,
        "swarm_direct": "unknown",
        "auto_ingest": null,
        "last_refresh": null,
    });
    let Some(raw) = store::read_json(&path) else {
        return empty;
    };
    let Some(obj) = raw.as_object() else {
        return empty;
    };
    if obj.get("schema").and_then(Value::as_str) != Some(PLATFORM_SCHEMA) {
        return empty;
    }
    let secret = ["token", "api_token", "token_dpapi", "token_encrypted"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_base = ["base_url", "baseUrl", "url", "platform_url", "platformUrl"]
        .iter()
        .any(|k| {
            obj.get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
        });
    let has_token = secret.is_some()
        || [
            "token_configured",
            "tokenConfigured",
            "has_token",
            "hasToken",
        ]
        .iter()
        .any(|k| obj.get(*k).and_then(Value::as_bool) == Some(true));
    let configured = obj
        .get("configured")
        .and_then(Value::as_bool)
        .unwrap_or(has_base || has_token);
    let auto_sync = obj
        .get("auto_sync")
        .or_else(|| obj.get("autoSync"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let last_sync_ms = obj
        .get("last_sync_ms")
        .or_else(|| obj.get("lastSyncMs"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
        });
    let last_error = obj
        .get("last_error")
        .or_else(|| obj.get("lastError"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clean_text(&redact_secret(s, secret), 200))
        .filter(|s| !s.is_empty())
        .map_or(Value::Null, Value::String);
    let swarm_direct = match obj.get("swarm_direct").or_else(|| obj.get("swarmDirect")) {
        Some(Value::Bool(b)) => json!(b),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => json!(true),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => json!(false),
        _ => json!("unknown"),
    };
    let harness_state = store::read_state(layout);
    json!({
        "configured": configured,
        "auto_sync": auto_sync,
        "last_sync_ms": last_sync_ms,
        "last_error": last_error,
        "swarm_direct": swarm_direct,
        "auto_ingest": obj.get("auto_ingest").cloned().unwrap_or(Value::Null),
        "last_refresh": harness_state
            .get("last_platform_refresh")
            .cloned()
            .unwrap_or(Value::Null),
    })
}

fn swarm_snapshot(layout: &Layout) -> Value {
    match adapters::swarm_status() {
        Ok(v) => {
            let processes = v
                .get("processes")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let running = !processes.is_empty();
            let port = store::read_automation(layout)["swarm_msg_port"]
                .as_u64()
                .filter(|n| (1..=65535).contains(n))
                .unwrap_or(9400) as u16;
            let port_open = running && tcp_port_open(port, 150);
            let detail = if running {
                if port_open {
                    format!(
                        "检测到 {} 个蜂群进程；消息端口 127.0.0.1:{port} 正在监听",
                        processes.len()
                    )
                } else {
                    format!(
                        "检测到 {} 个蜂群进程；消息端口 127.0.0.1:{port} 未监听（蜂群可能未启用消息端口或仍在启动，是否在解题请结合平台与日志判断）",
                        processes.len()
                    )
                }
            } else {
                "未检测到蜂群进程".to_string()
            };
            json!({
                "running": running,
                "processes": processes,
                "state": if running { "running" } else { "stopped" },
                "detail": detail,
                "direct_read": true,
                "msg_port": port,
                "msg_port_open": port_open,
            })
        }
        Err(e) => json!({
            "running": false,
            "processes": [],
            "state": "unknown",
            "detail": format!("无法读取蜂群进程列表：{}", clean_text(&e, 160)),
            "direct_read": false,
        }),
    }
}

fn btfly_snapshot(layout: &Layout) -> Value {
    let status = adapters::btfly_status(layout);
    let daemon = status
        .get("reachable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let system_error = status
        .get("error")
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 120))
        .unwrap_or_default();
    let desktop_res = adapters::btfly_desktop_processes(layout);
    let desktop_error = desktop_res.as_ref().err().cloned();
    let desktop = desktop_res
        .as_ref()
        .map(|rows| !rows.is_empty())
        .unwrap_or(false);
    let model = if daemon {
        adapters::btfly_system_raw(layout, true, 2000)
            .ok()
            .and_then(|sys| adapters::btfly_model_profile(&sys))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut tasks = Value::Null;
    let mut rows: Option<Vec<TaskRow>> = None;
    let mut tasks_error: Option<String> = None;
    if daemon {
        match adapters::btfly_tasks(layout) {
            Ok(raw) => {
                if let Some(summary) = parse_tasks(&raw) {
                    tasks = summary;
                    rows = parse_task_rows(&raw);
                } else {
                    tasks_error = Some("任务列表格式无法识别".to_string());
                }
            }
            Err(e) => tasks_error = Some(clean_text(&e, 120)),
        }
    }
    let running = daemon || desktop;
    let mut state = "unknown";
    let mut detail;
    if daemon {
        if let Some(rows) = rows.as_ref() {
            let running_n = rows.iter().filter(|r| is_running_status(&r.status)).count();
            let paused_n = rows.iter().filter(|r| is_paused_status(&r.status)).count();
            if running_n > 0 {
                state = "running";
                detail = format!("BTFLy 守护进程在线，运行中 {running_n} 个任务");
                if paused_n > 0 {
                    detail.push_str(&format!("，已暂停 {paused_n} 个"));
                }
            } else if paused_n > 0 {
                state = "paused";
                detail = format!("BTFLy 守护进程在线，已暂停 {paused_n} 个任务");
            } else {
                state = "idle";
                detail = format!(
                    "BTFLy 守护进程在线，当前没有运行中的任务（共 {} 个任务）",
                    rows.len()
                );
            }
        } else {
            detail = format!(
                "BTFLy 守护进程在线，但任务列表不可读：{}",
                tasks_error.unwrap_or_else(|| "未知原因".into())
            );
        }
    } else if desktop {
        detail = "BTFLy 桌面进程在运行，但守护进程端口无响应".to_string();
    } else if let Some(err) = desktop_error {
        detail = format!(
            "未检测到 BTFLy 守护进程，且无法读取桌面进程列表：{}",
            clean_text(&err, 120)
        );
    } else {
        detail = if system_error.is_empty() {
            "BTFLy 未运行".to_string()
        } else {
            format!("BTFLy 未运行（{system_error}）")
        };
        state = "stopped";
    }
    json!({
        "daemon": daemon,
        "desktop": desktop,
        "running": running,
        "tasks": tasks,
        "state": state,
        "detail": detail,
        "model": model,
    })
}

fn tcp_port_open(port: u16, timeout_ms: u64) -> bool {
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).is_ok()
}

// ---------------------------------------------------------------------------
// 总控动作
// ---------------------------------------------------------------------------

/// 一键总控：`payload = {"action": "...", "target"?: "all"|"swarm"|"btfly"}`。
pub fn action(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    let Some(obj) = payload.as_object() else {
        return Err("控制参数必须是 JSON 对象".into());
    };
    let Some(action_name) = obj
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err("缺少必填参数：action".into());
    };
    let target = match obj.get("target") {
        None | Some(Value::Null) => "all",
        Some(Value::String(s)) if s.trim().is_empty() => "all",
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err("控制目标 target 必须是字符串（all/swarm/btfly）".into()),
    };
    if !matches!(target, "all" | "swarm" | "btfly") {
        return Err(format!("未知控制目标：{target}（可选 all/swarm/btfly）").into());
    }
    if action_name == "sync-now" {
        let platform_result =
            match platform::sync(host, &json!({"include_files": true, "mark_solved": true})) {
                Ok(v) => {
                    let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    json!({
                        "ok": ok,
                        "detail": if ok { "平台同步完成" } else { "平台同步返回失败，详见 errors" },
                        "fetched": v.get("fetched").cloned().unwrap_or(json!(0)),
                        "created": v.get("created").cloned().unwrap_or(json!(0)),
                        "updated": v.get("updated").cloned().unwrap_or(json!(0)),
                        "files_downloaded": v.get("files_downloaded").cloned().unwrap_or(json!(0)),
                        "files_skipped": v.get("files_skipped").cloned().unwrap_or(json!(0)),
                        "solved": v.get("solved").cloned().unwrap_or(json!(0)),
                        "errors": v.get("errors").cloned().unwrap_or(json!([])),
                    })
                }
                Err(e) => json!({
                    "ok": false,
                    "detail": store::sanitize_for_model(&e.to_string()),
                }),
            };
        let all_ok = platform_result["ok"].as_bool().unwrap_or(false);
        let status = control_status_at(host)?;
        return Ok(json!({
            "ok": all_ok,
            "action": "sync-now",
            "target": target,
            "results": {"platform": platform_result},
            "status": status,
        }));
    }
    let (op, target) = match action_name {
        "start-all" => (Op::Start, "all"),
        "pause-all" => (Op::Pause, "all"),
        "resume-all" => (Op::Resume, "all"),
        "stop-all" => (Op::Stop, "all"),
        "start" => (Op::Start, target),
        "pause" => (Op::Pause, target),
        "resume" => (Op::Resume, target),
        "stop" => (Op::Stop, target),
        other => return Err(format!("未知控制操作：{other}").into()),
    };
    let mut results = Map::new();
    let mut all_ok = true;
    if target == "all" || target == "swarm" {
        let res = match op {
            Op::Start | Op::Resume => swarm_start_action(host),
            Op::Pause => swarm_stop_action(host, false),
            Op::Stop => swarm_stop_action(host, true),
        };
        if res.get("ok").and_then(Value::as_bool) != Some(true) {
            all_ok = false;
        }
        results.insert("swarm".into(), res);
    }
    if target == "all" || target == "btfly" {
        let res = match op {
            Op::Start => btfly_start_action(host),
            Op::Pause => btfly_pause_action(host),
            Op::Resume => btfly_resume_action(host),
            Op::Stop => btfly_stop_action(host),
        };
        if res.get("ok").and_then(Value::as_bool) != Some(true) {
            all_ok = false;
        }
        results.insert("btfly".into(), res);
    }
    let status = control_status_at(host)?;
    write_control_state(host.layout, action_name, target, all_ok, &status);
    Ok(json!({
        "ok": all_ok,
        "action": action_name,
        "target": target,
        "results": Value::Object(results),
        "status": status,
    }))
}

fn write_control_state(layout: &Layout, action: &str, target: &str, ok: bool, status: &Value) {
    let path = control_state_path(layout);
    let value = json!({
        "schema": CONTROL_STATE_SCHEMA,
        "updated_ms": store::now_ms(),
        "last_action": action,
        "last_target": target,
        "last_ok": ok,
        "swarm_running": status["systems"]["swarm"]["running"].as_bool().unwrap_or(false),
        "btfly_state": status["systems"]["btfly"]["state"].as_str().unwrap_or("unknown"),
    });
    let _ = store::write_json(&path, &value);
}

fn control_state_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("control-state.json")
}

// ---------------------------------------------------------------------------
// 蜂群动作（只动进程；无原生暂停）
// ---------------------------------------------------------------------------

fn swarm_start_action(host: &Host) -> Value {
    let layout = host.layout;
    let before = match adapters::swarm_status() {
        Ok(v) => v
            .get("processes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(e) => {
            return json!({
                "ok": false, "started": false, "already_running": false, "requested": false,
                "detail": format!("无法读取蜂群进程列表，未执行启动：{}", clean_text(&e, 160))
            });
        }
    };
    if !before.is_empty() {
        return json!({
            "ok": true, "started": false, "already_running": true, "requested": false,
            "processes": before.len(),
            "detail": format!("蜂群已在运行（{} 个进程），未重复启动", before.len())
        });
    }
    match adapters::swarm_start(layout, "solve") {
        Ok(v) => {
            let mode = v
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("solve")
                .to_string();
            // 仅请求启动；短等 500–1200ms 后查真实进程确认
            std::thread::sleep(Duration::from_millis(500));
            let deadline = Instant::now() + Duration::from_millis(700);
            let mut confirmed: Vec<Value> = vec![];
            loop {
                if let Ok(st) = adapters::swarm_status() {
                    let procs = st
                        .get("processes")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if !procs.is_empty() {
                        confirmed = procs;
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            if confirmed.is_empty() {
                json!({
                    "ok": false, "started": false, "requested": true, "already_running": false,
                    "detail": format!("已请求启动蜂群（模式 {mode}），但短等后未确认到蜂群进程；启动结果不确定，请稍后刷新状态")
                })
            } else {
                json!({
                    "ok": true, "started": true, "requested": true, "already_running": false,
                    "processes": confirmed.len(),
                    "detail": format!("已请求启动蜂群（模式 {mode}），确认到 {} 个蜂群进程运行", confirmed.len())
                })
            }
        }
        Err(e) => json!({
            "ok": false, "started": false, "requested": false, "already_running": false,
            "detail": format!("请求启动蜂群失败：{}", clean_text(&e, 160))
        }),
    }
}

fn swarm_stop_action(_host: &Host, stop_mode: bool) -> Value {
    let before = match adapters::swarm_status() {
        Ok(v) => v
            .get("processes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(e) => {
            let verb = if stop_mode { "关闭" } else { "暂停" };
            return json!({
                "ok": false, "stopped": 0, "already_stopped": false, "noop": false,
                "detail": format!("无法读取蜂群进程列表，未执行{verb}：{}", clean_text(&e, 160))
            });
        }
    };
    if before.is_empty() {
        let detail = if stop_mode {
            "蜂群当前未运行，无需关闭"
        } else {
            "蜂群当前未运行，无需暂停"
        };
        return json!({
            "ok": true, "stopped": 0, "already_stopped": true, "noop": true, "detail": detail
        });
    }
    match adapters::swarm_stop() {
        Ok(v) => {
            let reported = v.get("stopped").and_then(Value::as_u64).unwrap_or(0);
            // 确认进程已退出
            std::thread::sleep(Duration::from_millis(300));
            let deadline = Instant::now() + Duration::from_millis(900);
            let (remaining, last_error) = loop {
                match adapters::swarm_status() {
                    Ok(st) => {
                        let n = st
                            .get("processes")
                            .and_then(Value::as_array)
                            .map(Vec::len)
                            .unwrap_or(0);
                        if n == 0 || Instant::now() >= deadline {
                            break (Some(n), String::new());
                        }
                    }
                    Err(e) => {
                        if Instant::now() >= deadline {
                            break (None, clean_text(&e, 120));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            };
            match remaining {
                Some(0) => {
                    let detail = if stop_mode {
                        format!(
                            "已停止蜂群进程（结束 {reported} 个，确认无残留）；中控台自身未受影响"
                        )
                    } else {
                        format!("{SWARM_PAUSE_NOTE}（结束 {reported} 个进程，已确认无残留）")
                    };
                    json!({
                        "ok": true, "stopped": reported, "already_stopped": false, "noop": false,
                        "detail": detail
                    })
                }
                Some(n) => json!({
                    "ok": false, "stopped": reported, "already_stopped": false, "noop": false,
                    "remaining_processes": n,
                    "detail": format!("已请求停止蜂群，但仍有 {n} 个进程残留，请稍后重试或人工检查")
                }),
                None => json!({
                    "ok": false, "stopped": reported, "already_stopped": false, "noop": false,
                    "detail": format!("已请求停止蜂群（结束 {reported} 个），但无法再次确认进程状态：{last_error}")
                }),
            }
        }
        Err(e) => json!({
            "ok": false, "stopped": 0, "already_stopped": false, "noop": false,
            "detail": format!("停止蜂群失败：{}", clean_text(&e, 160))
        }),
    }
}

// ---------------------------------------------------------------------------
// BTFLy 动作
// ---------------------------------------------------------------------------

fn btfly_daemon_online(layout: &Layout) -> bool {
    adapters::btfly_system_raw(layout, true, 1500).is_ok()
}

fn wait_btfly_daemon(layout: &Layout, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if btfly_daemon_online(layout) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn wait_btfly_daemon_down(layout: &Layout, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if !btfly_daemon_online(layout) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn btfly_start_action(host: &Host) -> Value {
    let layout = host.layout;
    let daemon0 = btfly_daemon_online(layout);
    let desktop0 = adapters::btfly_desktop_processes(layout)
        .map(|p| !p.is_empty())
        .unwrap_or(false);
    if daemon0 {
        let detail = if desktop0 {
            "BTFLy 已在运行（守护进程与桌面端均在线），未重复启动"
        } else {
            "BTFLy 守护进程已在运行（桌面端未运行），未重复启动"
        };
        return json!({
            "ok": true, "started": false, "already_running": true, "requested": false,
            "daemon": true, "desktop": desktop0, "detail": detail
        });
    }
    if desktop0 {
        if wait_btfly_daemon(layout, 3000) {
            return json!({
                "ok": true, "started": false, "already_running": true, "requested": false,
                "daemon": true, "desktop": true, "detail": "BTFLy 正在启动中，守护进程已响应"
            });
        }
        return match adapters::btfly_start(layout) {
            Ok(_) if btfly_daemon_online(layout) => json!({
                "ok": true, "started": true, "already_running": false, "requested": true,
                "daemon": true, "desktop": true, "detail": "BTFLy 桌面端在运行，已补启守护进程"
            }),
            Ok(_) => json!({
                "ok": false, "started": false, "already_running": false, "requested": true,
                "daemon": false, "desktop": true,
                "detail": "BTFLy 桌面端在运行，已请求补启守护进程但未确认端口响应"
            }),
            Err(e) => json!({
                "ok": false, "started": false, "already_running": false, "requested": true,
                "daemon": false, "desktop": true,
                "detail": format!("BTFLy 桌面端在运行，但补启守护进程失败：{}", clean_text(&e, 160))
            }),
        };
    }
    // 都未运行：优先走官方 启动BTFLy.cmd（桌面端会拉起守护进程）；脚本缺失或未生效时回退到直接拉起守护进程
    match adapters::btfly_start_gui(layout) {
        Ok(_) => {
            let deadline = Instant::now() + Duration::from_millis(6000);
            let mut saw_desktop = false;
            loop {
                if btfly_daemon_online(layout) {
                    return json!({
                        "ok": true, "started": true, "already_running": false, "requested": true,
                        "daemon": true, "desktop": true,
                        "detail": "已通过 启动BTFLy.cmd 拉起 BTFLy，守护进程已响应"
                    });
                }
                if !saw_desktop {
                    saw_desktop = adapters::btfly_desktop_processes(layout)
                        .map(|p| !p.is_empty())
                        .unwrap_or(false);
                }
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            let desktop_seen = saw_desktop
                || adapters::btfly_desktop_processes(layout)
                    .map(|p| !p.is_empty())
                    .unwrap_or(false);
            match adapters::btfly_start(layout) {
                Ok(_) if btfly_daemon_online(layout) => {
                    let detail = if desktop_seen {
                        "已请求启动 BTFLy 桌面端，并确认守护进程在线"
                    } else {
                        "已请求启动 BTFLy 桌面端，并直接拉起守护进程在线"
                    };
                    json!({
                        "ok": true, "started": true, "already_running": false, "requested": true,
                        "daemon": true, "desktop": desktop_seen, "detail": detail
                    })
                }
                Ok(_) => json!({
                    "ok": false, "started": false, "already_running": false, "requested": true,
                    "daemon": false, "desktop": desktop_seen,
                    "detail": "已请求启动 BTFLy，但未确认到守护进程端口响应；启动结果不确定"
                }),
                Err(e) => {
                    let detail = if desktop_seen {
                        format!(
                            "BTFLy 桌面端进程已启动，但守护进程未响应：{}",
                            clean_text(&e, 160)
                        )
                    } else {
                        format!("BTFLy 启动失败：{}", clean_text(&e, 160))
                    };
                    json!({
                        "ok": false, "started": false, "already_running": false, "requested": true,
                        "daemon": false, "desktop": desktop_seen, "detail": detail
                    })
                }
            }
        }
        Err(gui_err) => match adapters::btfly_start(layout) {
            Ok(_) if btfly_daemon_online(layout) => json!({
                "ok": true, "started": true, "already_running": false, "requested": true,
                "daemon": true, "desktop": false,
                "detail": format!(
                    "BTFLy 守护进程已启动（{}，未启动桌面端）",
                    clean_text(&gui_err, 80)
                )
            }),
            Ok(_) => json!({
                "ok": false, "started": false, "already_running": false, "requested": true,
                "daemon": false, "desktop": false,
                "detail": "已请求启动 BTFLy 守护进程，但未确认端口响应"
            }),
            Err(e) => json!({
                "ok": false, "started": false, "already_running": false, "requested": false,
                "daemon": false, "desktop": false,
                "detail": format!("BTFLy 启动失败：{}", clean_text(&e, 160))
            }),
        },
    }
}

fn btfly_live_rows(layout: &Layout) -> Result<Vec<TaskRow>, String> {
    let raw = adapters::btfly_tasks(layout)?;
    parse_task_rows(&raw).ok_or_else(|| "BTFLy 任务列表格式无法识别".to_string())
}

fn btfly_pause_action(host: &Host) -> Value {
    let layout = host.layout;
    if !btfly_daemon_online(layout) {
        let desktop = adapters::btfly_desktop_processes(layout)
            .map(|p| !p.is_empty())
            .unwrap_or(false);
        let detail = if desktop {
            "BTFLy 守护进程未运行（桌面端进程在运行但守护端口无响应），没有可暂停的任务"
        } else {
            "BTFLy 未运行，无需暂停"
        };
        return json!({"ok": true, "noop": true, "paused": 0, "detail": detail});
    }
    let rows = match btfly_live_rows(layout) {
        Ok(rows) => rows,
        Err(e) => {
            return json!({
                "ok": false, "paused": 0,
                "detail": format!("读取 BTFLy 任务列表失败，未执行暂停：{}", clean_text(&e, 160))
            });
        }
    };
    let running: Vec<&TaskRow> = rows.iter().filter(|r| r.status == "running").collect();
    let other_active = rows
        .iter()
        .filter(|r| is_running_status(&r.status) && r.status != "running")
        .count();
    let active_note = if other_active > 0 {
        format!("；另有 {other_active} 个排队/准备中任务无法暂停（BTFLy 仅允许暂停 running 任务）")
    } else {
        String::new()
    };
    if running.is_empty() {
        return json!({
            "ok": true, "noop": true, "paused": 0,
            "detail": format!("没有处于 running 状态的 BTFLy 任务，无需暂停{active_note}")
        });
    }
    let mut paused = 0u64;
    let mut failed: Vec<Value> = vec![];
    for row in &running {
        match adapters::btfly_pause(layout, &row.id) {
            Ok(_) => paused += 1,
            Err(e) => failed.push(json!({"id": row.id, "error": clean_text(&e, 120)})),
        }
    }
    let remaining = btfly_live_rows(layout)
        .ok()
        .map(|rows| rows.iter().filter(|r| r.status == "running").count());
    let mut detail = if failed.is_empty() {
        format!("已暂停 {paused} 个运行中的 BTFLy 任务")
    } else {
        format!("已暂停 {paused} 个 BTFLy 任务，{} 个暂停失败", failed.len())
    };
    match remaining {
        Some(0) => detail.push_str("；复查已无 running 任务"),
        Some(n) => detail.push_str(&format!("；复查仍有 {n} 个 running 任务")),
        None => detail.push_str("；复查任务列表失败，暂停结果未确认"),
    }
    detail.push_str(&active_note);
    let ok = failed.is_empty() && remaining == Some(0);
    json!({
        "ok": ok, "noop": false, "paused": paused, "failed": failed,
        "remaining_running": remaining, "detail": detail
    })
}

fn btfly_resume_action(host: &Host) -> Value {
    let layout = host.layout;
    let mut started_note = String::new();
    if !btfly_daemon_online(layout) {
        let started = btfly_start_action(host);
        if started.get("ok").and_then(Value::as_bool) != Some(true) {
            let detail = started
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("未知原因");
            return json!({
                "ok": false, "resumed": 0,
                "detail": format!("BTFLy 守护进程未运行且拉起失败，无法恢复任务：{detail}")
            });
        }
        started_note =
            "（守护进程为本次新拉起；BTFLy 暂停态仅存于内存，此前暂停的任务可能无法恢复）"
                .to_string();
    }
    let rows = match btfly_live_rows(layout) {
        Ok(rows) => rows,
        Err(e) => {
            return json!({
                "ok": false, "resumed": 0,
                "detail": format!("读取 BTFLy 任务列表失败，未执行恢复：{}", clean_text(&e, 160))
            });
        }
    };
    let paused: Vec<&TaskRow> = rows
        .iter()
        .filter(|r| is_paused_status(&r.status))
        .collect();
    if paused.is_empty() {
        return json!({
            "ok": true, "noop": true, "resumed": 0,
            "detail": format!("没有已暂停的 BTFLy 任务，无需恢复{started_note}")
        });
    }
    let mut resumed = 0u64;
    let mut failed: Vec<Value> = vec![];
    for row in &paused {
        match adapters::btfly_resume(layout, &row.id) {
            Ok(_) => resumed += 1,
            Err(e) => failed.push(json!({"id": row.id, "error": clean_text(&e, 120)})),
        }
    }
    let remaining = btfly_live_rows(layout)
        .ok()
        .map(|rows| rows.iter().filter(|r| is_paused_status(&r.status)).count());
    let mut detail = if failed.is_empty() {
        format!("已恢复 {resumed} 个暂停的 BTFLy 任务{started_note}")
    } else {
        format!(
            "已恢复 {resumed} 个 BTFLy 任务，{} 个恢复失败{started_note}",
            failed.len()
        )
    };
    match remaining {
        Some(0) => detail.push_str("；复查已无 paused 任务"),
        Some(n) => detail.push_str(&format!("；复查仍有 {n} 个 paused 任务")),
        None => detail.push_str("；复查任务列表失败，恢复结果未确认"),
    }
    let ok = failed.is_empty() && remaining == Some(0);
    json!({
        "ok": ok, "noop": false, "resumed": resumed, "failed": failed,
        "remaining_paused": remaining, "detail": detail
    })
}

fn btfly_stop_action(host: &Host) -> Value {
    let layout = host.layout;
    let daemon0 = btfly_daemon_online(layout);
    let initial = adapters::btfly_installed_processes(layout);
    let initial_error = initial.as_ref().err().cloned();
    let procs0 = initial.unwrap_or_default();
    if !daemon0 && procs0.is_empty() && initial_error.is_none() {
        return json!({
            "ok": true, "stopped": true, "noop": true, "aborted": 0, "abort_failed": [],
            "detail": "BTFLy 未在运行（守护进程与桌面端进程均不存在），无需关闭"
        });
    }
    let mut aborted = 0u64;
    let mut abort_failed: Vec<Value> = vec![];
    let mut shutdown_sent = false;
    let mut notes: Vec<String> = vec![];
    if let Some(e) = &initial_error {
        notes.push(format!("初始进程扫描失败：{}", clean_text(e, 120)));
    }
    if daemon0 {
        match btfly_live_rows(layout) {
            Ok(rows) => {
                for row in rows.iter().filter(|r| !is_terminal_status(&r.status)) {
                    match adapters::btfly_abort(layout, &row.id) {
                        Ok(_) => aborted += 1,
                        Err(e) => {
                            abort_failed.push(json!({"id": row.id, "error": clean_text(&e, 120)}))
                        }
                    }
                }
            }
            Err(e) => notes.push(format!("读取任务列表失败：{}", clean_text(&e, 120))),
        }
        match adapters::btfly_shutdown(layout) {
            Ok(_) => shutdown_sent = true,
            Err(e) => notes.push(format!("守护进程退出请求失败：{}", clean_text(&e, 120))),
        }
        wait_btfly_daemon_down(layout, 1500);
    }
    let kill = adapters::btfly_stop_processes(layout);
    let (kill_stopped, kill_error) = match &kill {
        Ok(v) => (v["stopped"].as_u64().unwrap_or(0), None),
        Err(e) => (0, Some(clean_text(e, 120))),
    };
    if let Some(e) = &kill_error {
        notes.push(format!("清理进程失败：{e}"));
    }
    // 确认进程与端口均已退出
    let deadline = Instant::now() + Duration::from_millis(2000);
    let (remaining, check_error) = loop {
        match adapters::btfly_installed_processes(layout) {
            Ok(procs) if procs.is_empty() => break (Some(vec![]), String::new()),
            Ok(procs) => {
                if Instant::now() >= deadline {
                    break (Some(procs), String::new());
                }
            }
            Err(e) => {
                if Instant::now() >= deadline {
                    break (None, clean_text(&e, 120));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    if !check_error.is_empty() {
        notes.push(format!("复查进程失败：{check_error}"));
    }
    let daemon_up = btfly_daemon_online(layout);
    let remaining_ok = remaining.as_ref().is_some_and(|rows| rows.is_empty());
    let ok = remaining_ok && !daemon_up;
    let detail = if ok {
        let mut parts = vec![format!("中止非终态任务 {aborted} 个")];
        if !abort_failed.is_empty() {
            parts.push(format!("{} 个任务中止失败", abort_failed.len()));
        }
        if shutdown_sent {
            parts.push("已请求守护进程退出".to_string());
        }
        if kill_stopped > 0 {
            parts.push(format!("结束残留进程 {kill_stopped} 个"));
        }
        let extra = if notes.is_empty() {
            String::new()
        } else {
            format!("（{}）", notes.join("；"))
        };
        format!(
            "已关闭 BTFLy：{}，确认无残留进程且端口已停{extra}",
            parts.join("，")
        )
    } else {
        let mut problems: Vec<String> = vec![];
        match &remaining {
            Some(rows) if !rows.is_empty() => {
                let pids: Vec<String> = rows
                    .iter()
                    .filter_map(|r| r["pid"].as_u64().map(|p| p.to_string()))
                    .collect();
                problems.push(format!(
                    "仍有 {} 个 BTFLy 进程未退出（PID {}）",
                    rows.len(),
                    pids.join("、")
                ));
            }
            Some(_) => {}
            None => problems.push("无法确认 BTFLy 进程是否全部退出".to_string()),
        }
        if daemon_up {
            problems.push("守护进程端口仍响应".to_string());
        }
        if !notes.is_empty() {
            problems.push(notes.join("；"));
        }
        format!("BTFLy 关闭未完成：{}", problems.join("；"))
    };
    json!({
        "ok": ok,
        "stopped": ok,
        "noop": false,
        "aborted": aborted,
        "abort_failed": abort_failed,
        "remaining_processes": remaining.as_ref().map(|rows| rows.len()),
        "detail": detail,
    })
}

// ---------------------------------------------------------------------------
// BTFLy /tasks 响应解析（多形状容错）
// ---------------------------------------------------------------------------

fn value_to_id(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn task_id_of(item: &Value) -> Option<String> {
    value_to_id(&item["id"])
        .or_else(|| value_to_id(&item["task_id"]))
        .or_else(|| value_to_id(&item["taskId"]))
        .or_else(|| value_to_id(&item["taskID"]))
        .or_else(|| value_to_id(&item["task"]["id"]))
        .or_else(|| value_to_id(&item["task"]["task_id"]))
        .or_else(|| value_to_id(&item["task"]["taskId"]))
}

fn task_status_of(item: &Value) -> String {
    item.get("status")
        .or_else(|| item.get("state"))
        .or_else(|| item.get("task_state"))
        .or_else(|| item.get("taskState"))
        .or_else(|| item.get("task").and_then(|t| t.get("status")))
        .or_else(|| item.get("task").and_then(|t| t.get("state")))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn pick_task_array(value: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = value.as_array() {
        return Some(arr);
    }
    let obj = value.as_object()?;
    for key in ["tasks", "items", "list", "rows"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            return Some(arr);
        }
    }
    None
}

fn task_array(value: &Value) -> Option<&Vec<Value>> {
    if let Some(arr) = value.as_array() {
        return Some(arr);
    }
    let obj = value.as_object()?;
    for key in ["tasks", "data", "items", "list", "rows"] {
        if let Some(v) = obj.get(key) {
            if let Some(arr) = v.as_array() {
                return Some(arr);
            }
            if let Some(arr) = pick_task_array(v) {
                return Some(arr);
            }
        }
    }
    None
}

fn parse_task_rows(value: &Value) -> Option<Vec<TaskRow>> {
    let arr = task_array(value)?;
    let mut rows = Vec::new();
    for item in arr {
        if !item.is_object() {
            continue;
        }
        let Some(id) = task_id_of(item) else {
            continue;
        };
        rows.push(TaskRow {
            id,
            status: task_status_of(item),
        });
    }
    Some(rows)
}

fn is_running_status(status: &str) -> bool {
    matches!(
        status,
        "running" | "provisioning" | "delegating" | "queued" | "starting" | "active"
    )
}

fn is_paused_status(status: &str) -> bool {
    matches!(status, "paused" | "suspended")
}

fn is_terminal_status(status: &str) -> bool {
    matches!(
        status,
        "settled"
            | "completed"
            | "complete"
            | "done"
            | "finished"
            | "solved"
            | "success"
            | "failed"
            | "error"
            | "cancelled"
            | "canceled"
            | "aborted"
    )
}

fn summarize_rows(rows: &[TaskRow]) -> Value {
    let mut running = 0u64;
    let mut paused = 0u64;
    let mut done = 0u64;
    for row in rows {
        if is_running_status(&row.status) {
            running += 1;
        } else if is_paused_status(&row.status) {
            paused += 1;
        } else if is_terminal_status(&row.status) {
            done += 1;
        }
    }
    json!({
        "total": rows.len() as u64,
        "running": running,
        "paused": paused,
        "done": done,
    })
}

/// 解析 `/api/tasks` 响应并统计 total/running/paused/done；形状无法识别返回 None。
fn parse_tasks(value: &Value) -> Option<Value> {
    parse_task_rows(value).map(|rows| summarize_rows(&rows))
}

// ---------------------------------------------------------------------------
// 文本清理 / 脱敏
// ---------------------------------------------------------------------------

fn clean_text(text: &str, max_chars: usize) -> String {
    let flattened: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let joined = flattened.split_whitespace().collect::<Vec<_>>().join(" ");
    store::truncate_chars(&joined, max_chars)
}

fn mask_bearer(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for word in text.split_whitespace() {
        if mask_next {
            out.push("***".to_string());
            mask_next = false;
            continue;
        }
        out.push(word.to_string());
        let trimmed = word.trim_end_matches([':', '：']);
        if trimmed.eq_ignore_ascii_case("bearer") {
            mask_next = true;
        }
    }
    out.join(" ")
}

fn redact_secret(text: &str, secret: Option<&str>) -> String {
    let mut out = mask_bearer(text);
    if let Some(sec) = secret.map(str::trim).filter(|s| s.chars().count() >= 4)
        && out.contains(sec)
    {
        out = out.replace(sec, "[已隐藏]");
    }
    out
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod control_tests;
