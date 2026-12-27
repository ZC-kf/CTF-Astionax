//! Harness 本地数据目录、原子写入、预设种子、状态/策略/自动化读写与脱敏。
use crate::presets;
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fs, io};

pub const AUTO_SCHEMA: &str = "ccb-harness-auto/1";
pub const POLICY_SCHEMA: &str = "ccb-harness-policy/1";
pub const STATE_SCHEMA: &str = "ccb-harness-state/1";
pub const SKILLS_SCHEMA: &str = "ccb-harness-skills/1";
pub const SANITIZE_MAX_CHARS: usize = 4000;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

pub fn harness_dir(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("harness")
}

pub fn sessions_dir(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("sessions")
}

pub fn skills_dir(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("skills")
}

pub fn tmp_dir(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("tmp")
}

pub fn skills_state_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("skills-state.json")
}

pub fn experiences_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("experiences.jsonl")
}

pub fn rules_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("rules.md")
}

pub fn automation_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("automation.json")
}

pub fn policy_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("policy.json")
}

pub fn state_path(layout: &Layout) -> PathBuf {
    harness_dir(layout).join("state.json")
}

pub fn random_hex() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = u64::from(std::process::id());
    let mut out = String::with_capacity(32);
    for round in 0..2u64 {
        let mut h = DefaultHasher::new();
        (nanos, pid, next_seq(), round, 0x9e37_79b9_7f4a_7c15u64).hash(&mut h);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

pub fn random_key() -> String {
    random_hex()
}

fn utc_parts(ms: u64) -> (i64, i64, i64, i64, i64, i64) {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

pub fn session_id_at(ms: u64) -> String {
    let (y, m, d, hh, mm, ss) = utc_parts(ms);
    format!(
        "s{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}-{}",
        &random_hex()[..4]
    )
}

pub fn valid_session_id(id: &str) -> bool {
    (6..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn path_terminator(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '"' | '\''
                | '`'
                | ','
                | ';'
                | '，'
                | '。'
                | '；'
                | '、'
                | '：'
                | '！'
                | '？'
                | '）'
                | '('
                | ')'
                | ']'
                | '}'
                | '>'
                | '》'
                | '】'
                | '”'
                | '’'
        )
}

fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '\\' | '/' | ':' | '.' | '_' | '-' | ' ' | '中'..='鿿')
}

fn is_path_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let p = chars[idx - 1];
    !(p.is_ascii_alphanumeric() || matches!(p, '_' | '/' | '\\' | ':'))
}

/// 将 Windows 绝对路径（`C:\...`、`D:/...`）与 UNC 路径替换为 `[路径已省略]`，并截断长度。
pub fn sanitize_for_model(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let drive = c.is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\' | '/'));
        let unc = ((c == '\\' && chars.get(i + 1) == Some(&'\\'))
            || (c == '/' && chars.get(i + 1) == Some(&'/')))
            && chars
                .get(i + 2)
                .is_some_and(|next| is_path_char(*next) && !path_terminator(*next));
        if (drive || unc) && is_path_boundary(&chars, i) {
            let mut j = i;
            while j < chars.len() && !path_terminator(chars[j]) {
                j += 1;
            }
            if j > i {
                out.push_str("[路径已省略]");
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    truncate_chars(&out, SANITIZE_MAX_CHARS)
}

pub fn sanitize_json(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(sanitize_for_model(s)),
        Value::Array(items) => Value::Array(items.iter().map(sanitize_json).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), sanitize_json(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> ccb_archive::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
    }
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{}", std::process::id(), next_seq()));
    fs::write(&tmp, bytes).map_err(|e| format!("无法写入临时文件：{e}"))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法保存文件：{e}").into());
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &Value) -> ccb_archive::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    atomic_write(path, text.as_bytes())
}

pub fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn append_jsonl(path: &Path, value: &Value) -> ccb_archive::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
    }
    let line = serde_json::to_string(value)?;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("无法打开事件文件：{e}"))?;
    f.write_all(line.as_bytes())
        .and_then(|_| f.write_all(b"\n"))
        .and_then(|_| f.flush())
        .map_err(|e| format!("无法写入事件文件：{e}").into())
}

pub fn read_jsonl(path: &Path) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(path) else {
        return vec![];
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn jsonl_text(rows: &[Value]) -> String {
    let mut out = String::new();
    for row in rows {
        if let Ok(line) = serde_json::to_string(row) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// 状态目录互斥锁（目录锁，带超时与陈旧锁清理）。
pub struct StateLock {
    path: PathBuf,
}

impl StateLock {
    pub fn acquire(dir: &Path) -> ccb_archive::Result<Self> {
        fs::create_dir_all(dir).map_err(|e| format!("无法创建 Harness 数据目录：{e}"))?;
        let path = dir.join("state.lock");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .is_some_and(|d| d.as_secs() >= 15);
                    if stale {
                        let _ = fs::remove_dir_all(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err("Harness 状态正被占用，请稍后重试".into());
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => return Err(format!("无法创建状态锁：{e}").into()),
            }
        }
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.path);
    }
}

/// 只创建缺失的内置数据文件，不覆盖用户已有文件。
pub fn ensure_seeded(layout: &Layout) -> ccb_archive::Result<()> {
    let dir = harness_dir(layout);
    for sub in ["", "sessions", "skills", "tmp"] {
        let p = if sub.is_empty() {
            dir.clone()
        } else {
            dir.join(sub)
        };
        fs::create_dir_all(&p).map_err(|e| format!("无法创建 Harness 数据目录：{e}"))?;
    }
    let presets_path = dir.join("presets.json");
    if !presets_path.exists() {
        write_json(&presets_path, &json!({"version": 1}))?;
    }
    for skill in presets::BUILTIN_SKILLS {
        let p = skills_dir(layout).join(skill.name).join("SKILL.md");
        if !p.exists() {
            atomic_write(&p, skill.content.as_bytes())?;
        }
    }
    let skills_state_file = skills_state_path(layout);
    if !skills_state_file.exists() {
        write_json(
            &skills_state_file,
            &json!({"schema": SKILLS_SCHEMA, "enabled": {}, "user_owned": {}}),
        )?;
    }
    let exps = experiences_path(layout);
    if !exps.exists() {
        let rows = presets::default_experiences(now_ms());
        atomic_write(&exps, jsonl_text(&rows).as_bytes())?;
    }
    let rules = rules_path(layout);
    if !rules.exists() {
        atomic_write(&rules, presets::DEFAULT_RULES.as_bytes())?;
    }
    if !automation_path(layout).exists() {
        write_json(&automation_path(layout), &automation_default())?;
    }
    if !policy_path(layout).exists() {
        write_json(
            &policy_path(layout),
            &json!({"schema": POLICY_SCHEMA, "allow": [], "updated_ms": 0}),
        )?;
    }
    if !state_path(layout).exists() {
        write_json(&state_path(layout), &state_default())?;
    }
    Ok(())
}

pub fn skills_state(layout: &Layout) -> Value {
    let mut out = json!({"schema": SKILLS_SCHEMA, "enabled": {}, "user_owned": {}});
    if let Some(v) = read_json(&skills_state_path(layout))
        && let Some(obj) = v.as_object()
    {
        for field in ["enabled", "user_owned"] {
            if let Some(src) = obj.get(field).and_then(Value::as_object) {
                let mut map = Map::new();
                for (k, val) in src {
                    if val.is_boolean() {
                        map.insert(k.clone(), val.clone());
                    }
                }
                out[field] = Value::Object(map);
            }
        }
    }
    out
}

pub fn write_skills_state(layout: &Layout, state: &Value) -> ccb_archive::Result<()> {
    write_json(&skills_state_path(layout), state)
}

pub fn skill_enabled(state: &Value, name: &str) -> bool {
    state["enabled"].get(name).and_then(Value::as_bool) != Some(false)
}

pub fn skill_is_user_owned(state: &Value, name: &str) -> bool {
    state["user_owned"].get(name).and_then(Value::as_bool) == Some(true)
}

pub fn set_skill_state_flag(
    layout: &Layout,
    name: &str,
    enabled: Option<bool>,
    user_owned: bool,
) -> ccb_archive::Result<Value> {
    let mut state = skills_state(layout);
    if let Some(v) = enabled {
        state["enabled"][name] = json!(v);
    }
    if user_owned {
        state["user_owned"][name] = json!(true);
    }
    write_skills_state(layout, &state)?;
    Ok(state)
}

pub fn read_rules(layout: &Layout) -> String {
    match fs::read_to_string(rules_path(layout)) {
        Ok(text) => text,
        Err(_) => presets::DEFAULT_RULES.to_string(),
    }
}

pub fn write_rules(layout: &Layout, text: &str) -> ccb_archive::Result<()> {
    atomic_write(&rules_path(layout), text.as_bytes())
}

pub fn read_experiences(layout: &Layout) -> Vec<Value> {
    read_jsonl(&experiences_path(layout))
        .into_iter()
        .filter(|v| v.is_object())
        .map(|mut v| {
            if !v.get("enabled").is_some_and(Value::is_boolean) {
                v["enabled"] = json!(true);
            }
            if !v.get("uses").is_some_and(Value::is_u64) {
                v["uses"] = json!(0);
            }
            if !v.get("last_used_ms").is_some_and(Value::is_u64) {
                v["last_used_ms"] = json!(0);
            }
            if !v.get("created_ms").is_some_and(Value::is_u64) {
                v["created_ms"] = json!(0);
            }
            v
        })
        .collect()
}

pub fn write_experiences(layout: &Layout, rows: &[Value]) -> ccb_archive::Result<()> {
    let text = jsonl_text(rows);
    atomic_write(&experiences_path(layout), text.as_bytes())
}

/// 自动化默认值版本：旧配置无此标记时一次性迁移（第 9 条自动交接默认开启）。
pub const AUTO_DEFAULTS_VERSION: u64 = 2;

pub fn automation_default() -> Value {
    json!({
        "schema": AUTO_SCHEMA,
        "auto_handoff_btfly": true,
        "paused": false,
        "defaults_version": AUTO_DEFAULTS_VERSION,
        "tick_seconds": 20,
        "max_steps": 6,
        "swarm_msg_port": 9400,
        "updated_ms": 0
    })
}

fn valid_tick(v: &Value) -> Option<Value> {
    v.as_u64()
        .filter(|n| (5..=900).contains(n))
        .map(Value::from)
}
fn valid_steps(v: &Value) -> Option<Value> {
    v.as_u64().filter(|n| (2..=12).contains(n)).map(Value::from)
}
fn valid_port(v: &Value) -> Option<Value> {
    v.as_u64()
        .filter(|n| (1..=65535).contains(n))
        .map(Value::from)
}

pub fn read_automation(layout: &Layout) -> Value {
    let mut out = automation_default();
    let mut migrate = false;
    if let Some(v) = read_json(&automation_path(layout))
        && let Some(obj) = v.as_object()
    {
        let version = obj
            .get("defaults_version")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if version < AUTO_DEFAULTS_VERSION {
            // 旧配置无 defaults_version 标记：一次性迁移为 auto_handoff_btfly=true 并写回；
            // 迁移后带标记，用户此后手动关闭（false）会被正常保存。
            out["auto_handoff_btfly"] = json!(true);
            out["defaults_version"] = json!(AUTO_DEFAULTS_VERSION);
            migrate = true;
        } else {
            if let Some(b) = obj.get("auto_handoff_btfly").and_then(Value::as_bool) {
                out["auto_handoff_btfly"] = json!(b);
            }
            out["defaults_version"] = json!(version);
        }
        if let Some(b) = obj.get("paused").and_then(Value::as_bool) {
            out["paused"] = json!(b);
        }
        if let Some(n) = obj.get("tick_seconds").and_then(valid_tick) {
            out["tick_seconds"] = n;
        }
        if let Some(n) = obj.get("max_steps").and_then(valid_steps) {
            out["max_steps"] = n;
        }
        if let Some(n) = obj.get("swarm_msg_port").and_then(valid_port) {
            out["swarm_msg_port"] = n;
        }
        if let Some(n) = obj.get("updated_ms").and_then(Value::as_u64) {
            out["updated_ms"] = json!(n);
        }
    }
    if migrate {
        out["updated_ms"] = json!(now_ms());
        let _ = write_json(&automation_path(layout), &out);
    }
    out
}

pub fn validate_automation_patch(patch: &Value) -> ccb_archive::Result<Value> {
    let Some(obj) = patch.as_object() else {
        return Err("自动化设置必须是 JSON 对象".into());
    };
    let mut out = Map::new();
    for (key, value) in obj {
        match key.as_str() {
            "auto_handoff_btfly" => {
                let b = value.as_bool().ok_or("auto_handoff_btfly 必须是布尔值")?;
                out.insert(key.clone(), json!(b));
            }
            "paused" => {
                let b = value.as_bool().ok_or("paused 必须是布尔值")?;
                out.insert(key.clone(), json!(b));
            }
            "tick_seconds" => {
                let n = valid_tick(value).ok_or("tick_seconds 必须是 5–900 的整数")?;
                out.insert(key.clone(), n);
            }
            "max_steps" => {
                let n = valid_steps(value).ok_or("max_steps 必须是 2–12 的整数")?;
                out.insert(key.clone(), n);
            }
            "swarm_msg_port" => {
                let n = valid_port(value).ok_or("swarm_msg_port 必须是 1–65535 的整数")?;
                out.insert(key.clone(), n);
            }
            "schema" | "updated_ms" | "defaults_version" => {
                return Err(format!("不允许修改字段：{key}").into());
            }
            other => return Err(format!("未知自动化字段：{other}").into()),
        }
    }
    Ok(Value::Object(out))
}

pub fn merge_automation(layout: &Layout, patch: &Value) -> ccb_archive::Result<Value> {
    let clean = validate_automation_patch(patch)?;
    let mut base = read_automation(layout);
    if let (Some(dst), Some(src)) = (base.as_object_mut(), clean.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    base["schema"] = json!(AUTO_SCHEMA);
    base["updated_ms"] = json!(now_ms());
    write_json(&automation_path(layout), &base)?;
    Ok(base)
}

pub fn write_automation(layout: &Layout, value: &Value) -> ccb_archive::Result<()> {
    write_json(&automation_path(layout), value)
}

pub fn read_policy(layout: &Layout) -> Value {
    let mut allow: Vec<String> = vec![];
    let mut updated_ms = 0u64;
    if let Some(v) = read_json(&policy_path(layout))
        && let Some(obj) = v.as_object()
    {
        if let Some(list) = obj.get("allow").and_then(Value::as_array) {
            for item in list {
                if let Some(s) = item.as_str()
                    && !allow.iter().any(|x| x == s)
                {
                    allow.push(s.to_string());
                }
            }
        }
        if let Some(n) = obj.get("updated_ms").and_then(Value::as_u64) {
            updated_ms = n;
        }
    }
    json!({"schema": POLICY_SCHEMA, "allow": allow, "updated_ms": updated_ms})
}

pub fn write_policy(layout: &Layout, allow: Vec<String>) -> ccb_archive::Result<Value> {
    let mut list: Vec<String> = vec![];
    for name in allow {
        if !list.iter().any(|x| x == &name) {
            list.push(name);
        }
    }
    list.sort();
    let value = json!({"schema": POLICY_SCHEMA, "allow": list, "updated_ms": now_ms()});
    write_json(&policy_path(layout), &value)?;
    Ok(value)
}

pub fn policy_allows(layout: &Layout, tool: &str) -> bool {
    read_policy(layout)["allow"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|v| v.as_str() == Some(tool)))
}

fn state_default() -> Value {
    json!({"schema": STATE_SCHEMA, "btfly": {}, "last_auto_tick_ms": 0})
}

pub fn read_state(layout: &Layout) -> Value {
    let mut out = state_default();
    if let Some(v) = read_json(&state_path(layout))
        && let Some(obj) = v.as_object()
    {
        if let Some(n) = obj.get("last_auto_tick_ms").and_then(Value::as_u64) {
            out["last_auto_tick_ms"] = json!(n);
        }
        if let Some(btfly) = obj.get("btfly").and_then(Value::as_object) {
            out["btfly"] = Value::Object(btfly.clone());
        }
        if let Some(last) = obj.get("last_auto_result")
            && last.is_object()
        {
            out["last_auto_result"] = last.clone();
        }
    }
    out
}

pub fn write_state(layout: &Layout, state: &Value) -> ccb_archive::Result<()> {
    let mut out = state.clone();
    out["schema"] = json!(STATE_SCHEMA);
    write_json(&state_path(layout), &out)
}
