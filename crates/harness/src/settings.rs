//! 设置注册表：settings-list 读取真实状态，settings-set 先全量校验再逐项写入并回读。
use crate::{agent, store, tools};
use serde_json::{Map, Value, json};
use std::path::Path;

const SETTINGS_SCHEMA: &str = "ccb-settings/1";

#[allow(clippy::too_many_arguments)]
fn base_item(
    key: &str,
    label: &str,
    value: Value,
    kind: &str,
    editable: bool,
    requires_form: Option<&str>,
    risk: &str,
    effect: &str,
) -> Map<String, Value> {
    let mut item = Map::new();
    item.insert("key".into(), json!(key));
    item.insert("label".into(), json!(label));
    item.insert("value".into(), value);
    item.insert("type".into(), json!(kind));
    item.insert("editable".into(), json!(editable));
    item.insert(
        "requires_form".into(),
        requires_form.map_or(Value::Null, |s| json!(s)),
    );
    item.insert("risk".into(), json!(risk));
    item.insert("effect".into(), json!(effect));
    item
}

fn group(id: &str, label: &str, items: Vec<Value>) -> Value {
    json!({"id": id, "label": label, "items": items})
}

fn secret_configured(info: &Value, app: &str) -> bool {
    let rec = &info["apps"][app];
    let iface = rec
        .get("interface")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let has_secret = iface
        .and_then(|id| {
            info["interfaces"].as_array()?.iter().find_map(|item| {
                (item["id"].as_str() == Some(id))
                    .then(|| item["has_secret"].as_bool().unwrap_or(false))
            })
        })
        .unwrap_or(false);
    if app == "console" {
        return has_secret;
    }
    let state = rec["status"]["state"].as_str().unwrap_or("unconfigured");
    let env_configured = match app {
        "swarm" => info["files"]["swarm_env"]["has_model_config"]
            .as_bool()
            .unwrap_or(false),
        "btfly" => info["files"]["btfly_env"]["has_model_config"]
            .as_bool()
            .unwrap_or(false),
        _ => false,
    };
    has_secret || env_configured || matches!(state, "verified" | "saved" | "changed")
}

pub fn list(host: &tools::Host) -> ccb_archive::Result<Value> {
    let ws = tools::Workspace::open(host.root, host.workspace_id)?;
    let snap = ws.snapshot()?;
    let contest_ids: Vec<String> = snap["contests"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let mut observe_items: Vec<Value> = vec![];
    let mut plan_items: Vec<Value> = vec![];
    let mut handoff_items: Vec<Value> = vec![];

    for c in &contest_ids {
        let observe = ws
            .call("observe-state", std::slice::from_ref(c))
            .unwrap_or_else(|_| json!({"paused": false}));
        let mut item = base_item(
            &format!("observe.{c}.paused"),
            &format!("赛事 {c} 观察暂停"),
            json!(observe["paused"].as_bool().unwrap_or(false)),
            "bool",
            true,
            None,
            "T1",
            "immediate",
        );
        if let Some(since) = observe.get("since_ms").filter(|v| v.is_u64()) {
            item.insert("since_ms".into(), since.clone());
        }
        observe_items.push(Value::Object(item));

        let plan_data = ws
            .call("contest-plan", std::slice::from_ref(c))
            .unwrap_or_else(|_| json!({"plan": null}));
        let plan = &plan_data["plan"];
        let mut push_plan = |field: &str,
                             label: &str,
                             value: Value,
                             kind: &str,
                             min: Option<u64>,
                             max: Option<u64>| {
            let mut item = base_item(
                &format!("plan.{c}.{field}"),
                label,
                value,
                kind,
                true,
                None,
                "T1",
                "immediate",
            );
            if let Some(min) = min {
                item.insert("min".into(), json!(min));
            }
            if let Some(max) = max {
                item.insert("max".into(), json!(max));
            }
            plan_items.push(Value::Object(item));
        };
        let text_or_null = |v: Option<&Value>| -> Value {
            v.and_then(Value::as_str).map_or(Value::Null, |s| json!(s))
        };
        push_plan(
            "owner",
            "负责人",
            text_or_null(plan.get("owner")),
            "string",
            None,
            None,
        );
        push_plan(
            "planned_start_ms",
            "计划开始时间（Unix 毫秒）",
            plan.get("planned_start_ms").cloned().unwrap_or(Value::Null),
            "int",
            Some(0),
            None,
        );
        push_plan(
            "planned_end_ms",
            "计划结束时间（Unix 毫秒）",
            plan.get("planned_end_ms").cloned().unwrap_or(Value::Null),
            "int",
            Some(0),
            None,
        );
        push_plan(
            "timezone",
            "时区",
            text_or_null(plan.get("timezone")),
            "string",
            None,
            None,
        );
        push_plan(
            "notes",
            "备注",
            text_or_null(plan.get("notes")),
            "string",
            None,
            None,
        );
        let reminders = plan.get("reminders").cloned().unwrap_or(Value::Null);
        push_plan(
            "reminders.low_balance_cny",
            "低余额提醒阈值（元）",
            reminders
                .get("low_balance_cny")
                .cloned()
                .unwrap_or(Value::Null),
            "int",
            Some(0),
            Some(100000),
        );
        push_plan(
            "reminders.stale_minutes",
            "过期提醒（分钟）",
            reminders
                .get("stale_minutes")
                .cloned()
                .unwrap_or(Value::Null),
            "int",
            Some(1),
            Some(1440),
        );
        push_plan(
            "reminders.review_todo",
            "待复核提醒开关",
            json!(
                reminders
                    .get("review_todo")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            ),
            "bool",
            None,
            None,
        );
        push_plan(
            "reminders.quota_low_percent",
            "低配额提醒百分比",
            reminders
                .get("quota_low_percent")
                .cloned()
                .unwrap_or(Value::Null),
            "int",
            Some(1),
            Some(100),
        );

        let cfg = snap["contests"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["id"].as_str() == Some(c.as_str()))
            })
            .and_then(|row| row.get("handoff_config"))
            .filter(|v| v.is_object());
        let (bridge, platform, auto) = match cfg {
            Some(cfg) => (
                cfg.get("bridge").cloned().unwrap_or(Value::Null),
                cfg.get("platform").cloned().unwrap_or(Value::Null),
                cfg.get("auto").and_then(Value::as_bool).unwrap_or(false),
            ),
            None => (Value::Null, Value::Null, false),
        };
        let mk = |field: &str, label: &str, value: Value, kind: &str| {
            Value::Object(base_item(
                &format!("handoff.{c}.{field}"),
                label,
                value,
                kind,
                true,
                None,
                "T2",
                "immediate",
            ))
        };
        handoff_items.push(mk("bridge", "交接目录", bridge, "string"));
        handoff_items.push(mk("platform", "平台地址", platform, "string"));
        handoff_items.push(mk("auto", "自动值守", json!(auto), "bool"));
    }

    let storage = ccb_archive::storage::storage_info_at(host.layout)?;
    let mut prefs_items = vec![];
    for (key, label, field) in [
        ("prefs.recordings_dir", "录像保存目录", "recordings_dir"),
        ("prefs.exports_dir", "导出保存目录", "exports_dir"),
        ("prefs.backups_dir", "备份保存目录", "backups_dir"),
    ] {
        prefs_items.push(Value::Object(base_item(
            key,
            label,
            storage.get(field).cloned().unwrap_or(Value::Null),
            "string",
            true,
            None,
            "T2",
            "immediate",
        )));
    }

    let models_info =
        ccb_archive::models::request_at(host.layout, host.secret_dir, "models-info", &[])?;
    let mut model_items = vec![];
    for app in ["console", "swarm", "btfly"] {
        let summary = tools::model_summary_for(&models_info, app);
        model_items.push(Value::Object(base_item(
            &format!("models.{app}"),
            &format!("模型摘要 · {app}"),
            summary,
            "json",
            false,
            None,
            "T0",
            "immediate",
        )));
        let configured = secret_configured(&models_info, app);
        let mut secret = base_item(
            &format!("models.{app}.secret"),
            &format!("模型密钥 · {app}"),
            Value::Null,
            "string",
            false,
            Some("models"),
            "T0",
            "immediate",
        );
        secret.insert("configured".into(), json!(configured));
        model_items.push(Value::Object(secret));
    }

    let automation = store::read_automation(host.layout);
    let mut automation_items = vec![];
    {
        automation_items.push(Value::Object(base_item(
            "automation.auto_handoff_btfly",
            "自动交接 BTFLy",
            automation["auto_handoff_btfly"].clone(),
            "bool",
            true,
            None,
            "T1",
            "next_tick",
        )));
        automation_items.push(Value::Object(base_item(
            "automation.paused",
            "暂停自动值守",
            automation["paused"].clone(),
            "bool",
            true,
            None,
            "T1",
            "immediate",
        )));
    }
    for (key, label, field, min, max) in [
        (
            "automation.tick_seconds",
            "自动 tick 间隔（秒）",
            "tick_seconds",
            5,
            900,
        ),
        ("automation.max_steps", "单轮最大步数", "max_steps", 2, 12),
        (
            "automation.swarm_msg_port",
            "蜂群消息端口",
            "swarm_msg_port",
            1,
            65535,
        ),
    ] {
        let mut item = base_item(
            key,
            label,
            automation[field].clone(),
            "int",
            true,
            None,
            "T1",
            "next_tick",
        );
        item.insert("min".into(), json!(min));
        item.insert("max".into(), json!(max));
        automation_items.push(Value::Object(item));
    }

    let rules = store::read_rules(host.layout);
    let agent_items = vec![Value::Object(base_item(
        "agent.rules",
        "Agent 长期规则",
        json!(rules),
        "string",
        true,
        None,
        "T1",
        "immediate",
    ))];

    let skills_data = agent::skill_list(host.layout)?;
    let mut skills_items = vec![];
    for skill in skills_data["skills"].as_array().into_iter().flatten() {
        let name = skill["name"].as_str().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        skills_items.push(Value::Object(base_item(
            &format!("skills.enabled.{name}"),
            &format!("技能 {name} 启用"),
            json!(skill["enabled"].as_bool().unwrap_or(true)),
            "bool",
            true,
            None,
            "T1",
            "immediate",
        )));
    }

    Ok(json!({
        "schema": SETTINGS_SCHEMA,
        "groups": [
            group("observe", "赛事观察", observe_items),
            group("plan", "赛事计划", plan_items),
            group("handoff", "困难题交接", handoff_items),
            group("prefs", "数据目录", prefs_items),
            group("models", "模型与接口", model_items),
            group("automation", "自动化", automation_items),
            group("agent", "Agent 规则", agent_items),
            group("skills", "技能", skills_items)
        ],
        "generated_ms": store::now_ms()
    }))
}

fn flatten_items(settings: &Value) -> Vec<(String, Value)> {
    let mut out = vec![];
    for g in settings["groups"].as_array().into_iter().flatten() {
        for item in g["items"].as_array().into_iter().flatten() {
            if let Some(key) = item["key"].as_str() {
                out.push((key.to_string(), item.clone()));
            }
        }
    }
    out
}

/// 供单元测试使用的校验入口（不落盘）。
#[cfg(test)]
pub(crate) fn validate_view(view: &Value, key: &str, value: &Value) -> Option<String> {
    let items = flatten_items(view);
    validate_one(&items, key, value)
}

fn find_item_value(settings: &Value, key: &str) -> Option<Value> {
    flatten_items(settings)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, item)| item["value"].clone())
}

fn nullable_key(key: &str) -> bool {
    (key.starts_with("plan.") && !key.ends_with(".reminders.review_todo"))
        || (key.starts_with("handoff.") && (key.ends_with(".bridge") || key.ends_with(".platform")))
}

fn validate_one(items: &[(String, Value)], key: &str, value: &Value) -> Option<String> {
    let Some((_, item)) = items.iter().find(|(k, _)| k == key) else {
        return Some("未知设置项".into());
    };
    if item["requires_form"].as_str().is_some() {
        return Some("该项需在界面表单中修改".into());
    }
    if item["editable"].as_bool() != Some(true) {
        return Some("只读设置项不可修改".into());
    }
    if value.is_null() {
        if nullable_key(key) {
            return None;
        }
        return Some("值不能为 null".into());
    }
    let kind = item["type"].as_str().unwrap_or("");
    let number_ok = |value: &Value| -> std::result::Result<f64, String> {
        let n = value.as_f64().ok_or_else(|| "必须为数字".to_string())?;
        if kind == "int"
            && value.as_i64().is_none()
            && value.as_u64().is_none()
            && !key.ends_with("reminders.low_balance_cny")
        {
            return Err("必须为整数".to_string());
        }
        if !n.is_finite() {
            return Err("数值无效".to_string());
        }
        if let Some(min) = item.get("min").and_then(Value::as_f64)
            && n < min
        {
            return Err(format!("不能小于 {min}"));
        }
        if let Some(max) = item.get("max").and_then(Value::as_f64)
            && n > max
        {
            return Err(format!("不能大于 {max}"));
        }
        Ok(n)
    };
    match kind {
        "bool" => {
            if !value.is_boolean() {
                return Some("必须为布尔值".into());
            }
        }
        "int" => {
            if let Err(e) = number_ok(value) {
                return Some(e);
            }
        }
        "string" => {
            let Some(text) = value.as_str() else {
                return Some("必须为字符串".into());
            };
            if key.starts_with("prefs.") {
                let trimmed = text.trim();
                if trimmed.is_empty() || !Path::new(trimmed).is_absolute() {
                    return Some("路径必须为绝对路径".into());
                }
            }
        }
        "enum" => {
            let allowed = item["enum"].as_array().cloned().unwrap_or_default();
            let ok = value
                .as_str()
                .is_some_and(|s| allowed.iter().any(|v| v.as_str() == Some(s)));
            if !ok {
                return Some("取值不在允许范围内".into());
            }
        }
        "json" => {}
        _ => return Some("设置项类型无效".into()),
    }
    None
}

fn set_nested_plan(plan: &mut Value, field: &str, value: &Value) -> ccb_archive::Result<()> {
    match field {
        "owner" | "notes" => {
            let text = match value.as_str() {
                Some(s) => s.to_string(),
                None => String::new(),
            };
            plan[field] = json!(text);
        }
        "timezone" => {
            let text = value
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("+08:00");
            plan["timezone"] = json!(text);
        }
        "planned_start_ms" | "planned_end_ms" => {
            plan[field] = if value.is_null() {
                Value::Null
            } else {
                let n = value
                    .as_u64()
                    .ok_or_else(|| "计划时间必须为非负整数或 null".to_string())?;
                json!(n)
            };
        }
        "reminders.review_todo" => {
            let b = value
                .as_bool()
                .ok_or_else(|| "review_todo 必须为布尔值".to_string())?;
            plan["reminders"]["review_todo"] = json!(b);
        }
        "reminders.low_balance_cny" | "reminders.stale_minutes" | "reminders.quota_low_percent" => {
            let field_name = field.trim_start_matches("reminders.");
            if value.is_null() {
                plan["reminders"][field_name] = Value::Null;
            } else if let Some(n) = value.as_u64() {
                plan["reminders"][field_name] = json!(n);
            } else if let Some(n) = value.as_f64()
                && n.is_finite()
            {
                plan["reminders"][field_name] = json!(n);
            } else {
                return Err("提醒阈值必须为数字或 null".into());
            }
        }
        _ => return Err(format!("未知计划字段：{field}").into()),
    }
    Ok(())
}

fn default_plan() -> Value {
    json!({
        "timezone": "+08:00",
        "owner": "",
        "planned_start_ms": null,
        "planned_end_ms": null,
        "materials": [],
        "devices": [],
        "reminders": {
            "low_balance_cny": null,
            "stale_minutes": null,
            "review_todo": false,
            "quota_low_percent": null
        },
        "notes": ""
    })
}

fn apply_change(
    host: &tools::Host,
    ws: &tools::Workspace,
    key: &str,
    value: &Value,
) -> ccb_archive::Result<()> {
    if key == "agent.rules" {
        let text = value
            .as_str()
            .ok_or_else(|| "agent.rules 必须为字符串".to_string())?;
        return store::write_rules(host.layout, text);
    }
    if let Some(name) = key.strip_prefix("skills.enabled.") {
        let enabled = value
            .as_bool()
            .ok_or_else(|| "技能启用状态必须为布尔值".to_string())?;
        agent::skill_save(host.layout, &json!({"name": name, "enabled": enabled}))?;
        return Ok(());
    }
    if let Some(field) = key.strip_prefix("automation.") {
        store::merge_automation(host.layout, &json!({ field: value }))?;
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("observe.") {
        let Some(c) = rest.strip_suffix(".paused") else {
            return Err("设置项无效：观察设置键格式错误".into());
        };
        let paused = value
            .as_bool()
            .ok_or_else(|| "观察暂停必须为布尔值".to_string())?;
        let op = if paused {
            "observe-pause"
        } else {
            "observe-resume"
        };
        ws.call(op, &[c.to_string()])?;
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("plan.") {
        let Some((c, field)) = rest.split_once('.') else {
            return Err("设置项无效：计划设置键格式错误".into());
        };
        let data = ws.call("contest-plan", &[c.to_string()])?;
        let mut plan = if data["plan"].is_object() {
            data["plan"].clone()
        } else {
            default_plan()
        };
        set_nested_plan(&mut plan, field, value)?;
        ws.call("contest-plan-set", &[c.to_string(), plan.to_string()])?;
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("handoff.") {
        let Some((c, field)) = rest.split_once('.') else {
            return Err("设置项无效：交接设置键格式错误".into());
        };
        let snap = ws.snapshot()?;
        let cfg = snap["contests"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"].as_str() == Some(c)))
            .and_then(|row| row.get("handoff_config"))
            .filter(|v| v.is_object())
            .cloned()
            .ok_or("尚未配置交接，请先设置交接目录与平台地址")?;
        let mut bridge = cfg["bridge"].as_str().unwrap_or("").to_string();
        let mut platform = cfg["platform"].as_str().unwrap_or("").to_string();
        let mut auto = cfg["auto"].as_bool().unwrap_or(false);
        match field {
            "bridge" => bridge = value.as_str().unwrap_or("").to_string(),
            "platform" => platform = value.as_str().unwrap_or("").to_string(),
            "auto" => auto = value.as_bool().unwrap_or(false),
            _ => return Err(format!("未知交接设置：{field}").into()),
        }
        let event_rev = cfg["event_revision"]
            .as_u64()
            .ok_or("赛事事件修订信息缺失")?;
        ws.call(
            "handoff-config",
            &[
                c.to_string(),
                bridge,
                platform,
                if auto { "true".into() } else { "false".into() },
                store::random_key(),
                event_rev.to_string(),
            ],
        )?;
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("prefs.") {
        let kind = match rest {
            "recordings_dir" => "recordings",
            "exports_dir" => "exports",
            "backups_dir" => "backups",
            _ => return Err(format!("未知目录设置：{rest}").into()),
        };
        let path = value
            .as_str()
            .ok_or_else(|| "目录路径必须为字符串".to_string())?;
        ccb_archive::storage::storage_set_dir_at(host.layout, kind, path)?;
        return Ok(());
    }
    Err("设置项无效：未知或只读设置项".into())
}

pub fn set(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let changes: Vec<Value> = if let Some(list) = payload.get("changes").and_then(Value::as_array) {
        list.clone()
    } else if payload.get("key").and_then(Value::as_str).is_some() {
        vec![json!({
            "key": payload.get("key").cloned().unwrap_or(Value::Null),
            "value": payload.get("value").cloned().unwrap_or(Value::Null)
        })]
    } else {
        return Err("设置参数缺少 key 或 changes".into());
    };
    let view = list(host)?;
    let items = flatten_items(&view);
    let mut errors = vec![];
    let mut skipped = vec![];
    for change in &changes {
        let key = change.get("key").and_then(Value::as_str).unwrap_or("");
        let value = change.get("value").cloned().unwrap_or(Value::Null);
        if let Some(err) = validate_one(&items, key, &value) {
            errors.push(format!("{key}：{err}"));
            skipped.push(json!({"key": key, "skipped": true, "error": err}));
        }
    }
    if !errors.is_empty() {
        return Ok(json!({
            "ok": false,
            "error": format!("设置项无效：{}", errors.join("；")),
            "results": skipped
        }));
    }
    let ws = tools::Workspace::open(host.root, host.workspace_id)?;
    let mut results = vec![];
    let mut all_ok = true;
    for change in &changes {
        let key = change.get("key").and_then(Value::as_str).unwrap_or("");
        let value = change.get("value").cloned().unwrap_or(Value::Null);
        let item = items
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, item)| item.clone())
            .unwrap_or(Value::Null);
        let old = item["value"].clone();
        let effect = item["effect"].as_str().unwrap_or("immediate");
        match apply_change(host, &ws, key, &value) {
            Ok(()) => {
                let new = list(host)
                    .ok()
                    .and_then(|after| find_item_value(&after, key))
                    .unwrap_or(value);
                results.push(json!({
                    "key": key,
                    "ok": true,
                    "old": old,
                    "new": new,
                    "effect": effect
                }));
            }
            Err(e) => {
                all_ok = false;
                let msg = store::sanitize_for_model(&e.to_string());
                results.push(json!({
                    "key": key,
                    "ok": false,
                    "old": old,
                    "new": old,
                    "error": msg,
                    "effect": effect
                }));
            }
        }
    }
    Ok(json!({"ok": all_ok, "results": results}))
}
