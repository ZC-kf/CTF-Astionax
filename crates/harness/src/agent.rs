//! 内置 Harness Agent：技能、经验、策略、会话事件、模型循环与确认。
use crate::store;
use crate::tools::{self, Host, Workspace};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

const CTX_MAX_BYTES: usize = 24 * 1024;
const TRANSCRIPT_MAX_ITEMS: usize = 12;
const TRANSCRIPT_ITEM_CHARS: usize = 500;
const TOOL_INDEX_MAX_CHARS: usize = 7000;
const SKILL_BODY_MAX_CHARS: usize = 3000;
const RULES_MAX_CHARS: usize = 4000;
const RESULT_MAX_CHARS: usize = 900;
const MAX_ACTIONS_PER_STEP: usize = 4;

pub const SYSTEM_PROMPT: &str = "你是中控台内置 Agent，可查询、操作并设置整个比赛系统（赛事、题目、材料、复核、交接、自动化、技能与经验）。\n只输出一个 JSON 对象，不要 markdown 代码栏，格式：\n{\"say\":\"给用户看的中文简短回复\",\"done\":true|false,\"actions\":[{\"tool\":\"工具名\",\"args\":{...}}],\"ask\":\"可选提问\"}\n规则：\n1. 只能使用 context.tool_index 中列出的工具，不得编造工具或结果。\n2. 不得读取密钥、令牌或账号凭据，不得输出本机绝对路径。\n3. T2 动作会进入人工确认，不要假装已执行，等待确认结果。\n4. 拿不准时先用只读工具查询；信息不足时用 ask 向用户确认。\n5. 需要多步时先给出少量 actions，等待工具结果后再决定下一步；无动作时 done=true。\n6. context 中包含 state、transcript、skills、experiences、rules；可用 skill_load 读取技能全文。";

// ---------------------------------------------------------------------------
// 技能
// ---------------------------------------------------------------------------

pub fn valid_skill_name(name: &str) -> bool {
    (2..=40).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn skill_list(layout: &ccb_domain::layout::Layout) -> ccb_archive::Result<Value> {
    let state = store::skills_state(layout);
    let mut rows: Vec<Value> = vec![];
    let dir = store::skills_dir(layout);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(json!({"ok": true, "skills": []}));
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !valid_skill_name(&name) {
            continue;
        }
        let path = entry.path().join("SKILL.md");
        if !path.is_file() {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap_or_default();
        let meta = crate::presets::parse_skill(&content);
        let description = meta
            .as_ref()
            .and_then(|m| m.field("description"))
            .unwrap_or("")
            .to_string();
        let trigger = meta
            .as_ref()
            .and_then(|m| m.field("trigger"))
            .unwrap_or("")
            .to_string();
        let risk = meta
            .as_ref()
            .and_then(|m| m.field("risk"))
            .unwrap_or("T0")
            .to_string();
        let source = if store::skill_is_user_owned(&state, &name) {
            "user"
        } else {
            "builtin"
        };
        rows.push(json!({
            "name": name,
            "description": store::truncate_chars(&description, 200),
            "trigger": store::truncate_chars(&trigger, 200),
            "source": source,
            "enabled": store::skill_enabled(&state, &name),
            "risk": risk
        }));
    }
    rows.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .cmp(b["name"].as_str().unwrap_or(""))
    });
    Ok(json!({"ok": true, "skills": rows}))
}

fn skill_item(layout: &ccb_domain::layout::Layout, name: &str) -> ccb_archive::Result<Value> {
    let list = skill_list(layout)?;
    list["skills"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"].as_str() == Some(name)))
        .cloned()
        .ok_or_else(|| format!("未找到技能：{name}").into())
}

pub fn skill_load(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !valid_skill_name(name) {
        return Err("技能名称无效（仅小写字母、数字、短横线，2–40 字符）".into());
    }
    let path = store::skills_dir(layout).join(name).join("SKILL.md");
    let content = fs::read_to_string(&path).map_err(|_| format!("未找到技能：{name}"))?;
    let state = store::skills_state(layout);
    let source = if store::skill_is_user_owned(&state, name) {
        "user"
    } else {
        "builtin"
    };
    Ok(json!({
        "ok": true,
        "name": name,
        "content": content,
        "source": source,
        "enabled": store::skill_enabled(&state, name)
    }))
}

pub fn skill_save(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !valid_skill_name(name) {
        return Err("技能名称无效（仅小写字母、数字、短横线，2–40 字符）".into());
    }
    let content = payload.get("content").and_then(Value::as_str);
    let enabled = payload.get("enabled").and_then(Value::as_bool);
    if content.is_none() && enabled.is_none() {
        return Err("缺少需要保存的技能内容或启用状态".into());
    }
    let path = store::skills_dir(layout).join(name).join("SKILL.md");
    if let Some(content) = content {
        if content.chars().count() > 20000 {
            return Err("技能正文不能超过 20000 字符".into());
        }
        if crate::presets::parse_skill(content).is_none() {
            return Err("技能正文必须包含 YAML frontmatter（--- ... ---）".into());
        }
        store::atomic_write(&path, content.as_bytes())?;
        store::set_skill_state_flag(layout, name, None, true)?;
    } else if !path.is_file() {
        return Err(format!("未找到技能：{name}").into());
    }
    if let Some(enabled) = enabled {
        store::set_skill_state_flag(layout, name, Some(enabled), false)?;
    }
    let item = skill_item(layout, name)?;
    let mut out = item.clone();
    out["ok"] = json!(true);
    out["skill"] = item;
    Ok(out)
}

// ---------------------------------------------------------------------------
// 经验
// ---------------------------------------------------------------------------

fn text_ok(value: &str, max: usize) -> bool {
    let count = value.chars().count();
    count > 0 && count <= max
}

fn next_experience_id(rows: &[Value]) -> String {
    let max = rows
        .iter()
        .filter_map(|row| row["id"].as_str())
        .filter_map(|id| id.strip_prefix('e'))
        .filter(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|suffix| suffix.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    format!("e{:04}", max + 1)
}

pub fn experience_list(layout: &ccb_domain::layout::Layout) -> ccb_archive::Result<Value> {
    let mut rows = store::read_experiences(layout);
    rows.sort_by(|a, b| {
        b["created_ms"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["created_ms"].as_u64().unwrap_or(0))
    });
    Ok(json!({"ok": true, "experiences": rows, "count": rows.len()}))
}

pub fn experience_search(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let query = payload
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let scope = payload
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let limit = payload
        .get("limit")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .map(|n| n.min(8) as usize)
        .unwrap_or(4);
    let tokens: Vec<&str> = query.split_whitespace().filter(|t| !t.is_empty()).collect();
    let mut rows = store::read_experiences(layout);
    let mut indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row["enabled"].as_bool() != Some(false)
                && row["confidence"].as_str() == Some("confirmed")
                && scope
                    .as_deref()
                    .is_none_or(|s| row["scope"].as_str() == Some(s))
        })
        .filter(|(_, row)| {
            if tokens.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {}",
                row["trigger"].as_str().unwrap_or(""),
                row["lesson"].as_str().unwrap_or(""),
                row["scope"].as_str().unwrap_or("")
            )
            .to_lowercase();
            tokens.iter().any(|token| hay.contains(token))
        })
        .map(|(i, _)| i)
        .collect();
    if tokens.is_empty() {
        indices.sort_by(|&a, &b| {
            let ra = &rows[a];
            let rb = &rows[b];
            rb["created_ms"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&ra["created_ms"].as_u64().unwrap_or(0))
                .then_with(|| {
                    rb["last_used_ms"]
                        .as_u64()
                        .unwrap_or(0)
                        .cmp(&ra["last_used_ms"].as_u64().unwrap_or(0))
                })
                .then_with(|| {
                    rb["id"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(ra["id"].as_str().unwrap_or(""))
                })
        });
    } else {
        indices.sort_by(|&a, &b| {
            let ra = &rows[a];
            let rb = &rows[b];
            rb["last_used_ms"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&ra["last_used_ms"].as_u64().unwrap_or(0))
                .then_with(|| {
                    rb["created_ms"]
                        .as_u64()
                        .unwrap_or(0)
                        .cmp(&ra["created_ms"].as_u64().unwrap_or(0))
                })
                .then_with(|| {
                    rb["id"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(ra["id"].as_str().unwrap_or(""))
                })
        });
    }
    indices.truncate(limit);
    let now = store::now_ms();
    let mut items = vec![];
    for idx in &indices {
        let uses = rows[*idx]["uses"].as_u64().unwrap_or(0).saturating_add(1);
        rows[*idx]["uses"] = json!(uses);
        rows[*idx]["last_used_ms"] = json!(now);
        items.push(rows[*idx].clone());
    }
    if !indices.is_empty() {
        store::write_experiences(layout, &rows)?;
    }
    Ok(json!({"ok": true, "items": items}))
}

pub fn experience_save(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let mut rows = store::read_experiences(layout);
    let delete = payload
        .get("delete")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let raw_id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if delete {
        let Some(id) = raw_id else {
            return Err("删除经验时必须提供 id".into());
        };
        let before = rows.len();
        rows.retain(|row| row["id"].as_str() != Some(id));
        if rows.len() == before {
            return Err(format!("未找到经验：{id}").into());
        }
        store::write_experiences(layout, &rows)?;
        return Ok(json!({
            "ok": true,
            "deleted": id,
            "experiences": rows,
            "count": rows.len()
        }));
    }
    if let Some(id) = raw_id {
        let Some(row) = rows.iter_mut().find(|row| row["id"].as_str() == Some(id)) else {
            return Err(format!("未找到经验：{id}").into());
        };
        if let Some(scope) = payload.get("scope").and_then(Value::as_str) {
            let scope = scope.trim();
            if scope.is_empty() || scope.chars().count() > 40 {
                return Err("scope 需为 1–40 个字符".into());
            }
            row["scope"] = json!(scope);
        }
        if let Some(trigger) = payload.get("trigger") {
            let trigger = trigger.as_str().map(str::trim).unwrap_or("");
            if !text_ok(trigger, 300) {
                return Err("trigger 需为 1–300 个字符".into());
            }
            row["trigger"] = json!(trigger);
        }
        if let Some(lesson) = payload.get("lesson") {
            let lesson = lesson.as_str().map(str::trim).unwrap_or("");
            if !text_ok(lesson, 500) {
                return Err("lesson 需为 1–500 个字符".into());
            }
            row["lesson"] = json!(lesson);
        }
        if let Some(confidence) = payload.get("confidence").and_then(Value::as_str) {
            if !matches!(confidence, "confirmed" | "candidate") {
                return Err("confidence 只能是 confirmed 或 candidate".into());
            }
            row["confidence"] = json!(confidence);
        }
        if let Some(enabled) = payload.get("enabled").and_then(Value::as_bool) {
            row["enabled"] = json!(enabled);
        }
        let updated = row.clone();
        store::write_experiences(layout, &rows)?;
        return Ok(json!({
            "ok": true,
            "experience": updated,
            "experiences": rows,
            "count": rows.len()
        }));
    }
    let trigger = payload
        .get("trigger")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !text_ok(trigger, 300) {
        return Err("trigger 需为 1–300 个字符".into());
    }
    let lesson = payload
        .get("lesson")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !text_ok(lesson, 500) {
        return Err("lesson 需为 1–500 个字符".into());
    }
    let scope = payload
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("global");
    if scope.chars().count() > 40 {
        return Err("scope 需为 1–40 个字符".into());
    }
    let confidence = payload
        .get("confidence")
        .and_then(Value::as_str)
        .unwrap_or("confirmed");
    if !matches!(confidence, "confirmed" | "candidate") {
        return Err("confidence 只能是 confirmed 或 candidate".into());
    }
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let id = next_experience_id(&rows);
    let now = store::now_ms();
    let row = json!({
        "id": id,
        "scope": scope,
        "trigger": trigger,
        "lesson": lesson,
        "confidence": confidence,
        "source": "user",
        "created_ms": now,
        "uses": 0,
        "last_used_ms": 0,
        "enabled": enabled
    });
    rows.push(row.clone());
    store::write_experiences(layout, &rows)?;
    Ok(json!({
        "ok": true,
        "experience": row,
        "experiences": rows,
        "count": rows.len()
    }))
}

pub(crate) fn extract_correction(text: &str) -> Option<String> {
    let t = text.trim();
    for prefix in ["记住", "以后", "纠正"] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let rest = rest
                .trim_start_matches([':', '：', ',', '，', ' ', '\t'])
                .trim();
            if !rest.is_empty() && rest.chars().count() < t.chars().count() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

pub(crate) fn add_candidate(
    layout: &ccb_domain::layout::Layout,
    lesson: &str,
) -> ccb_archive::Result<Option<String>> {
    let lesson = store::truncate_chars(lesson.trim(), 300);
    if lesson.is_empty() {
        return Ok(None);
    }
    let mut rows = store::read_experiences(layout);
    let id = next_experience_id(&rows);
    rows.push(json!({
        "id": id,
        "scope": "global",
        "trigger": "用户偏好",
        "lesson": lesson,
        "confidence": "candidate",
        "source": "user",
        "created_ms": store::now_ms(),
        "uses": 0,
        "last_used_ms": 0,
        "enabled": true
    }));
    store::write_experiences(layout, &rows)?;
    Ok(Some(id))
}

// ---------------------------------------------------------------------------
// 策略
// ---------------------------------------------------------------------------

pub fn policy_get(layout: &ccb_domain::layout::Layout) -> ccb_archive::Result<Value> {
    Ok(json!({"ok": true, "policy": store::read_policy(layout)}))
}

pub fn policy_set(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let tool = payload
        .get("tool")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少必填参数：tool")?;
    let allow = payload
        .get("allow")
        .and_then(Value::as_bool)
        .ok_or("缺少必填参数：allow（布尔值）")?;
    let Some(tier) = tools::tier_of(tool) else {
        return Err(format!("未知工具：{tool}").into());
    };
    if tier != "T2" {
        return Err("只有 T2 工具可以加入始终允许名单".into());
    }
    let policy = store::read_policy(layout);
    let mut list: Vec<String> = policy["allow"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if allow {
        if !list.iter().any(|x| x == tool) {
            list.push(tool.to_string());
        }
    } else {
        list.retain(|x| x != tool);
    }
    let policy = store::write_policy(layout, list)?;
    Ok(json!({"ok": true, "policy": policy}))
}

// ---------------------------------------------------------------------------
// 会话事件
// ---------------------------------------------------------------------------

fn session_path(layout: &ccb_domain::layout::Layout, id: &str) -> PathBuf {
    store::sessions_dir(layout).join(format!("{id}.jsonl"))
}

fn cancel_path(layout: &ccb_domain::layout::Layout, id: &str) -> PathBuf {
    store::sessions_dir(layout).join(format!("{id}.cancel"))
}

pub fn read_events(layout: &ccb_domain::layout::Layout, id: &str) -> Vec<Value> {
    store::read_jsonl(&session_path(layout, id))
}

pub fn push_event(
    layout: &ccb_domain::layout::Layout,
    id: &str,
    event: Value,
) -> ccb_archive::Result<()> {
    let mut event = event;
    if event.get("ts").and_then(Value::as_u64).is_none() {
        event["ts"] = json!(store::now_ms());
    }
    store::append_jsonl(&session_path(layout, id), &event)
}

fn push_note(layout: &ccb_domain::layout::Layout, id: &str, text: &str) -> ccb_archive::Result<()> {
    push_event(
        layout,
        id,
        json!({"type": "note", "text": store::sanitize_for_model(text)}),
    )
}

fn consume_cancel(layout: &ccb_domain::layout::Layout, id: &str) -> bool {
    let path = cancel_path(layout, id);
    if path.is_file() {
        let _ = fs::remove_file(&path);
        true
    } else {
        false
    }
}

pub fn cancel(layout: &ccb_domain::layout::Layout, payload: &Value) -> ccb_archive::Result<Value> {
    let id = payload
        .get("session")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !store::valid_session_id(id) {
        return Err("会话编号无效".into());
    }
    fs::create_dir_all(store::sessions_dir(layout))
        .map_err(|e| format!("无法创建会话目录：{e}"))?;
    store::atomic_write(
        &cancel_path(layout, id),
        store::now_ms().to_string().as_bytes(),
    )?;
    Ok(json!({"ok": true, "session": id}))
}

fn session_title(events: &[Value]) -> String {
    events
        .iter()
        .find(|ev| ev["type"].as_str() == Some("user"))
        .and_then(|ev| ev["text"].as_str())
        .map(|text| store::truncate_chars(text.trim(), 40))
        .unwrap_or_default()
}

pub fn session_list(layout: &ccb_domain::layout::Layout) -> ccb_archive::Result<Value> {
    let mut rows: Vec<(u64, Value)> = vec![];
    let dir = store::sessions_dir(layout);
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !store::valid_session_id(id) {
                continue;
            }
            let events = read_events(layout, id);
            let updated_ms = events
                .iter()
                .rev()
                .find_map(|ev| ev["ts"].as_u64())
                .or_else(|| {
                    fs::metadata(&path)
                        .ok()?
                        .modified()
                        .ok()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_millis() as u64)
                })
                .unwrap_or(0);
            rows.push((
                updated_ms,
                json!({
                    "id": id,
                    "title": session_title(&events),
                    "updated_ms": updated_ms,
                    "events": events.len()
                }),
            ));
        }
    }
    rows.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1["id"].as_str().cmp(&a.1["id"].as_str()))
    });
    rows.truncate(30);
    Ok(json!({
        "ok": true,
        "sessions": rows.into_iter().map(|(_, row)| row).collect::<Vec<_>>()
    }))
}

/// 删除历史会话及其关联记录（取消标记与流式任务文件），不触碰其他会话。
pub fn session_delete(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let id = payload
        .get("sessionId")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !store::valid_session_id(id) {
        return Err("会话编号无效".into());
    }
    let path = session_path(layout, id);
    if !path.is_file() {
        return Err(format!("未找到会话：{id}").into());
    }
    let jobs = store::harness_dir(layout).join("jobs");
    let mut removed_jobs = 0usize;
    if let Ok(entries) = fs::read_dir(&jobs) {
        let mut job_ids: Vec<String> = Vec::new();
        for entry in entries.flatten() {
            let meta = entry.path();
            if meta.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let owner = store::read_json(&meta)
                .and_then(|v| v.get("session").and_then(Value::as_str).map(str::to_owned));
            if owner.as_deref() != Some(id) {
                continue;
            }
            if let Some(job) = meta.file_stem().and_then(|s| s.to_str())
                && !job.is_empty()
                && !job.contains('/')
                && !job.contains('\\')
                && !job.contains("..")
            {
                job_ids.push(job.to_string());
            }
        }
        for job in &job_ids {
            let prefix = format!("{job}.");
            if let Ok(files) = fs::read_dir(&jobs) {
                for item in files.flatten() {
                    if item.file_name().to_string_lossy().starts_with(&prefix) {
                        let _ = fs::remove_file(item.path());
                    }
                }
            }
            removed_jobs += 1;
        }
    }
    let cancel = cancel_path(layout, id);
    if cancel.is_file() {
        let _ = fs::remove_file(&cancel);
    }
    fs::remove_file(&path).map_err(|e| format!("无法删除会话：{e}"))?;
    Ok(json!({
        "ok": true,
        "session": id,
        "removed_jobs": removed_jobs
    }))
}

pub fn session_get(
    layout: &ccb_domain::layout::Layout,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    let id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !store::valid_session_id(id) {
        return Err("会话编号无效".into());
    }
    if !session_path(layout, id).is_file() {
        return Err(format!("未找到会话：{id}").into());
    }
    let events = read_events(layout, id);
    Ok(json!({
        "ok": true,
        "id": id,
        "events": events,
        "title": session_title(&events)
    }))
}

fn count_files(dir: &std::path::Path, ext: &str) -> usize {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some(ext))
                .count()
        })
        .unwrap_or(0)
}

pub fn status(
    layout: &ccb_domain::layout::Layout,
    secret_dir: &std::path::Path,
    workspace_id: &str,
) -> ccb_archive::Result<Value> {
    let model = tools::model_summary(layout, secret_dir)?;
    let sessions = count_files(&store::sessions_dir(layout), "jsonl");
    let skills = skill_list(layout)?["skills"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    let experiences = store::read_experiences(layout).len();
    let automation = store::read_automation(layout);
    Ok(json!({
        "ok": true,
        "model": model,
        "sessions": sessions,
        "skills": skills,
        "experiences": experiences,
        "automation": automation,
        "workspace_id": workspace_id
    }))
}

// ---------------------------------------------------------------------------
// 模型回复解析
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedReply {
    pub plain: bool,
    pub say: String,
    pub done: bool,
    pub actions: Vec<Value>,
    pub ask: String,
}

fn plain_reply(text: &str) -> ParsedReply {
    ParsedReply {
        plain: true,
        say: text.to_string(),
        done: true,
        actions: vec![],
        ask: String::new(),
    }
}

pub fn parse_model_reply(raw: &str) -> ParsedReply {
    let mut text = raw.trim().to_string();
    if text.starts_with("```") {
        let without_first = match text.find('\n') {
            Some(idx) => text[idx + 1..].trim_end().to_string(),
            None => String::new(),
        };
        text = without_first
            .strip_suffix("```")
            .unwrap_or(&without_first)
            .trim()
            .to_string();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return plain_reply(trimmed);
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return plain_reply(trimmed);
    };
    let Some(obj) = value.as_object() else {
        return plain_reply(trimmed);
    };
    if !["say", "done", "actions", "ask"]
        .iter()
        .any(|key| obj.contains_key(*key))
    {
        return plain_reply(trimmed);
    }
    let say = obj
        .get("say")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let ask = obj
        .get("ask")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let actions = obj
        .get("actions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let done = obj
        .get("done")
        .and_then(Value::as_bool)
        .unwrap_or(actions.is_empty() && ask.is_empty());
    ParsedReply {
        plain: false,
        say,
        done,
        actions,
        ask,
    }
}

// ---------------------------------------------------------------------------
// 上下文构建
// ---------------------------------------------------------------------------

struct RawContext {
    state: Value,
    transcript: Vec<Value>,
    tools: Vec<Value>,
    skills: Vec<Value>,
    skill_bodies: Vec<Value>,
    experiences: Vec<Value>,
    rules: String,
    last_results: Vec<Value>,
    step: u64,
    max_steps: u64,
}

struct Caps {
    tasks: usize,
    transcript: usize,
    results: usize,
    result_chars: usize,
    tool_desc: usize,
    tool_args: usize,
    skills: usize,
    body_chars: usize,
    exp: usize,
    rules: usize,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            tasks: 60,
            transcript: TRANSCRIPT_MAX_ITEMS,
            results: MAX_ACTIONS_PER_STEP,
            result_chars: RESULT_MAX_CHARS,
            tool_desc: 80,
            tool_args: 60,
            skills: 30,
            body_chars: SKILL_BODY_MAX_CHARS,
            exp: 4,
            rules: RULES_MAX_CHARS,
        }
    }
}

impl Caps {
    fn reduce(&mut self) -> bool {
        if self.tasks > 0 {
            self.tasks /= 2;
            return true;
        }
        if self.transcript > 0 {
            self.transcript /= 2;
            return true;
        }
        if self.result_chars > 120 {
            self.result_chars = (self.result_chars / 2).max(120);
            return true;
        }
        if self.results > 0 {
            self.results /= 2;
            return true;
        }
        if self.tool_args > 0 {
            self.tool_args = self.tool_args.saturating_sub(30);
            return true;
        }
        if self.tool_desc > 25 {
            self.tool_desc = (self.tool_desc * 2 / 3).max(25);
            return true;
        }
        if self.skills > 0 {
            self.skills /= 2;
            return true;
        }
        if self.body_chars > 0 {
            self.body_chars /= 2;
            return true;
        }
        if self.exp > 0 {
            self.exp /= 2;
            return true;
        }
        if self.rules > 0 {
            self.rules /= 2;
            return true;
        }
        if self.tool_desc > 0 {
            self.tool_desc = self.tool_desc.saturating_sub(15);
            return true;
        }
        false
    }
}

fn truncate_tool_index(tools: &mut [Value], max_chars: usize) {
    let size = serde_json::to_string(tools)
        .map(|s| s.chars().count())
        .unwrap_or(0);
    if size <= max_chars {
        return;
    }
    for level in 0..4 {
        let cap = match level {
            0 => 50,
            1 => 30,
            2 => 16,
            _ => 8,
        };
        for tool in tools.iter_mut() {
            if let Some(desc) = tool["description"].as_str() {
                let cut = store::truncate_chars(desc, cap);
                tool["description"] = json!(cut);
            }
            if level >= 2
                && let Some(obj) = tool.as_object_mut()
            {
                obj.remove("args");
            }
        }
        let size = serde_json::to_string(tools)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        if size <= max_chars {
            break;
        }
    }
}

fn assemble_context(raw: &RawContext, caps: &Caps) -> Value {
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
        .map(|tool| {
            let mut out = tool.clone();
            if let Some(desc) = tool["description"].as_str() {
                out["description"] = json!(store::truncate_chars(desc, caps.tool_desc));
            }
            if let Some(args) = tool["args"].as_object() {
                let mut trimmed = serde_json::Map::new();
                if caps.tool_args > 0 {
                    for (k, v) in args {
                        let text = v.as_str().unwrap_or("");
                        trimmed.insert(
                            k.clone(),
                            json!(store::truncate_chars(text, caps.tool_args)),
                        );
                    }
                }
                out["args"] = Value::Object(trimmed);
            }
            out
        })
        .collect();
    let mut tools_value = Value::Array(tools);
    if let Some(list) = tools_value.as_array_mut() {
        truncate_tool_index(list, TOOL_INDEX_MAX_CHARS);
    }
    let skills: Vec<Value> = raw.skills.iter().take(caps.skills).cloned().collect();
    let skill_bodies: Vec<Value> = raw
        .skill_bodies
        .iter()
        .map(|body| {
            let mut out = body.clone();
            if let Some(content) = body["content"].as_str() {
                out["content"] = json!(store::truncate_chars(content, caps.body_chars));
            }
            out
        })
        .collect();
    let experiences: Vec<Value> = raw.experiences.iter().take(caps.exp).cloned().collect();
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
                out["summary"] = json!(store::truncate_chars(summary, caps.result_chars));
            }
            if let Some(error) = row.get("error").and_then(Value::as_str) {
                out["error"] = json!(store::truncate_chars(error, caps.result_chars));
            }
            out
        })
        .collect();
    json!({
        "state": state,
        "transcript": transcript,
        "tool_index": tools_value,
        "skills": skills,
        "skill_bodies": skill_bodies,
        "experiences": experiences,
        "rules": rules,
        "step": raw.step,
        "max_steps": raw.max_steps,
        "last_results": results
    })
}

fn collect_transcript(events: &[Value]) -> Vec<Value> {
    let mut rows = vec![];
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

fn collect_skill_bodies(layout: &ccb_domain::layout::Layout, events: &[Value]) -> Vec<Value> {
    let mut names: Vec<String> = vec![];
    for ev in events {
        if ev["type"].as_str() != Some("tool") || ev["ok"].as_bool() != Some(true) {
            continue;
        }
        if ev["tool"].as_str() != Some("skill_load") {
            continue;
        }
        if let Some(name) = ev["args"]["name"].as_str().map(str::trim)
            && !name.is_empty()
        {
            names.retain(|x| x != name);
            names.push(name.to_string());
        }
    }
    let mut out = vec![];
    for name in names.iter().rev().take(2).rev() {
        if let Ok(loaded) = skill_load(layout, &json!({"name": name}))
            && let Some(content) = loaded["content"].as_str()
        {
            let body =
                store::truncate_chars(&store::sanitize_for_model(content), SKILL_BODY_MAX_CHARS);
            out.push(json!({"name": name, "content": body}));
        }
    }
    out
}

fn collect_experiences(layout: &ccb_domain::layout::Layout) -> Vec<Value> {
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
            .then_with(|| {
                b["id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(a["id"].as_str().unwrap_or(""))
            })
    });
    rows.truncate(4);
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

fn compact_state(ws: &Workspace) -> Value {
    match ws.snapshot() {
        Ok(snap) => tools::compact_snapshot(&snap, 60),
        Err(_) => json!({
            "contests": [],
            "tasks": [],
            "counts": {"contests": 0, "tasks": 0},
            "error": "无法读取赛况"
        }),
    }
}

fn tool_index_raw() -> Vec<Value> {
    tools::SPECS
        .iter()
        .map(|spec| {
            let mut args = serde_json::Map::new();
            for (k, v) in spec.args {
                args.insert((*k).to_string(), json!(v));
            }
            json!({
                "name": spec.name,
                "description": spec.description,
                "tier": spec.tier,
                "args": Value::Object(args)
            })
        })
        .collect()
}

fn build_context(
    host: &Host,
    ws: &Workspace,
    session: &str,
    step: u64,
    max_steps: u64,
    last_results: &[Value],
) -> ccb_archive::Result<Value> {
    let events = read_events(host.layout, session);
    let mut transcript = collect_transcript(&events);
    transcript.truncate(60);
    let skills = skill_list(host.layout)
        .ok()
        .and_then(|v| v["skills"].as_array().cloned())
        .map(|rows| {
            rows.iter()
                .take(30)
                .map(|row| {
                    json!({
                        "name": row["name"],
                        "description": store::truncate_chars(
                            &store::sanitize_for_model(row["description"].as_str().unwrap_or("")),
                            120
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let raw = RawContext {
        state: compact_state(ws),
        transcript,
        tools: tool_index_raw(),
        skills,
        skill_bodies: collect_skill_bodies(host.layout, &events),
        experiences: collect_experiences(host.layout),
        rules: store::truncate_chars(
            &store::sanitize_for_model(&store::read_rules(host.layout)),
            RULES_MAX_CHARS,
        ),
        last_results: last_results.to_vec(),
        step,
        max_steps,
    };
    let mut caps = Caps::default();
    loop {
        let ctx = assemble_context(&raw, &caps);
        let size = serde_json::to_string(&ctx)?.len();
        if size <= CTX_MAX_BYTES {
            return Ok(ctx);
        }
        if !caps.reduce() {
            return Ok(ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// 对话与确认
// ---------------------------------------------------------------------------

/// 旧版单轮 JSON 文本协议聊天：不启用 thinking / 原生 tool_calls（由 stream_agent 承担思考模式
/// 多步工具调用），因此请求历史中没有 `reasoning_content` 字段，不存在该字段缺失导致的 HTTP 400。
/// 思考模式多步工具调用的 reasoning_content 回传修复在 `stream_agent.rs`。
pub fn chat(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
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
    if words > 4000 {
        return Err("消息过长（最多 4000 字）".into());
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
        .map(|n| n.clamp(1, 12))
        .unwrap_or_else(|| automation["max_steps"].as_u64().unwrap_or(6).clamp(1, 12));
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
                store::session_id_at(store::now_ms())
            }
        }
        None => store::session_id_at(store::now_ms()),
    };
    let ws = Workspace::open(host.root, host.workspace_id)?;
    push_event(host.layout, &session, json!({"type": "user", "text": text}))?;
    let candidate = extract_correction(&text)
        .map(|lesson| add_candidate(host.layout, &lesson))
        .transpose()?
        .flatten();

    let mut steps_used = 0u64;
    let mut steps_out: Vec<Value> = vec![];
    let mut pending_out: Vec<Value> = vec![];
    let mut last_results: Vec<Value> = vec![];
    let mut last_say = String::new();
    let mut reply = String::new();
    let mut finished = false;
    let mut pending_stop = false;
    let mut canceled = false;
    let mut maxed = false;
    let mut step = 0u64;

    while step < max_steps {
        if consume_cancel(host.layout, &session) {
            canceled = true;
            push_note(host.layout, &session, "已停止")?;
            finished = true;
            break;
        }
        step += 1;
        steps_used = step;
        let context = build_context(host, &ws, &session, step, max_steps, &last_results)?;
        let question = if step == 1 {
            store::truncate_chars(&text, 2000)
        } else {
            format!("继续执行用户请求（第 {step}/{max_steps} 步），请按系统提示输出 JSON。")
        };
        let ai_payload = json!({
            "system": SYSTEM_PROMPT,
            "question": question,
            "context": context
        });
        let ai = match ccb_archive::models::request_at(
            host.layout,
            host.secret_dir,
            "console-ai",
            &[ai_payload.to_string()],
        ) {
            Ok(v) => v,
            Err(e) => {
                let message = e.to_string();
                push_note(
                    host.layout,
                    &session,
                    &format!("模型调用失败：{}", store::sanitize_for_model(&message)),
                )?;
                return Err(message.into());
            }
        };
        let model_text = ai
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if model_text.trim().is_empty() {
            push_note(host.layout, &session, "模型返回为空")?;
            return Err("模型返回为空".into());
        }
        let parsed = parse_model_reply(&model_text);
        if parsed.plain {
            reply = parsed.say.clone();
            finished = true;
            break;
        }
        if !parsed.say.is_empty() {
            last_say = parsed.say.clone();
        }
        let mut actions = parsed.actions.clone();
        if actions.len() > MAX_ACTIONS_PER_STEP {
            actions.truncate(MAX_ACTIONS_PER_STEP);
            push_note(host.layout, &session, "单步动作超过 4 个，已忽略多余动作")?;
        }
        let mut step_results: Vec<Value> = vec![];
        for action in &actions {
            if consume_cancel(host.layout, &session) {
                canceled = true;
                push_note(host.layout, &session, "已停止")?;
                finished = true;
                break;
            }
            let Some(tool) = action
                .get("tool")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                push_note(host.layout, &session, "忽略缺少工具名的动作")?;
                continue;
            };
            let args = action.get("args").cloned().unwrap_or_else(|| json!({}));
            if !args.is_object() {
                push_note(
                    host.layout,
                    &session,
                    &format!("忽略参数格式错误的动作：{tool}"),
                )?;
                continue;
            }
            let tier = tools::tier_of(tool);
            if tier == Some("T2") && !store::policy_allows(host.layout, tool) {
                let label = tools::label_of(tool).to_string();
                let id = format!("p{}{:02}", store::now_ms(), store::next_seq() % 100);
                push_event(
                    host.layout,
                    &session,
                    json!({
                        "type": "pending",
                        "id": id,
                        "tool": tool,
                        "args": args,
                        "tier": "T2"
                    }),
                )?;
                pending_out.push(json!({
                    "id": id,
                    "tool": tool,
                    "args": store::sanitize_json(&args),
                    "label": label
                }));
                reply = format!("{}（等待确认：{}）", parsed.say, label);
                pending_stop = true;
                break;
            }
            let started = Instant::now();
            let outcome = tools::execute(host, &ws, tool, &args);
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
                "args": store::sanitize_json(&args),
                "tier": tier.unwrap_or("T3"),
                "ok": ok,
                "summary": summary,
                "duration_ms": duration_ms
            });
            if let Some(err) = &error {
                tool_event["error"] = json!(err);
            }
            push_event(host.layout, &session, tool_event)?;
            let mut step_row = json!({
                "tool": tool,
                "tier": tier.unwrap_or("T3"),
                "ok": ok,
                "summary": summary
            });
            if let Some(err) = &error {
                step_row["error"] = json!(err);
            }
            steps_out.push(step_row.clone());
            step_results.push(step_row);
        }
        last_results = step_results;
        if canceled || pending_stop {
            break;
        }
        if !parsed.ask.is_empty() {
            reply = if last_say.is_empty() {
                parsed.ask.clone()
            } else {
                format!("{last_say}\n{}", parsed.ask)
            };
            finished = true;
            break;
        }
        if parsed.done {
            reply = if parsed.say.is_empty() {
                last_say.clone()
            } else {
                parsed.say.clone()
            };
            if reply.is_empty() && !steps_out.is_empty() {
                reply = "已完成。".to_string();
            }
            finished = true;
            break;
        }
    }
    if canceled && reply.is_empty() {
        reply = "已停止".to_string();
    }
    if !finished && !pending_stop {
        maxed = true;
        push_note(host.layout, &session, "达到步数上限")?;
    }
    if maxed && reply.is_empty() {
        reply = last_say.clone();
        if reply.is_empty() {
            reply = "达到步数上限".to_string();
        }
    }
    if reply.is_empty() {
        reply = last_say.clone();
    }
    push_event(
        host.layout,
        &session,
        json!({"type": "assistant", "text": reply}),
    )?;
    push_event(
        host.layout,
        &session,
        json!({"type": "done", "text": reply}),
    )?;
    let done = pending_out.is_empty();
    let mut out = json!({
        "ok": true,
        "session": session,
        "reply": reply,
        "done": done,
        "pending": pending_out,
        "steps": steps_out,
        "steps_used": steps_used
    });
    if let Some(id) = candidate {
        out["candidate"] = json!(id);
    }
    Ok(out)
}

pub fn approve(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    let session = payload
        .get("session")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !store::valid_session_id(session) {
        return Err("会话编号无效".into());
    }
    let id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少待确认动作编号")?;
    let decision = payload
        .get("decision")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !matches!(decision, "once" | "always" | "deny") {
        return Err("确认决定只能是 once、always 或 deny".into());
    }
    let events = read_events(host.layout, session);
    let mut pending: Option<Value> = None;
    let mut handled = false;
    for ev in &events {
        match ev["type"].as_str() {
            Some("pending") if ev["id"].as_str() == Some(id) => {
                if pending.is_none() {
                    pending = Some(ev.clone());
                }
            }
            Some("approval") if ev["id"].as_str() == Some(id) => handled = true,
            _ => {}
        }
    }
    let Some(pending) = pending else {
        return Err("没有此待确认动作".into());
    };
    if handled {
        return Err("没有此待确认动作".into());
    }
    let tool = pending["tool"].as_str().unwrap_or("").to_string();
    let args = pending.get("args").cloned().unwrap_or_else(|| json!({}));
    let args = if args.is_object() { args } else { json!({}) };
    let tier = tools::tier_of(&tool).unwrap_or("T3");
    if decision == "deny" {
        push_event(
            host.layout,
            session,
            json!({
                "type": "approval",
                "id": id,
                "decision": "deny",
                "executed": false,
                "tool": tool
            }),
        )?;
        push_note(host.layout, session, &format!("已拒绝：{tool}"))?;
        return Ok(json!({"ok": true, "decision": "deny", "executed": false}));
    }
    if decision == "always" && tools::is_t2(&tool) {
        let policy = store::read_policy(host.layout);
        let mut allow: Vec<String> = policy["allow"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if !allow.iter().any(|x| x == &tool) {
            allow.push(tool.clone());
        }
        store::write_policy(host.layout, allow)?;
    }
    let ws = Workspace::open(host.root, host.workspace_id)?;
    let started = Instant::now();
    let outcome = tools::execute(host, &ws, &tool, &args);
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
        "args": store::sanitize_json(&args),
        "tier": tier,
        "ok": ok,
        "summary": summary,
        "duration_ms": duration_ms
    });
    if let Some(err) = &error {
        tool_event["error"] = json!(err);
    }
    push_event(host.layout, session, tool_event)?;
    push_event(
        host.layout,
        session,
        json!({
            "type": "approval",
            "id": id,
            "decision": decision,
            "executed": ok,
            "tool": tool
        }),
    )?;
    let label = tools::label_of(&tool);
    if ok {
        push_note(host.layout, session, &format!("已执行：{label}。"))?;
    } else {
        push_note(
            host.layout,
            session,
            &format!("执行失败：{label}：{summary}"),
        )?;
    }
    let mut result = json!({"ok": ok, "summary": summary});
    if let Some(err) = error {
        result["error"] = json!(err);
    }
    Ok(json!({
        "ok": true,
        "decision": decision,
        "executed": ok,
        "result": result
    }))
}
