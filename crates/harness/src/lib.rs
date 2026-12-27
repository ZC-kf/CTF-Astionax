//! 中控台内置 Harness Agent 后端（M1 数据/预设 → M2 工具/Agent/适配 → M3 自动化）。
#![forbid(unsafe_code)]

pub mod adapters;
pub mod agent;
pub mod automation;
pub mod control;
pub mod model_stream;
pub mod platform;
pub mod presets;
pub mod settings;
pub mod store;
pub mod stream_agent;
pub mod tools;

use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// 所有由本 crate 接管的 `local-request` op。
pub fn handles(op: &str) -> bool {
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
            | "automation-status"
            | "handoff-ready"
            | "handoff-btfly-start"
            | "platform-info"
            | "platform-test"
            | "platform-save"
            | "platform-sync"
            | "platform-refresh"
            | "platform-check"
            | "platform-status"
            | "platform-blood"
            | "status-sync-tick"
            | "platform-dispatch-btfly"
            | "platform-apply-swarm"
            | "platform-clear-swarm"
            | "control-status"
            | "control-action"
    )
}

/// 生产入口（archive-host `local-request`）：参数固定为 `[root, workspace_id, payload_json]`。
pub fn request(op: &str, args: &[String]) -> ccb_archive::Result<Value> {
    request_with_shared(op, args, None, None)
}

/// 长驻 host 入口：允许传入进程内已打开的 Archive 与串行锁，供流式任务共享（R3）。
pub fn request_with_shared(
    op: &str,
    args: &[String],
    archive: Option<Arc<ccb_archive::Archive>>,
    archive_lock: Option<Arc<Mutex<()>>>,
) -> ccb_archive::Result<Value> {
    if args.len() != 3 {
        return Err("Harness 操作参数错误：需要 [root, workspace_id, payload]".into());
    }
    let payload: Value =
        serde_json::from_str(&args[2]).map_err(|_| "Harness 请求参数不是有效 JSON")?;
    let layout = Layout::resolve(&std::env::current_exe().unwrap_or_default());
    let secret_dir = ccb_archive::models::default_secret_dir()?;
    request_at_shared(
        &layout,
        &secret_dir,
        Path::new(&args[0]),
        &args[1],
        op,
        &payload,
        archive,
        archive_lock,
    )
}

/// 可注入布局/凭据/工作区的分发入口。
pub fn request_at(
    layout: &Layout,
    secret_dir: &Path,
    root: &Path,
    workspace_id: &str,
    op: &str,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    request_at_shared(
        layout,
        secret_dir,
        root,
        workspace_id,
        op,
        payload,
        None,
        None,
    )
}

/// 可注入分发入口（含可选共享 Archive / 串行锁）。
#[allow(clippy::too_many_arguments)]
pub fn request_at_shared(
    layout: &Layout,
    secret_dir: &Path,
    root: &Path,
    workspace_id: &str,
    op: &str,
    payload: &Value,
    archive: Option<Arc<ccb_archive::Archive>>,
    archive_lock: Option<Arc<Mutex<()>>>,
) -> ccb_archive::Result<Value> {
    store::ensure_seeded(layout)?;
    let host = tools::Host {
        layout,
        secret_dir,
        root,
        workspace_id,
        archive,
        archive_lock,
    };
    match op {
        "harness-tools" => Ok(tools::registry()),
        "harness-chat" => agent::chat(&host, payload),
        "harness-chat-start" => stream_agent::start(&host, payload),
        "harness-job-poll" => stream_agent::poll(&host, payload),
        "harness-approve" => agent::approve(&host, payload),
        "harness-cancel" => agent::cancel(layout, payload),
        "harness-session-list" => agent::session_list(layout),
        "harness-session-delete" => agent::session_delete(layout, payload),
        "harness-session" => agent::session_get(layout, payload),
        "harness-status" => agent::status(layout, secret_dir, workspace_id),
        "harness-policy-get" => agent::policy_get(layout),
        "harness-policy-set" => agent::policy_set(layout, payload),
        "harness-auto-tick" => automation::auto_tick(&host, payload),
        "settings-list" => settings::list(&host),
        "settings-set" => settings::set(&host, payload),
        "skill-list" => agent::skill_list(layout),
        "skill-load" => agent::skill_load(layout, payload),
        "skill-save" => agent::skill_save(layout, payload),
        "experience-list" => agent::experience_list(layout),
        "experience-search" => agent::experience_search(layout, payload),
        "experience-save" => agent::experience_save(layout, payload),
        "automation-get" => Ok(json!({
            "ok": true,
            "automation": store::read_automation(layout)
        })),
        "automation-status" => automation::status(&host),
        "handoff-ready" => automation::handoff_ready(&host, payload),
        "handoff-btfly-start" => automation::handoff_btfly_start(&host),
        "platform-info" => platform::info_with_payload(&host, payload),
        "platform-test" => platform::test(&host, payload),
        "platform-save" => platform::save(&host, payload),
        "platform-sync" => platform::sync(&host, payload),
        "platform-refresh" => platform::refresh(&host, payload),
        "platform-check" => platform::status::check(&host, payload),
        "platform-status" => platform::status::status(&host, payload),
        "platform-blood" => platform::status::blood(&host, payload),
        "status-sync-tick" => {
            if automation::paused_at(layout) {
                Ok(json!({
                    "ok": true,
                    "paused": true,
                    "skipped": "paused",
                    "note": "自动值守已暂停",
                    "at_ms": store::now_ms(),
                    "results": []
                }))
            } else {
                platform::status::tick(&host, payload)
            }
        }
        "platform-dispatch-btfly" => platform::dispatch_btfly(&host, payload),
        "platform-apply-swarm" => platform::apply_swarm(&host, payload),
        "platform-clear-swarm" => platform::clear_swarm(&host, payload),
        "control-status" => control::status(&host),
        "control-action" => control::action(&host, payload),
        "automation-set" => {
            let patch = payload
                .get("patch")
                .filter(|v| v.is_object())
                .ok_or("缺少必填参数：patch（必须是 JSON 对象）")?;
            let automation = store::merge_automation(layout, patch)?;
            Ok(json!({"ok": true, "automation": automation}))
        }
        other => Err(format!("未知 Harness 操作：{other}").into()),
    }
}

#[cfg(test)]
mod tests;
