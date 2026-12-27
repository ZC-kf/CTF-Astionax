//! 自动化 tick：handoff-tick + BTFLy 建题/轮询/回写 outbox。
use crate::adapters;
use crate::platform;
use crate::store;
use crate::tools::{Host, Workspace};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// 自动值守暂停标记：读取 automation.json 的 `paused` 字段（默认 false）。
pub fn paused_at(layout: &Layout) -> bool {
    store::read_automation(layout)["paused"].as_bool() == Some(true)
}

/// 后台宿主机（archive-host / desktop）按当前可执行文件的数据布局判断是否已暂停。
pub fn paused_current() -> bool {
    paused_at(&Layout::resolve(
        &std::env::current_exe().unwrap_or_default(),
    ))
}

pub fn map_category(raw: &str) -> &'static str {
    let s = raw.trim().to_lowercase();
    let exact = match s.as_str() {
        "web" => Some("web"),
        "crypto" => Some("crypto"),
        "pwn" => Some("pwn"),
        "reverse" => Some("reverse"),
        "forensics" => Some("forensics"),
        "misc" => Some("misc"),
        _ => None,
    };
    if let Some(c) = exact {
        return c;
    }
    if s.contains("web") || raw.contains("网页") {
        "web"
    } else if s.contains("crypto") || raw.contains("密码") {
        "crypto"
    } else if s.contains("reverse") || raw.contains("逆向") {
        "reverse"
    } else if s.contains("forensic")
        || raw.contains("取证")
        || raw.contains("流量")
        || raw.contains("隐写")
    {
        "forensics"
    } else if s.contains("pwn")
        || raw.contains("二进制")
        || raw.contains("溢出")
        || raw.contains("堆")
    {
        "pwn"
    } else {
        "misc"
    }
}

fn find_task_in(snap: &Value, contest: &str, task: &str) -> Option<Value> {
    snap["tasks"].as_array()?.iter().find_map(|row| {
        (row["contest"].as_str() == Some(contest) && row["task"].as_str() == Some(task))
            .then(|| row.clone())
    })
}

fn find_contest_in<'a>(snap: &'a Value, contest: &str) -> Option<&'a Value> {
    snap["contests"]
        .as_array()?
        .iter()
        .find(|row| row["id"].as_str() == Some(contest))
}

fn bridge_of(contest: &Value) -> Option<String> {
    contest
        .get("handoff_config")
        .and_then(|cfg| cfg.get("bridge"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

struct Package {
    title: String,
    category: &'static str,
    files: Vec<String>,
    description: String,
}

fn read_package(
    bridge: &Path,
    layout: &Layout,
    contest: &str,
    task: &str,
    handoff: &str,
) -> Result<Package, String> {
    if !bridge.is_dir() {
        return Err("交接目录不存在".into());
    }
    let dir = bridge.join("inbox").join(contest).join(task).join(handoff);
    if !dir.is_dir() {
        return Err("交接包目录不存在".into());
    }
    let meta_text =
        fs::read_to_string(dir.join("handoff.json")).map_err(|_| "交接包 handoff.json 不可读")?;
    let meta: Value =
        serde_json::from_str(&meta_text).map_err(|_| "交接包 handoff.json 格式错误")?;
    let title = meta["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(task)
        .to_string();
    let category = map_category(meta["category"].as_str().unwrap_or("misc"));
    let mut files: Vec<String> = vec![];
    if let Some(rows) = meta["files"].as_array() {
        for row in rows {
            let name = match row {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Object(obj) => obj
                    .get("name")
                    .or_else(|| obj.get("file"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .map(str::to_owned),
                _ => None,
            };
            if let Some(name) = name
                && !name.is_empty()
                && !files.iter().any(|x| x == &name)
            {
                files.push(name);
            }
        }
    }
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap_or_default();
    let prompt_trim = prompt.trim();
    let description = if prompt_trim.is_empty() {
        format!("{title}（详见附件）")
    } else {
        store::truncate_chars(prompt_trim, 4000)
    };
    // 派题提示注入内置知识库参考（top 3 标题+摘要）与联网检索指引；KB 不可用/无命中静默跳过，不阻断派题。
    let description = inject_prompt_reference(&description, layout, &title, category);
    Ok(Package {
        title,
        category,
        files,
        description,
    })
}

/// 在派题描述后追加内置知识库参考与联网检索指引（若已有则去重，不抛错）。
/// 检索词 = 标题 + 分类 + 描述前段（与派题题面一致，上限 240 字避免稀释标题权重）。
fn inject_prompt_reference(
    description: &str,
    layout: &Layout,
    title: &str,
    category: &str,
) -> String {
    let head = format!("{} {}", title.trim(), category.trim());
    let head = head.trim();
    if head.is_empty() {
        return description.to_string();
    }
    let mut query = head.to_string();
    let snippet: String = description.chars().take(240).collect();
    let snippet = snippet.trim();
    if !snippet.is_empty() {
        query.push(' ');
        query.push_str(snippet);
    }
    ccb_archive::solved::with_prompt_reference(description, layout, &query)
}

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

pub fn extract_task_id(response: &Value) -> Option<String> {
    value_to_id(&response["id"])
        .or_else(|| value_to_id(&response["task"]["id"]))
        .or_else(|| value_to_id(&response["taskId"]))
        .or_else(|| value_to_id(&response["task"]["taskId"]))
}

/// 从 `## 最终 Flag` 后的代码块首行或 flag/ctf{...} 模式识别 flag。
pub fn extract_flag_from_text(text: &str) -> Option<String> {
    if let Some(idx) = text.find("## 最终 Flag") {
        let rest = &text[idx..];
        if let Some(open) = rest.find("```") {
            let after = &rest[open + 3..];
            let body = match after.find('\n') {
                Some(nl) => &after[nl + 1..],
                None => after,
            };
            let first = body
                .split(['\n', '\r'])
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("");
            let cleaned = first.trim_end_matches('`').trim();
            if !cleaned.is_empty() && cleaned.chars().count() <= 200 {
                return Some(cleaned.to_string());
            }
        }
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let mut i = 0;
    while i < lower.len() {
        let tail: String = lower[i..].iter().take(4).collect();
        let prefix_len = if tail.starts_with("flag") {
            4
        } else if tail.starts_with("ctf") {
            3
        } else {
            i += 1;
            continue;
        };
        let mut j = i + prefix_len;
        while j < lower.len() && (lower[j].is_ascii_alphanumeric() || lower[j] == '_') {
            j += 1;
        }
        if j < lower.len() && lower[j] == '{' {
            let mut k = j + 1;
            let mut ok = false;
            while k < lower.len() {
                let c = chars[k];
                if c == '}' {
                    ok = true;
                    break;
                }
                if c.is_whitespace() || c.is_control() {
                    break;
                }
                if k - (j + 1) >= 200 {
                    break;
                }
                k += 1;
            }
            if ok && k > j + 1 {
                let flag: String = chars[i..=k].iter().collect();
                return Some(flag);
            }
        }
        i += 1;
    }
    None
}

pub fn extract_flag(writeup: &Value) -> Option<String> {
    if let Some(s) = writeup
        .get("flag")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 200)
    {
        return Some(s.to_string());
    }
    if let Some(rows) = writeup.get("flags").and_then(Value::as_array) {
        for row in rows {
            if let Some(s) = row
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 200)
            {
                return Some(s.to_string());
            }
            if let Some(s) = row
                .get("flag")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 200)
            {
                return Some(s.to_string());
            }
        }
    }
    let mut texts: Vec<String> = vec![];
    if let Some(s) = writeup.as_str() {
        texts.push(s.to_string());
    }
    for key in ["writeup", "content", "text", "body", "markdown"] {
        if let Some(s) = writeup.get(key).and_then(Value::as_str) {
            texts.push(s.to_string());
        }
    }
    for text in &texts {
        if let Some(flag) = extract_flag_from_text(text) {
            return Some(flag);
        }
    }
    if texts.is_empty() {
        return extract_flag_from_text(&writeup.to_string());
    }
    None
}

fn task_status(task: &Value) -> String {
    task.get("status")
        .or_else(|| task.get("task").and_then(|t| t.get("status")))
        .or_else(|| task.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_terminal_success(status: &str) -> bool {
    matches!(
        status,
        "completed" | "settled" | "solved" | "done" | "finished"
    )
}

fn is_terminal_failure(status: &str) -> bool {
    matches!(
        status,
        "failed" | "error" | "aborted" | "cancelled" | "canceled"
    )
}

fn outbox_name(contest: &str, task: &str, handoff: &str) -> String {
    format!("{contest}-{task}-{handoff}.json")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn write_outbox(
    bridge: &Path,
    contest: &str,
    task: &str,
    handoff: &str,
    btfly_task_id: &str,
    status: &str,
    flag: Option<&str>,
    task_status_text: &str,
) -> Result<bool, String> {
    let dir = bridge.join("outbox");
    fs::create_dir_all(&dir).map_err(|_| "无法创建 outbox 目录".to_string())?;
    let path = dir.join(outbox_name(contest, task, handoff));
    if path.exists() {
        return Ok(false);
    }
    let mut body = json!({
        "handoff": handoff,
        "contest": contest,
        "task": task,
        "status": status,
        "data": format!("BTFLy 任务 {btfly_task_id} 状态 {task_status_text}"),
        "solver": "CTF-BTFly"
    });
    if status == "solved"
        && let Some(flag) = flag
    {
        body["flag"] = json!(flag);
    }
    store::atomic_write(
        &path,
        serde_json::to_string_pretty(&body)
            .map_err(|_| "outbox 序列化失败")?
            .as_bytes(),
    )
    .map_err(|_| "outbox 写入失败".to_string())?;
    Ok(true)
}

struct BtflyEnv<'a> {
    layout: &'a ccb_domain::layout::Layout,
    reachable: bool,
    error: Option<String>,
    token_present: bool,
}

fn remove_last_error(entry: &mut Value) {
    if let Some(obj) = entry.as_object_mut() {
        obj.remove("last_error");
    }
}

fn update_btfly_entry(state: &mut Value, handoff_key: &str, entry: Value) {
    state["btfly"][handoff_key] = entry;
}

/// state.json 的映射键必须同时包含赛事与题号：交接单号（h0001…）按题独立编号，单用 handoff_id 会跨题碰撞。
fn mapping_key(contest: &str, task: &str, handoff: &str) -> String {
    format!("{contest}/{task}/{handoff}")
}

#[allow(clippy::too_many_arguments)]
fn poll_mapping(
    ws: &Workspace,
    env: &BtflyEnv,
    bridge: &Path,
    contest: &str,
    task: &str,
    handoff_id: &str,
    entry: &mut Value,
    actions: &mut Vec<Value>,
) {
    let btfly_task_id = entry["btfly_task_id"].as_str().unwrap_or("").to_string();
    if btfly_task_id.is_empty() {
        return;
    }
    if !env.token_present {
        entry["last_error"] = json!("BTFLy 尚未配置令牌");
        entry["last_poll_ms"] = json!(store::now_ms());
        return;
    }
    let task_path = format!("/api/tasks/{btfly_task_id}");
    let info = match adapters::btfly_get(env.layout, &task_path) {
        Ok(v) => v,
        Err(e) => {
            entry["last_error"] = json!(e);
            entry["last_poll_ms"] = json!(store::now_ms());
            return;
        }
    };
    entry["last_poll_ms"] = json!(store::now_ms());
    let status = task_status(&info);
    entry["last_status"] = json!(if status.is_empty() {
        "unknown"
    } else {
        &status
    });
    if !is_terminal_success(&status) && !is_terminal_failure(&status) {
        return;
    }
    let mut flag: Option<String> = None;
    if let Ok(writeup) = adapters::btfly_get(env.layout, &format!("{task_path}/writeup")) {
        flag = extract_flag(&writeup);
    }
    let solved = is_terminal_success(&status) && flag.is_some();
    match write_outbox(
        bridge,
        contest,
        task,
        handoff_id,
        &btfly_task_id,
        if solved { "solved" } else { "unsolved" },
        flag.as_deref(),
        if status.is_empty() {
            "unknown"
        } else {
            &status
        },
    ) {
        Ok(_) => {}
        Err(e) => {
            entry["last_error"] = json!(e);
            return;
        }
    }
    remove_last_error(entry);
    actions.push(json!({
        "contest": contest,
        "task": task,
        "handoff": handoff_id,
        "tool": "outbox",
        "status": if solved { "solved" } else { "unsolved" }
    }));
    match ws.call("handoff-tick", &[contest.to_string()]) {
        Ok(result) => {
            let collected = result["actions"].as_array().map(Vec::len).unwrap_or(0);
            entry["status"] = json!(if collected > 0 {
                "collected"
            } else {
                "written"
            });
        }
        Err(e) => {
            entry["last_error"] = json!(store::sanitize_for_model(&e.to_string()));
            entry["status"] = json!("written");
        }
    }
    if let Ok(snap) = ws.snapshot()
        && let Some(row) = find_task_in(&snap, contest, task)
    {
        let handoff_state = row["handoff"]["state"].as_str().unwrap_or("");
        if matches!(
            handoff_state,
            "returned" | "submitted" | "cancelled" | "queued"
        ) {
            entry["status"] = json!("done");
        }
    }
}

/// 蜂群扩展默认写入的本地未解信号目录（安装根/01-Swarm/extension/handoff-signals）。
fn signal_dir(host: &Host) -> std::path::PathBuf {
    host.layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("handoff-signals")
}

fn sanitize_id_part(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned
        .trim_matches('-')
        .chars()
        .take(40)
        .collect::<String>();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

fn signal_key(parts: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    format!("hs-{:016x}", hasher.finish())
}

fn any_contest_field(snap: &Value, field: &str) -> bool {
    snap["contests"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|contest| {
            contest["handoff_config"]["auto"].as_bool() == Some(true)
                && contest["handoff_config"][field].as_bool() == Some(true)
        })
}

fn any_contest_auto(snap: &Value) -> bool {
    snap["contests"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|contest| contest["handoff_config"]["auto"].as_bool() == Some(true))
}

fn move_signal_file(dir: &Path, path: &Path, sub: &str) -> Option<String> {
    let target_dir = dir.join(sub);
    fs::create_dir_all(&target_dir).ok()?;
    let name = path.file_name()?.to_string_lossy().to_string();
    let mut target = target_dir.join(&name);
    if target.exists() {
        let stamp = store::now_ms();
        target = target_dir.join(format!("{stamp}-{name}"));
    }
    fs::rename(path, &target).ok()?;
    Some(target.to_string_lossy().to_string())
}

/// 摄取蜂群扩展写入的本地未解信号文件，自动生成 `tool-report`（origin=swarm, claim=unresolved）。
/// 文件成功后移入 `handoff-signals/ingested/`，失败保留待下轮重试；不读取/不记录任何凭据。
fn ingest_swarm_signals(
    host: &Host,
    ws: &Workspace,
    snap: &Value,
    actions: &mut Vec<Value>,
) -> usize {
    let dir = signal_dir(host);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let mut files: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json") && path.is_file())
        .collect();
    files.sort();
    let mut ingested = 0usize;
    for path in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() == 0 || meta.len() > 64 * 1024 {
            actions.push(json!({
                "tool": "swarm_signal",
                "file": path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
                "ok": false,
                "error": "未解信号文件为空或超过 64 KiB，已忽略"
            }));
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(signal) = serde_json::from_str::<Value>(&text) else {
            actions.push(json!({
                "tool": "swarm_signal",
                "file": path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
                "ok": false,
                "error": "未解信号不是有效 JSON，已忽略"
            }));
            continue;
        };
        let challenge = signal["challenge"].as_str().unwrap_or("").trim();
        if challenge.is_empty() {
            continue;
        }
        let challenge_id = signal["challenge_id"].as_str().unwrap_or("").trim();
        let candidates: Vec<&Value> = snap["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| {
                row["title"].as_str().map(str::trim) == Some(challenge)
                    || (!challenge_id.is_empty()
                        && row["external_id"]
                            .as_str()
                            .map(str::trim)
                            .is_some_and(|v| !v.is_empty() && v == challenge_id))
            })
            .collect();
        let Some(row) = candidates
            .iter()
            .find(|row| {
                find_contest_in(snap, row["contest"].as_str().unwrap_or(""))
                    .and_then(|c| c["handoff_config"]["auto"].as_bool())
                    == Some(true)
            })
            .or_else(|| candidates.first())
            .copied()
        else {
            // 题目尚未同步进档案时保留信号文件，等待下一轮再匹配。
            continue;
        };
        let Some(c) = row["contest"].as_str() else {
            continue;
        };
        let Some(t) = row["task"].as_str() else {
            continue;
        };
        let expected = row["revision"].as_u64().unwrap_or(0);
        let run = sanitize_id_part(signal["run"].as_str().unwrap_or(""), "swarm-run");
        let stage = sanitize_id_part(
            signal["stage"].as_str().unwrap_or("swarm-finished"),
            "swarm-finished",
        );
        let key = signal_key(&format!("{c}|{t}|{run}|{stage}|{text}"));
        let path_text = path.to_string_lossy().to_string();
        match ws.call(
            "tool-report",
            &[
                c.to_string(),
                t.to_string(),
                "swarm".to_string(),
                run.clone(),
                stage.clone(),
                "unresolved".to_string(),
                path_text,
                key,
                expected.to_string(),
            ],
        ) {
            Ok(_) => {
                move_signal_file(&dir, &path, "ingested");
                actions.push(json!({
                    "tool": "swarm_signal",
                    "contest": c,
                    "task": t,
                    "challenge": challenge,
                    "run": run,
                    "stage": stage,
                    "ok": true
                }));
                ingested += 1;
            }
            Err(e) => {
                let message = store::sanitize_for_model(&e.to_string());
                if message.contains("CONFLICT") {
                    // 上一次已写入成功但文件未移走：按幂等处理，移入 ingested。
                    move_signal_file(&dir, &path, "ingested");
                    actions.push(json!({
                        "tool": "swarm_signal",
                        "contest": c,
                        "task": t,
                        "ok": true,
                        "duplicate": true
                    }));
                    ingested += 1;
                } else {
                    actions.push(json!({
                        "tool": "swarm_signal",
                        "contest": c,
                        "task": t,
                        "ok": false,
                        "error": message
                    }));
                }
            }
        }
    }
    ingested
}

fn last_action_error(last_auto: &Value) -> Option<String> {
    let actions = last_auto.get("actions").and_then(Value::as_array)?;
    for action in actions.iter().rev() {
        let tool = action["tool"].as_str().unwrap_or("");
        let nested = action.get("action").and_then(Value::as_object);
        let failed = action["ok"].as_bool() == Some(false)
            || nested.is_some_and(|a| a.get("ok").and_then(Value::as_bool) == Some(false));
        if !failed {
            continue;
        }
        if matches!(tool, "btfly_create" | "btfly_start" | "workspace") {
            continue;
        }
        let err = nested
            .and_then(|a| a.get("error").and_then(Value::as_str))
            .or_else(|| action["error"].as_str())
            .filter(|s| !s.is_empty())?;
        return Some(err.to_string());
    }
    None
}

fn configured_handoff(ready: &Option<Value>) -> bool {
    ready
        .as_ref()
        .is_some_and(|v| v["configured"].as_bool() == Some(true))
}

/// UI/AI 使用的交接就绪检查：归档配置 + BTFLy 实测 + 最近一轮结果。
pub fn handoff_ready(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    let contest = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("*");
    let ws = Workspace::open(host.root, host.workspace_id)?;
    let mut info = ws.call("handoff-ready", &[contest.to_string()])?;
    let btfly = adapters::btfly_status(host.layout);
    let reachable = btfly["reachable"].as_bool() == Some(true);
    let (_, token) = adapters::btfly_config(host.layout);
    let token_present = token.is_some();
    let configured = info["configured"].as_bool() == Some(true);
    let auto_start = info["config"]["auto_start_btfly"].as_bool() == Some(true);
    let mut missing: Vec<String> = info["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if configured {
        if !reachable {
            missing.push(if auto_start {
                "BTFLy 守护进程未运行（已设置自动启动，下一轮巡检将尝试启动）".to_string()
            } else {
                "BTFLy 守护进程未启动".to_string()
            });
        }
        if !token_present {
            missing.push("BTFLy 尚未配置令牌".to_string());
        }
    }
    let state = store::read_state(host.layout);
    let last_val = state
        .get("last_auto_result")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(Value::Null);
    let last_auto = if last_val.is_null() {
        Value::Null
    } else {
        let actions_count = last_val["actions"]
            .as_array()
            .map(Vec::len)
            .or_else(|| last_val["actions_count"].as_u64().map(|n| n as usize))
            .unwrap_or(0);
        let err_text = last_val
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| last_action_error(&last_val));
        json!({
            "at_ms": last_val["at_ms"],
            "actions_count": actions_count,
            "enabled": last_val["enabled"],
            "error": err_text
        })
    };
    let last_error = last_auto["error"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            btfly
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let actions_count = last_auto["actions_count"].as_u64().unwrap_or(0);
    let pinfo = platform::info(host).unwrap_or(Value::Null);
    let pcfg = pinfo.get("config").cloned().unwrap_or(Value::Null);
    let platform_configured = pcfg["kind"].as_str() == Some("ctfd")
        && pcfg["base_url"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && pcfg["has_token"].as_bool() == Some(true);
    let enabled = info["enabled"].as_bool() == Some(true);
    let ready = configured && missing.is_empty();
    info["ok"] = json!(true);
    info["missing"] = json!(missing);
    info["ready"] = json!(ready);
    info["state"] = json!(if ready { "ready" } else { "blocked" });
    info["enabled"] = json!(enabled);
    info["last_error"] = json!(last_error);
    info["actions_count"] = json!(actions_count);
    info["last_auto"] = last_auto;
    info["btfly"] = json!({
        "reachable": reachable,
        "token_present": token_present,
        "error": btfly.get("error").cloned().unwrap_or(Value::Null),
        "version": btfly.get("version").cloned().unwrap_or(Value::Null)
    });
    info["platform"] = json!({
        "configured": platform_configured,
        "base_url": pcfg.get("base_url").cloned().unwrap_or(Value::Null),
        "has_token": pcfg.get("has_token").cloned().unwrap_or(json!(false)),
        "kind": pcfg.get("kind").cloned().unwrap_or(Value::Null)
    });
    Ok(info)
}

/// 一键启动 BTFLy 守护进程（供交接页补齐入口调用）。
pub fn handoff_btfly_start(host: &Host) -> ccb_archive::Result<Value> {
    let started = adapters::btfly_start(host.layout)
        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    let btfly = adapters::btfly_status(host.layout);
    Ok(json!({
        "ok": true,
        "started": started.get("started").cloned().unwrap_or(json!(false)),
        "already": started.get("already").cloned().unwrap_or(json!(false)),
        "summary": started.get("summary").cloned().unwrap_or(Value::Null),
        "btfly": btfly
    }))
}

/// 自动值守只读状态：给 UI / Agent 一个不用猜的统一入口。
/// 每条规则返回 enabled / ready / state / last_ms / detail / missing / error，
/// 不触发任何外部请求或写入；平台配置取自 platform::info（已脱敏）。
pub fn status(host: &Host) -> ccb_archive::Result<Value> {
    let now = store::now_ms();
    let automation = store::read_automation(host.layout);
    let state = store::read_state(host.layout);
    let tick_seconds = automation["tick_seconds"]
        .as_u64()
        .unwrap_or(20)
        .clamp(5, 900);
    let last_tick_ms = state["last_auto_tick_ms"].as_u64().unwrap_or(0);

    let platform_info = match platform::config_status(host) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "error": store::sanitize_for_model(&e.to_string())}),
    };
    let pcfg = platform_info
        .get("config")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let auto_ingest = pcfg.get("auto_ingest").cloned().unwrap_or(Value::Null);
    let last_refresh = state
        .get("last_platform_refresh")
        .cloned()
        .unwrap_or(Value::Null);
    let last_sync_ms = pcfg["last_sync_ms"].as_u64().unwrap_or(0);
    let platform_configured = pcfg["kind"].as_str() == Some("ctfd")
        && pcfg["base_url"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && pcfg["has_token"].as_bool().unwrap_or(false);
    let platform_enabled = pcfg["auto_sync"].as_bool().unwrap_or(false);
    let mut p_missing: Vec<String> = Vec::new();
    if pcfg["kind"].as_str() != Some("ctfd") {
        p_missing.push("平台类型不是 CTFd（春秋适配暂不可用）".to_string());
    } else {
        if pcfg["base_url"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
        {
            p_missing.push("未保存平台地址".to_string());
        }
        if pcfg["has_token"].as_bool() != Some(true) {
            p_missing.push("未保存平台令牌".to_string());
        }
    }
    let refresh_ok = last_refresh.get("ok").and_then(Value::as_bool);
    let refresh_at = last_refresh["at_ms"].as_u64().unwrap_or(0);
    let ingest_ok = auto_ingest.get("ok").and_then(Value::as_bool);
    let ingest_at = auto_ingest["finished_ms"]
        .as_u64()
        .or_else(|| auto_ingest["last_attempt_ms"].as_u64())
        .unwrap_or(0);
    let ingest_error_count = auto_ingest["error_count"].as_u64().unwrap_or(0);
    // auto_tick 也会把本轮自动拉题结果嵌在 last_platform_refresh.auto_ingest；
    // 若 config 尚未落盘（异常提前返回），以本轮嵌套结果为准，避免假绿。
    let nested_ingest = last_refresh.get("auto_ingest").filter(|v| v.is_object());
    let nested_ok = nested_ingest.and_then(|v| v["ok"].as_bool());
    let nested_fresh = nested_ok == Some(false) && refresh_at >= ingest_at;
    let ingest_failed = ingest_ok == Some(false) || nested_fresh;
    let ingest_succeeded =
        ingest_ok == Some(true) || (nested_ok == Some(true) && refresh_at >= ingest_at);
    let ingest_error_text = if nested_fresh {
        nested_ingest
            .and_then(|v| v["error"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("自动拉题失败")
            .to_string()
    } else {
        auto_ingest["error"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("自动拉题失败")
            .to_string()
    };
    let mut p_error: Option<String> = None;
    if refresh_ok == Some(false) && refresh_at >= ingest_at {
        p_error = Some(
            last_refresh["error"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("平台刷新失败")
                .to_string(),
        );
    } else if ingest_failed {
        p_error = Some(ingest_error_text);
    } else if !ingest_succeeded
        && refresh_ok != Some(true)
        && let Some(text) = pcfg["last_error"].as_str().filter(|s| !s.trim().is_empty())
    {
        p_error = Some(text.to_string());
    }
    let (p_state, p_detail) = if platform_info["ok"].as_bool() == Some(false) {
        (
            "error",
            platform_info["error"]
                .as_str()
                .unwrap_or("读取平台配置失败")
                .to_string(),
        )
    } else if !platform_enabled {
        ("off", "平台自动同步未开启".to_string())
    } else if !platform_configured {
        ("blocked", "自动同步已开启，但平台配置不完整".to_string())
    } else if let Some(err) = p_error.as_ref() {
        ("error", format!("平台同步异常：{err}"))
    } else if ingest_failed {
        ("error", "自动拉题失败".to_string())
    } else if ingest_succeeded {
        if last_sync_ms > 0 {
            let extra = if ingest_error_count > 0 {
                format!("（部分条目异常 {ingest_error_count} 项，详见平台同步记录）")
            } else {
                String::new()
            };
            ("ok", format!("自动拉题已生效{extra}"))
        } else {
            ("pending", "已开启，等待首次自动拉题".to_string())
        }
    } else if last_sync_ms > 0 {
        ("ok", "最近完整同步已完成".to_string())
    } else if last_refresh.get("ok").and_then(Value::as_bool) == Some(true) {
        (
            "pending",
            format!(
                "平台刷新正常（{} 题），尚未完成首次自动拉题",
                last_refresh["fetched"].as_u64().unwrap_or(0)
            ),
        )
    } else {
        ("pending", "已开启，等待后台第一轮值班".to_string())
    };
    let last_platform_ms = [last_sync_ms, last_refresh["at_ms"].as_u64().unwrap_or(0)]
        .into_iter()
        .max()
        .filter(|n| *n > 0);
    let platform_rule = json!({
        "id": "platform_auto_sync",
        "label": "平台自动读题与入档",
        "enabled": platform_enabled,
        "ready": platform_configured,
        "state": p_state,
        "last_ms": last_platform_ms,
        "detail": p_detail,
        "missing": p_missing,
        "error": p_error,
        "last_refresh": last_refresh,
        "auto_ingest": auto_ingest,
        "last_sync_ms": last_sync_ms,
    });

    let global_handoff = automation["auto_handoff_btfly"].as_bool() == Some(true);
    let ready_info = Workspace::open(host.root, host.workspace_id)
        .ok()
        .and_then(|ws| ws.call("handoff-ready", &["*".to_string()]).ok());
    let contest_auto = ready_info.as_ref().and_then(|v| v["enabled"].as_bool()) == Some(true);
    let handoff_enabled = global_handoff || contest_auto;
    let last_auto = state
        .get("last_auto_result")
        .cloned()
        .unwrap_or(Value::Null);
    let btfly = last_auto.get("btfly").cloned().unwrap_or(Value::Null);
    let mut h_missing: Vec<String> = ready_info
        .as_ref()
        .and_then(|v| v["missing"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if handoff_enabled && ready_info.is_none() {
        h_missing.push("无法读取赛事交接设置（归档后台未响应或工作区不可用）".to_string());
    }
    if handoff_enabled && !contest_auto {
        h_missing.push("赛事交接尚未配置或赛事级自动值守未开启".to_string());
    }
    let btfly_reachable = btfly.get("reachable").and_then(Value::as_bool);
    let auto_start_btfly = ready_info
        .as_ref()
        .and_then(|v| v["config"]["auto_start_btfly"].as_bool())
        == Some(true);
    // BTFLy 未启动属于“未就绪”，不是规则异常；异常只记录真正的执行失败。
    let h_error = if btfly_reachable == Some(false) {
        last_action_error(&last_auto)
    } else {
        btfly
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                last_auto
                    .get("error")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| last_action_error(&last_auto))
    };
    let h_actions = last_auto
        .get("actions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .or_else(|| last_auto["actions_count"].as_u64().map(|n| n as usize))
        .unwrap_or(0);
    if handoff_enabled && configured_handoff(&ready_info) && btfly_reachable == Some(false) {
        let detail = btfly["error"].as_str().unwrap_or("无法连接");
        h_missing.push(if auto_start_btfly {
            format!("BTFLy 守护进程未运行（已设置自动启动，等待下一轮巡检；{detail}）")
        } else {
            format!("BTFLy 守护进程未启动（{detail}）")
        });
    }
    let h_retries = ready_info
        .as_ref()
        .map(|v| v["retries"].clone())
        .unwrap_or(Value::Null);
    let h_contest = ready_info
        .as_ref()
        .and_then(|v| v["contest"].as_str())
        .unwrap_or("")
        .to_string();
    let last_auto_disabled = last_auto["enabled"].as_bool() == Some(false);
    let (h_state, h_detail) = if !handoff_enabled {
        (
            "off",
            "自动交接 BTFLy 已关闭（可在自动化设置中重新开启）".to_string(),
        )
    } else if let Some(err) = h_error.as_ref() {
        ("error", format!("自动交接异常：{err}"))
    } else if !h_missing.is_empty() {
        (
            "blocked",
            format!("已开启但未就绪：{}", h_missing.join("；")),
        )
    } else if last_auto.is_null() || last_auto_disabled {
        ("pending", "已开启，等待后台第一轮值班".to_string())
    } else if h_actions > 0 {
        ("ok", format!("最近一轮执行 {h_actions} 个动作"))
    } else {
        (
            "waiting",
            "已开启，最近一轮无动作（等待蜂群未解信号或配置交接）".to_string(),
        )
    };
    let handoff_rule = json!({
        "id": "auto_handoff_btfly",
        "label": "蜂群未解题自动交接 BTFLy",
        "enabled": handoff_enabled,
        "ready": handoff_enabled && h_missing.is_empty(),
        "state": h_state,
        "contest": h_contest,
        "last_ms": last_auto["at_ms"].as_u64().filter(|n| *n > 0),
        "detail": h_detail,
        "missing": h_missing,
        "error": h_error,
        "actions_count": h_actions,
        "retries": h_retries,
        "auto_start_btfly": auto_start_btfly,
        "counts": ready_info.as_ref().map(|v| v["counts"].clone()).unwrap_or(Value::Null),
        "timeout_minutes": ready_info.as_ref().and_then(|v| v["config"]["timeout_minutes"].as_u64()),
    });
    let mut warnings: Vec<String> = vec![];
    if handoff_enabled && h_state == "blocked" {
        warnings.push(format!(
            "自动交接未就绪：{}",
            handoff_rule["missing"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("；")
        ));
    } else if handoff_enabled && h_state == "error" {
        warnings.push(format!(
            "自动交接异常：{}",
            h_error.as_deref().unwrap_or("未知错误")
        ));
    }

    let paused = automation["paused"].as_bool() == Some(true);
    Ok(json!({
        "ok": true,
        "at_ms": now,
        "paused": paused,
        "note": if paused { Some("自动值守已暂停") } else { None },
        "tick_seconds": tick_seconds,
        "last_auto_tick_ms": last_tick_ms,
        "next_tick_ms": if last_tick_ms > 0 { Some(last_tick_ms + tick_seconds * 1000) } else { None },
        "background": {
            "expected": "蜂群未解→建单/投递/回传，由归档后台常驻时钟推进；托盘退出界面不应中断",
            "last_auto_result": last_auto,
            "last_platform_refresh": last_refresh,
        },
        "automation": automation,
        "platform": {
            "ok": platform_info["ok"].clone(),
            "kind": pcfg["kind"].clone(),
            "configured": platform_configured,
            "auto_sync": platform_enabled,
            "last_sync_ms": last_sync_ms,
            "last_error": pcfg["last_error"].clone(),
            "auto_ingest": auto_ingest,
            "has_token": pcfg["has_token"].clone(),
            "base_url": pcfg["base_url"].clone(),
        },
        "rules": [platform_rule, handoff_rule],
        "warnings": warnings,
    }))
}

pub fn auto_tick(host: &Host, payload: &Value) -> ccb_archive::Result<Value> {
    store::ensure_seeded(host.layout)?;
    let now = store::now_ms();
    // C41：自动值守暂停时跳过所有自动处理（平台刷新/拉题、交接、建单派发），
    // 不改状态时间戳；手动操作与单次查询不经过此入口，不受影响。
    if paused_at(host.layout) {
        return Ok(json!({
            "ok": true,
            "skipped": "paused",
            "paused": true,
            "note": "自动值守已暂停",
            "at_ms": now
        }));
    }
    let force = payload.get("force").and_then(Value::as_bool) == Some(true);
    // 先做无锁的间隔判断，避免每个 15s 轮询都触碰状态锁。
    let pre_automation = store::read_automation(host.layout);
    let pre_interval_ms = pre_automation["tick_seconds"]
        .as_u64()
        .unwrap_or(20)
        .clamp(5, 900)
        * 1000;
    let pre_state = store::read_state(host.layout);
    let pre_last = pre_state["last_auto_tick_ms"].as_u64().unwrap_or(0);
    if !force && pre_last > 0 && now.saturating_sub(pre_last) < pre_interval_ms {
        return Ok(json!({"ok": true, "skipped": "interval", "at_ms": now}));
    }
    // 平台同步器：在状态锁之外做轻量刷新（网络请求可能数秒），不阻塞聊天等状态操作；
    // 若 refresh 发现新题或从未完成首次完整同步，再自动触发带附件的 platform::sync 入档。
    let platform_refresh = if platform::auto_sync_enabled(host.layout) {
        Some(match platform::refresh(host, &json!({})) {
            Ok(r) => {
                let needs_sync = r.get("needs_sync").and_then(Value::as_bool) == Some(true);
                let mut entry = json!({
                    "at_ms": now,
                    "ok": true,
                    "fetched": r.get("fetched").cloned().unwrap_or(json!(0)),
                    "solved": r.get("solved").cloned().unwrap_or(json!(0)),
                    "changed": r.get("changed").cloned().unwrap_or(json!(0)),
                    "new": r.get("new").cloned().unwrap_or(json!(0)),
                    "needs_sync": needs_sync,
                    "swarm_solved": r.get("swarm_solved").cloned().unwrap_or(Value::Null),
                });
                if needs_sync {
                    match platform::auto_ingest(host) {
                        Ok(ingest) => entry["auto_ingest"] = ingest,
                        Err(e) => {
                            let message = store::sanitize_for_model(&e.to_string());
                            entry["auto_ingest"] = json!({
                                "ok": false,
                                "at_ms": store::now_ms(),
                                "error": message,
                            });
                        }
                    }
                }
                entry
            }
            Err(e) => json!({
                "at_ms": now,
                "ok": false,
                "error": store::sanitize_for_model(&e.to_string()),
            }),
        })
    } else {
        None
    };
    let _lock = store::StateLock::acquire(&store::harness_dir(host.layout))?;
    let automation = store::read_automation(host.layout);
    let interval_ms = automation["tick_seconds"]
        .as_u64()
        .unwrap_or(20)
        .clamp(5, 900)
        * 1000;
    let mut state = store::read_state(host.layout);
    let last = state["last_auto_tick_ms"].as_u64().unwrap_or(0);
    if !force && last > 0 && now.saturating_sub(last) < interval_ms {
        return Ok(json!({"ok": true, "skipped": "interval", "at_ms": now}));
    }
    state["last_auto_tick_ms"] = json!(now);
    if let Some(refresh) = platform_refresh {
        state["last_platform_refresh"] = refresh;
    }
    let global_on = automation["auto_handoff_btfly"].as_bool() == Some(true);
    let mut ws_opt = None;
    if !global_on {
        let ws = match Workspace::open(host.root, host.workspace_id) {
            Ok(ws) => ws,
            Err(_) => {
                let result = json!({
                    "ok": true,
                    "enabled": false,
                    "at_ms": now,
                    "note": "全局自动交接未开启，且工作区不可用"
                });
                state["last_auto_result"] = json!({
                    "ok": true,
                    "enabled": false,
                    "at_ms": now,
                    "actions_count": 0
                });
                store::write_state(host.layout, &state)?;
                return Ok(result);
            }
        };
        let contest_auto = ws
            .snapshot()
            .ok()
            .is_some_and(|snapshot| any_contest_auto(&snapshot));
        if !contest_auto {
            let result = json!({
                "ok": true,
                "enabled": false,
                "at_ms": now,
                "note": "全局自动交接与赛事级自动值守均未开启"
            });
            state["last_auto_result"] = json!({
                "ok": true,
                "enabled": false,
                "at_ms": now,
                "actions_count": 0
            });
            store::write_state(host.layout, &state)?;
            return Ok(result);
        }
        ws_opt = Some(ws);
    }
    let max_steps = automation["max_steps"].as_u64().unwrap_or(6).clamp(2, 12) as usize;
    let mut actions: Vec<Value> = vec![];
    let (_, token) = adapters::btfly_config(host.layout);
    let ws = match ws_opt {
        Some(ws) => ws,
        None => match Workspace::open(host.root, host.workspace_id) {
            Ok(ws) => ws,
            Err(e) => {
                let message = store::sanitize_for_model(&e.to_string());
                actions.push(json!({"tool": "workspace", "ok": false, "error": message}));
                let result = json!({
                    "ok": true,
                    "enabled": true,
                    "at_ms": now,
                    "actions": actions,
                    "btfly": {"reachable": false}
                });
                state["last_auto_result"] = result.clone();
                store::write_state(host.layout, &state)?;
                return Ok(result);
            }
        },
    };
    let mut snap = ws.snapshot()?;
    let auto_start = any_contest_field(&snap, "auto_start_btfly");
    let mut system_result = adapters::btfly_system_raw(host.layout, true, 2000);
    if system_result.is_err() && auto_start {
        match adapters::btfly_start(host.layout) {
            Ok(info) => {
                actions.push(json!({
                    "tool": "btfly_auto_start",
                    "ok": true,
                    "started": info.get("started").cloned().unwrap_or(json!(false)),
                    "summary": info.get("summary").cloned().unwrap_or(Value::Null)
                }));
                system_result = adapters::btfly_system_raw(host.layout, true, 2000);
            }
            Err(e) => actions.push(json!({
                "tool": "btfly_auto_start",
                "ok": false,
                "error": e
            })),
        }
    }
    let env = BtflyEnv {
        layout: host.layout,
        reachable: system_result.is_ok(),
        error: system_result.as_ref().err().cloned(),
        token_present: token.is_some(),
    };
    let mut btfly_summary = json!({"reachable": env.reachable});
    if let Some(err) = &env.error {
        btfly_summary["error"] = json!(err);
    }

    // 1) 摄取蜂群扩展写入的本地未解信号（自动 tool-report；不改蜂群任何逻辑）。
    let ingested = ingest_swarm_signals(host, &ws, &snap, &mut actions);
    if ingested > 0
        && let Ok(fresh) = ws.snapshot()
    {
        snap = fresh;
    }

    // 1b) 蜂群已解出同步：solved-flags.jsonl → 匹配任务 → 账本/平台状态/归档回执。
    if platform::auto_sync_enabled(host.layout) {
        match platform::swarm_sync_tick(host, &ws) {
            Ok(v) => {
                let rows = v["results"].as_array().cloned().unwrap_or_default();
                let touched = rows.iter().any(|row| {
                    row["summary"]["new"].as_u64().unwrap_or(0) > 0
                        || row["summary"]["verified"].as_u64().unwrap_or(0) > 0
                });
                if !rows.is_empty() {
                    actions.push(json!({"tool": "swarm_solved", "result": v}));
                }
                if touched && let Ok(fresh) = ws.snapshot() {
                    snap = fresh;
                }
            }
            Err(e) => actions.push(json!({
                "tool": "swarm_solved",
                "ok": false,
                "error": store::sanitize_for_model(&e.to_string()),
            })),
        }
    }

    // 1) 先对每个赛事执行 handoff-tick。
    for contest in snap["contests"].as_array().into_iter().flatten() {
        let Some(c) = contest["id"].as_str() else {
            continue;
        };
        match ws.call("handoff-tick", &[c.to_string()]) {
            Ok(result) => {
                let rows = result["actions"].as_array().cloned().unwrap_or_default();
                for row in rows {
                    actions.push(json!({"contest": c, "tool": "handoff_tick", "action": row}));
                }
            }
            Err(e) => actions.push(json!({
                "contest": c,
                "tool": "handoff_tick",
                "error": store::sanitize_for_model(&e.to_string())
            })),
        }
    }

    // 2) 建题：对 dispatched 且 state.json 无可用映射的题目。
    let mut snap2 = match ws.snapshot() {
        Ok(v) => v,
        Err(e) => {
            actions.push(
                json!({"tool": "snapshot", "error": store::sanitize_for_model(&e.to_string())}),
            );
            Value::Null
        }
    };
    let mut created_any = false;
    if snap2.is_object() {
        for contest in snap2["contests"].as_array().into_iter().flatten() {
            let Some(c) = contest["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let Some(bridge_text) = bridge_of(contest) else {
                continue;
            };
            let bridge = Path::new(&bridge_text);
            let tasks: Vec<Value> = snap2["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| {
                    row["contest"].as_str() == Some(c.as_str())
                        && row["handoff"]["state"].as_str() == Some("dispatched")
                })
                .cloned()
                .collect();
            for row in tasks {
                let Some(t) = row["task"].as_str().map(str::to_owned) else {
                    continue;
                };
                let Some(handoff_id) = row["handoff"]["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let map_key = mapping_key(&c, &t, &handoff_id);
                let existing = state["btfly"].get(&map_key).cloned();
                let needs_create = match &existing {
                    None => true,
                    Some(entry) => {
                        let id = entry["btfly_task_id"].as_str().unwrap_or("");
                        let st = entry["status"].as_str().unwrap_or("");
                        id.is_empty() && matches!(st, "error" | "created" | "start_failed")
                    }
                };
                if !needs_create {
                    continue;
                }
                if actions
                    .iter()
                    .filter(|a| a["tool"].as_str() == Some("btfly_create"))
                    .count()
                    >= max_steps
                {
                    break;
                }
                let package = match read_package(bridge, host.layout, &c, &t, &handoff_id) {
                    Ok(p) => p,
                    Err(e) => {
                        let mut entry = existing.unwrap_or_else(|| {
                            json!({
                                "contest": c,
                                "task": t,
                                "btfly_task_id": "",
                                "created_ms": store::now_ms(),
                                "status": "error",
                                "last_poll_ms": 0
                            })
                        });
                        entry["last_error"] = json!(e);
                        update_btfly_entry(&mut state, &map_key, entry);
                        actions.push(json!({
                            "contest": c,
                            "task": t,
                            "handoff": handoff_id,
                            "tool": "btfly_create",
                            "ok": false,
                            "error": e
                        }));
                        continue;
                    }
                };
                if !env.token_present || !env.reachable {
                    let message = if !env.token_present {
                        "BTFLy 尚未配置令牌".to_string()
                    } else {
                        env.error
                            .clone()
                            .unwrap_or_else(|| "BTFLy 未启动".to_string())
                    };
                    let mut entry = existing.unwrap_or_else(|| {
                        json!({
                            "contest": c,
                            "task": t,
                            "btfly_task_id": "",
                            "created_ms": store::now_ms(),
                            "status": "error",
                            "last_poll_ms": 0
                        })
                    });
                    entry["last_error"] = json!(message);
                    update_btfly_entry(&mut state, &map_key, entry);
                    actions.push(json!({
                        "contest": c,
                        "task": t,
                        "handoff": handoff_id,
                        "tool": "btfly_create",
                        "ok": false,
                        "error": message
                    }));
                    continue;
                }
                // 不传 modelProfile：BTFLy 由其 .env 的 CTF_DEFAULT_MODEL 选模型档案
                // （Harness 的模型 ID 不是 BTFLy profile，传入会被 daemon 以 HTTP 400 拒绝）。
                let body = json!({
                    "title": package.title,
                    "category": package.category,
                    "description": package.description
                });
                let created = match adapters::btfly_post_json(host.layout, "/api/tasks", &body) {
                    Ok(v) => v,
                    Err(e) => {
                        let mut entry = existing.unwrap_or_else(|| {
                            json!({
                                "contest": c,
                                "task": t,
                                "btfly_task_id": "",
                                "created_ms": store::now_ms(),
                                "status": "error",
                                "last_poll_ms": 0
                            })
                        });
                        entry["last_error"] = json!(e);
                        update_btfly_entry(&mut state, &map_key, entry);
                        actions.push(json!({
                            "contest": c,
                            "task": t,
                            "handoff": handoff_id,
                            "tool": "btfly_create",
                            "ok": false,
                            "error": e
                        }));
                        continue;
                    }
                };
                let Some(btfly_task_id) = extract_task_id(&created) else {
                    let message = "BTFLy 响应格式错误".to_string();
                    let mut entry = existing.unwrap_or_else(|| {
                        json!({
                            "contest": c,
                            "task": t,
                            "btfly_task_id": "",
                            "created_ms": store::now_ms(),
                            "status": "error",
                            "last_poll_ms": 0
                        })
                    });
                    entry["last_error"] = json!(message);
                    update_btfly_entry(&mut state, &map_key, entry);
                    actions.push(json!({
                        "contest": c,
                        "task": t,
                        "handoff": handoff_id,
                        "tool": "btfly_create",
                        "ok": false,
                        "error": message
                    }));
                    continue;
                };
                let mut entry = json!({
                    "contest": c,
                    "task": t,
                    "btfly_task_id": btfly_task_id,
                    "created_ms": store::now_ms(),
                    "status": "created",
                    "last_poll_ms": 0
                });
                // 附件尽力而为：失败仅记 last_error。
                let files_dir = bridge
                    .join("inbox")
                    .join(&c)
                    .join(&t)
                    .join(&handoff_id)
                    .join("files");
                let mut attach_error: Option<String> = None;
                for name in &package.files {
                    let safe_name = Path::new(name);
                    if safe_name.components().count() != 1 {
                        continue;
                    }
                    let path = files_dir.join(name);
                    let Ok(meta) = fs::metadata(&path) else {
                        continue;
                    };
                    if !meta.is_file() || meta.len() > 10 * 1024 * 1024 {
                        continue;
                    }
                    let Ok(bytes) = fs::read(&path) else {
                        continue;
                    };
                    if let Err(e) =
                        adapters::btfly_upload_attachment(host.layout, &btfly_task_id, name, &bytes)
                    {
                        entry["last_error"] = json!(e);
                        attach_error = Some(e);
                    }
                }
                update_btfly_entry(&mut state, &map_key, entry.clone());
                actions.push(json!({
                    "contest": c,
                    "task": t,
                    "handoff": handoff_id,
                    "tool": "btfly_create",
                    "ok": true,
                    "btfly_task_id": btfly_task_id
                }));
                created_any = true;
                // 启动任务；失败保留映射与 start_failed 状态，下次仅重试 start。
                match adapters::btfly_post_empty(
                    host.layout,
                    &format!("/api/tasks/{btfly_task_id}/start"),
                ) {
                    Ok(_) => {
                        entry["status"] = json!("running");
                        if let Some(err) = &attach_error {
                            entry["last_error"] = json!(err);
                        } else {
                            remove_last_error(&mut entry);
                        }
                        actions.push(json!({
                            "contest": c,
                            "task": t,
                            "handoff": handoff_id,
                            "tool": "btfly_start",
                            "ok": true,
                            "btfly_task_id": btfly_task_id
                        }));
                    }
                    Err(e) => {
                        entry["status"] = json!("start_failed");
                        entry["last_error"] = json!(e);
                        actions.push(json!({
                            "contest": c,
                            "task": t,
                            "handoff": handoff_id,
                            "tool": "btfly_start",
                            "ok": false,
                            "error": e
                        }));
                    }
                }
                update_btfly_entry(&mut state, &map_key, entry);
            }
        }
    }

    // 2b) 重试 start_failed / created 且有任务 id 的映射。
    if env.token_present && env.reachable {
        let keys: Vec<String> = state["btfly"]
            .as_object()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        for key in keys {
            let mut entry = state["btfly"][&key].clone();
            let st = entry["status"].as_str().unwrap_or("");
            let id = entry["btfly_task_id"].as_str().unwrap_or("").to_string();
            if id.is_empty() || !matches!(st, "start_failed" | "created") {
                continue;
            }
            match adapters::btfly_post_empty(host.layout, &format!("/api/tasks/{id}/start")) {
                Ok(_) => {
                    entry["status"] = json!("running");
                    remove_last_error(&mut entry);
                    actions.push(json!({"handoff": key, "tool": "btfly_start", "ok": true}));
                }
                Err(e) => {
                    entry["status"] = json!("start_failed");
                    entry["last_error"] = json!(e);
                    actions.push(
                        json!({"handoff": key, "tool": "btfly_start", "ok": false, "error": e}),
                    );
                }
            }
            update_btfly_entry(&mut state, &key, entry);
        }
    }

    // 3) 轮询映射并写 outbox。
    if created_any && let Ok(fresh) = ws.snapshot() {
        snap2 = fresh;
    }
    let keys: Vec<String> = state["btfly"]
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    for key in keys {
        let mut entry = state["btfly"][&key].clone();
        let st = entry["status"].as_str().unwrap_or("");
        if matches!(st, "done" | "collected") {
            continue;
        }
        if entry["btfly_task_id"].as_str().unwrap_or("").is_empty() {
            continue;
        }
        let Some(contest) = entry["contest"].as_str().map(str::to_owned) else {
            continue;
        };
        let Some(task) = entry["task"].as_str().map(str::to_owned) else {
            continue;
        };
        if !snap2.is_object() {
            update_btfly_entry(&mut state, &key, entry);
            continue;
        }
        let Some(row) = find_task_in(&snap2, &contest, &task) else {
            entry["status"] = json!("done");
            update_btfly_entry(&mut state, &key, entry);
            continue;
        };
        let handoff_state = row["handoff"]["state"].as_str().unwrap_or("");
        if matches!(
            handoff_state,
            "returned" | "submitted" | "cancelled" | "queued"
        ) {
            entry["status"] = json!("done");
            update_btfly_entry(&mut state, &key, entry);
            continue;
        }
        if handoff_state != "dispatched" {
            continue;
        }
        let Some(bridge_text) = find_contest_in(&snap2, &contest).and_then(bridge_of) else {
            entry["last_error"] = json!("交接目录不存在");
            update_btfly_entry(&mut state, &key, entry);
            continue;
        };
        let handoff_id = key.rsplit('/').next().unwrap_or(&key).to_string();
        poll_mapping(
            &ws,
            &env,
            Path::new(&bridge_text),
            &contest,
            &task,
            &handoff_id,
            &mut entry,
            &mut actions,
        );
        update_btfly_entry(&mut state, &key, entry);
    }

    let result = json!({
        "ok": true,
        "enabled": true,
        "at_ms": now,
        "actions": actions,
        "btfly": btfly_summary
    });
    let action_error = last_action_error(&json!({"actions": actions}));
    state["last_auto_result"] = json!({
        "ok": true,
        "enabled": true,
        "at_ms": now,
        "actions_count": actions.len(),
        "error": action_error,
        "btfly": btfly_summary
    });
    store::write_state(host.layout, &state)?;
    Ok(result)
}

#[cfg(test)]
mod prompt_reference_tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "ccb-automation-{tag}-{}-{}-{}",
                std::process::id(),
                store::now_ms(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_kb_fixture(base: &Path) {
        let dir = base
            .join("04-Setup")
            .join("knowledge")
            .join("ctf")
            .join("main-原理版")
            .join("principles");
        fs::create_dir_all(&dir).unwrap();
        let index = json!({
            "schema_version": 4,
            "retrieval_mode": "field-aware-lexical",
            "ranking": {"title": 5.0, "summary": 4.0},
            "nodes": {
                "principle-0001": {
                    "line": 1,
                    "title": "堆溢出覆盖返回地址",
                    "family": "binary.stack",
                    "keywords": ["堆溢出", "返回地址"],
                    "aliases": ["heap overflow"],
                    "retrieval_summary": "binary.stack｜堆溢出覆盖返回地址｜前提：存在堆溢出",
                    "field_terms": {
                        "title": ["堆溢", "溢出", "堆溢出", "覆盖", "返回", "地址", "返回地址"],
                        "summary": ["堆溢", "溢出", "堆溢出"]
                    }
                }
            },
            "families": {"binary.stack": ["principle-0001"]},
            "terms": {
                "堆溢": ["principle-0001"],
                "溢出": ["principle-0001"],
                "堆溢出": ["principle-0001"],
                "覆盖": ["principle-0001"],
                "返回": ["principle-0001"],
                "地址": ["principle-0001"],
                "返回地址": ["principle-0001"]
            }
        });
        fs::write(
            dir.join("RETRIEVAL-INDEX.json"),
            serde_json::to_string_pretty(&index).unwrap(),
        )
        .unwrap();
        let node = json!({
            "node_id": "principle-0001",
            "title": "堆溢出覆盖返回地址",
            "family": "binary.stack",
            "retrieval_summary": "binary.stack｜堆溢出覆盖返回地址｜前提：存在堆溢出"
        });
        fs::write(dir.join("CORE-NODES.jsonl"), format!("{node}\n")).unwrap();
    }

    fn write_handoff(bridge: &Path, prompt: &str, title: &str, category: &str) {
        let dir = bridge.join("inbox").join("c1").join("t1").join("h0001");
        fs::create_dir_all(&dir).unwrap();
        let meta = json!({"title": title, "category": category, "files": []});
        fs::write(dir.join("handoff.json"), meta.to_string()).unwrap();
        fs::write(dir.join("prompt.md"), prompt).unwrap();
    }

    #[test]
    fn dispatch_package_appends_knowledge_reference_and_search_guidance() {
        let dir = TempDir::new("kbhit");
        let layout = Layout::from_base(&dir.0);
        write_kb_fixture(&dir.0);
        let bridge = dir.0.join("bridge");
        write_handoff(
            &bridge,
            "# 题目：堆溢出覆盖返回地址\n\n请分析二进制并找出 flag。",
            "堆溢出覆盖返回地址",
            "pwn",
        );
        let package = read_package(&bridge, &layout, "c1", "t1", "h0001").unwrap();
        assert_eq!(package.title, "堆溢出覆盖返回地址");
        assert!(
            package.description.contains("请分析二进制并找出 flag"),
            "{}",
            package.description
        );
        assert!(
            package.description.contains("## 内置知识库参考"),
            "{}",
            package.description
        );
        assert!(
            package.description.contains("1. 堆溢出覆盖返回地址"),
            "{}",
            package.description
        );
        assert!(
            package.description.contains("## 联网检索指引"),
            "{}",
            package.description
        );
        assert!(
            package
                .description
                .contains("curl -sL 'https://www.bing.com/search?format=rss&q="),
            "{}",
            package.description
        );
        // 参考段在题面之后（附在题目描述后）
        let prompt_at = package.description.find("请分析二进制").unwrap();
        let kb_at = package.description.find("## 内置知识库参考").unwrap();
        let guide_at = package.description.find("## 联网检索指引").unwrap();
        assert!(prompt_at < kb_at && kb_at < guide_at);
        // 摘要截断在 300 字内
        let summary_line = package
            .description
            .lines()
            .find(|l| l.starts_with("1. "))
            .unwrap();
        assert!(
            summary_line.chars().count() <= 60 + 300 + 8,
            "{summary_line}"
        );
    }

    #[test]
    fn dispatch_package_is_not_blocked_when_kb_missing_and_dedupes_reference() {
        let dir = TempDir::new("nokb");
        let layout = Layout::from_base(&dir.0);
        let bridge = dir.0.join("bridge");
        write_handoff(&bridge, "# 题面\n\n描述正文", "Web SQL 注入", "Web");
        let package = read_package(&bridge, &layout, "c1", "t1", "h0001").unwrap();
        assert!(package.description.contains("描述正文"));
        assert!(
            package.description.contains("## 联网检索指引"),
            "{}",
            package.description
        );
        assert!(
            !package.description.contains("内置知识库参考"),
            "{}",
            package.description
        );

        // 派题包内已含参考段（handoff_create 已注入）时再次注入不重复追加。
        let already =
            "# 题面\n\n## 内置知识库参考\n\n1. 某原理：某摘要\n\n## 联网检索指引\n\n- 示例\n"
                .to_string();
        write_handoff(&bridge, &already, "Web SQL 注入", "Web");
        let package = read_package(&bridge, &layout, "c1", "t1", "h0001").unwrap();
        assert_eq!(package.description.matches("内置知识库参考").count(), 1);
        assert_eq!(package.description.matches("联网检索指引").count(), 1);
    }

    #[test]
    fn inject_prompt_reference_skips_empty_query_and_keeps_base() {
        let dir = TempDir::new("empty");
        let layout = Layout::from_base(&dir.0);
        assert_eq!(
            inject_prompt_reference("原始描述", &layout, "", ""),
            "原始描述"
        );
        let with_guide = inject_prompt_reference("原始描述", &layout, "AES", "Crypto");
        assert!(with_guide.starts_with("原始描述"));
        assert!(with_guide.contains("## 联网检索指引"));
    }

    #[test]
    fn prompt_reference_injected_by_handoff_is_honored_in_dispatch() {
        // 模拟 handoff_create 已把参考段写入 prompt.md：派发时原样保留，不重复。
        let dir = TempDir::new("handoffkb");
        let layout = Layout::from_base(&dir.0);
        write_kb_fixture(&dir.0);
        let reference = ccb_archive::solved::prompt_reference(&layout, "堆溢出覆盖返回地址 Pwn");
        assert!(reference.contains("## 内置知识库参考"), "{reference}");
        let prompt =
            format!("# 题目\n\n## 二、题面\n\n正文\n\n{reference}## 三、你的任务\n\n解题\n");
        let bridge = dir.0.join("bridge");
        write_handoff(&bridge, &prompt, "堆溢出覆盖返回地址", "pwn");
        let package = read_package(&bridge, &layout, "c1", "t1", "h0001").unwrap();
        assert_eq!(package.description.matches("内置知识库参考").count(), 1);
        assert_eq!(package.description.matches("联网检索指引").count(), 1);
        assert!(package.description.contains("## 三、你的任务"));
    }
}
