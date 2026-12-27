//! Batch 32（31 号文档批次 0）：按赛事平台绑定、连通性门禁、自动血位与近实时状态同步。
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const BINDINGS_SCHEMA: &str = "ccb-platform-bindings/1";
const DEFAULT_SYNC_MS: u64 = 2000;
const DEFAULT_INACTIVE_SYNC_MS: u64 = 10_000;
const DETAIL_TIMEOUT_MS: u32 = 5000;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Binding {
    #[serde(default)]
    contest: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    kind_mode: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    contest_url: String,
    #[serde(default)]
    contest_key: String,
    #[serde(default)]
    auto_sync: bool,
    #[serde(default = "default_sync_ms")]
    sync_interval_ms: u64,
    #[serde(default)]
    swarm_direct: bool,
    #[serde(default)]
    updated_ms: u64,
    #[serde(default)]
    last_sync_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    health: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_run: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auto_ingest: Option<Value>,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    pause_reason: String,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    blood_capability: String,
}

fn default_sync_ms() -> u64 {
    DEFAULT_SYNC_MS
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            contest: String::new(),
            kind: String::new(),
            kind_mode: String::new(),
            base_url: String::new(),
            contest_url: String::new(),
            contest_key: String::new(),
            auto_sync: false,
            sync_interval_ms: DEFAULT_SYNC_MS,
            swarm_direct: false,
            updated_ms: 0,
            last_sync_ms: 0,
            last_error: None,
            gate: None,
            health: None,
            last_run: None,
            auto_ingest: None,
            paused: false,
            pause_reason: String::new(),
            revision: 0,
            blood_capability: String::new(),
        }
    }
}

fn unchecked_gate() -> Value {
    json!({
        "status": "unchecked",
        "ok": false,
        "checked_ms": 0,
        "elapsed_ms": 0,
        "checks": [],
        "missing": ["尚未完成连通性自检"],
        "error_kind": "unchecked",
        "message": "尚未完成连通性自检"
    })
}

fn gate_of(b: &Binding) -> Value {
    match b.gate.as_ref().filter(|v| v.is_object()) {
        Some(v) => v.clone(),
        None => unchecked_gate(),
    }
}

fn health_of(b: &Binding) -> Value {
    let mut v = b
        .health
        .clone()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    for (k, d) in [
        ("last_ok_ms", 0u64),
        ("last_attempt_ms", 0u64),
        ("retry_after_ms", 0u64),
        ("next_attempt_ms", 0u64),
        ("consecutive_failures", 0u64),
    ] {
        if v.get(k).and_then(Value::as_u64).is_none() {
            v[k] = json!(d);
        }
    }
    if !v.get("last_error").is_some_and(Value::is_string) {
        v["last_error"] = Value::Null;
    }
    if !v.get("error_kind").is_some_and(Value::is_string) {
        v["error_kind"] = Value::Null;
    }
    v
}

/// 汇总本场绑定可证实的事实：最近同步是否成功、最后成功时间、最后失败时间、是否陈旧。
/// 成功只来自真实同步/刷新成功或自检通过，配置保存本身不算成功。
fn sync_facts_of(b: &Binding, gate: &Value, health: &Value, now: u64) -> Value {
    let last_attempt_ms = health
        .get("last_attempt_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let last_failure_ms = health
        .get("last_failure_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let stored_success = health
        .get("last_success_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let last_ok_ms = health
        .get("last_ok_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let legacy_success = if b.last_sync_ms > 0 && b.last_error.is_none() {
        b.last_sync_ms
    } else {
        0
    };
    let last_success_ms = stored_success.max(last_ok_ms).max(legacy_success);
    let gate_verified_ms = if gate.get("status").and_then(Value::as_str) == Some("ok") {
        gate.get("checked_ms").and_then(Value::as_u64).unwrap_or(0)
    } else {
        0
    };
    let last_sync_ok = match health.get("last_attempt_ok").and_then(Value::as_bool) {
        Some(ok) => Some(ok),
        None => match health.get("last_sync_ok").and_then(Value::as_bool) {
            Some(ok) => Some(ok),
            None if b.last_error.is_some() => Some(false),
            None if last_success_ms > 0 || b.last_sync_ms > 0 => Some(b.last_error.is_none()),
            None => None,
        },
    };
    super::sync_trust_facts(
        now,
        last_sync_ok,
        last_success_ms,
        last_success_ms.max(gate_verified_ms),
        last_attempt_ms,
        last_failure_ms,
    )
}

fn binding_dir(layout: &Layout) -> PathBuf {
    platform_dir(layout)
}

fn bindings_path(layout: &Layout) -> PathBuf {
    binding_dir(layout).join("bindings.json")
}

fn parse_bindings(value: &Value) -> BTreeMap<String, Binding> {
    if value.get("schema").and_then(Value::as_str) != Some(BINDINGS_SCHEMA) {
        return BTreeMap::new();
    }
    value
        .get("bindings")
        .cloned()
        .and_then(|v| serde_json::from_value::<BTreeMap<String, Binding>>(v).ok())
        .unwrap_or_default()
}

type BindingsCache = HashMap<PathBuf, (Option<SystemTime>, u64, BTreeMap<String, Binding>)>;

fn bindings_cache() -> &'static Mutex<BindingsCache> {
    static CACHE: OnceLock<Mutex<BindingsCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
pub(super) fn clear_bindings_cache() {
    if let Ok(mut cache) = bindings_cache().lock() {
        cache.clear();
    }
}

fn bindings_stamp(path: &Path) -> (Option<SystemTime>, u64) {
    match fs::metadata(path) {
        Ok(meta) => (meta.modified().ok(), meta.len()),
        Err(_) => (None, 0),
    }
}

fn load_bindings(layout: &Layout) -> BTreeMap<String, Binding> {
    let path = bindings_path(layout);
    let stamp = bindings_stamp(&path);
    if let Ok(cache) = bindings_cache().lock()
        && let Some((mtime, len, value)) = cache.get(&path)
        && *mtime == stamp.0
        && *len == stamp.1
    {
        return value.clone();
    }
    let value = match store::read_json(&path) {
        Some(v) => parse_bindings(&v),
        None => BTreeMap::new(),
    };
    if let Ok(mut cache) = bindings_cache().lock() {
        cache.insert(path, (stamp.0, stamp.1, value.clone()));
    }
    value
}

fn save_bindings(layout: &Layout, bindings: &BTreeMap<String, Binding>) -> ccb_archive::Result<()> {
    let value = json!({"schema": BINDINGS_SCHEMA, "bindings": bindings});
    let path = bindings_path(layout);
    store::write_json(&path, &value)?;
    let stamp = bindings_stamp(&path);
    if let Ok(mut cache) = bindings_cache().lock() {
        cache.insert(path, (stamp.0, stamp.1, bindings.clone()));
    }
    Ok(())
}

struct ShortLock {
    path: PathBuf,
}

impl ShortLock {
    fn acquire(dir: &Path, name: &str) -> Result<ShortLock, String> {
        let _ = fs::create_dir_all(dir);
        let path = dir.join(name);
        for _ in 0..60 {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(ShortLock { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|d| d.as_secs() > 20);
                    if stale {
                        let _ = fs::remove_dir_all(&path);
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => return Err(format!("无法锁定平台配置：{e}")),
            }
        }
        Err("平台配置正被其他操作占用，请稍后重试".into())
    }
}

impl Drop for ShortLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.path);
    }
}

fn mutate_binding<F>(layout: &Layout, contest: &str, f: F) -> ccb_archive::Result<Option<Binding>>
where
    F: FnOnce(&mut BTreeMap<String, Binding>) -> bool,
{
    let _lock = ShortLock::acquire(&binding_dir(layout), "bindings.lock")?;
    let mut bindings = load_bindings(layout);
    if !f(&mut bindings) {
        return Ok(None);
    }
    save_bindings(layout, &bindings)?;
    Ok(bindings.get(contest).cloned())
}

// ---------------------------------------------------------------------------
// 凭据与格式校验（绝不回显明文）
// ---------------------------------------------------------------------------

fn binding_token_path(secret_dir: &Path, contest: &str, kind: &str) -> PathBuf {
    secret_dir
        .join("platform-bindings")
        .join(format!("{contest}-{kind}.bin"))
}

fn save_binding_secret(
    secret_dir: &Path,
    contest: &str,
    kind: &str,
    token: &str,
) -> Result<(), String> {
    let dir = secret_dir.join("platform-bindings");
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建平台凭据目录：{e}"))?;
    let blob = ccb_win_platform::protect(token.as_bytes())
        .map_err(|e| format!("平台凭据加密失败：{e}"))?;
    let path = binding_token_path(secret_dir, contest, kind);
    let tmp = dir.join(format!(
        "{contest}-{kind}.bin.tmp-{}-{}",
        std::process::id(),
        store::random_hex()
    ));
    fs::write(&tmp, &blob).map_err(|e| format!("无法写入平台凭据临时文件：{e}"))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法保存平台凭据：{e}"));
    }
    Ok(())
}

fn clear_binding_secret(secret_dir: &Path, contest: &str, kind: &str) -> Result<bool, String> {
    match fs::remove_file(binding_token_path(secret_dir, contest, kind)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法删除平台凭据：{e}")),
    }
}

fn load_binding_secret(secret_dir: &Path, contest: &str, kind: &str) -> Result<String, String> {
    let path = binding_token_path(secret_dir, contest, kind);
    if !path.is_file() {
        return Err("尚未保存平台凭据".into());
    }
    let blob = fs::read(&path).map_err(|_| "无法读取平台凭据文件".to_string())?;
    let plain = ccb_win_platform::unprotect(&blob)
        .map_err(|e| format!("平台凭据无法解密（请重新保存）：{e}"))?;
    let token = String::from_utf8(plain).map_err(|_| "平台凭据编码无效".to_string())?;
    if kind == "chunqiu" {
        check_chunqiu_token(&token)?;
    } else {
        check_token(&token)?;
    }
    Ok(token)
}

fn binding_has_token(secret_dir: &Path, contest: &str, kind: &str, cfg: &Config) -> bool {
    if binding_token_path(secret_dir, contest, kind).is_file() {
        return true;
    }
    kind == "ctfd" && cfg.kind == "ctfd" && has_token(secret_dir)
}

fn load_binding_token(
    secret_dir: &Path,
    contest: &str,
    kind: &str,
    cfg: &Config,
) -> Result<String, String> {
    if binding_token_path(secret_dir, contest, kind).is_file() {
        return load_binding_secret(secret_dir, contest, kind);
    }
    if kind == "ctfd" && cfg.kind == "ctfd" && has_token(secret_dir) {
        return load_token(secret_dir);
    }
    Err("尚未保存平台令牌/凭据，请先配置".into())
}

pub(super) fn clear_binding_token(secret_dir: &Path, contest: &str) {
    let _ = clear_binding_secret(secret_dir, contest, "ctfd");
    let _ = clear_binding_secret(secret_dir, contest, "chunqiu");
}

fn valid_contest_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 200
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'='))
}

fn canonical_chunqiu_url(k: &str) -> String {
    format!("https://match.ichunqiu.com/index?k={k}")
}

fn parse_chunqiu_link(raw_url: &str, raw_key: &str) -> Result<(String, String), String> {
    let key_in = raw_key.trim();
    if !key_in.is_empty() {
        if !valid_contest_key(key_in) {
            return Err("春秋比赛链接 k 格式无效（1–200 位字母数字或 - _ . ~ =）".into());
        }
        let url = if raw_url.trim().is_empty() {
            canonical_chunqiu_url(key_in)
        } else {
            let (canonical, _) = parse_chunqiu_link(raw_url, "")?;
            canonical
        };
        return Ok((url, key_in.to_string()));
    }
    let s = raw_url.trim();
    if s.is_empty() {
        return Err(
            "请填写春秋比赛链接（https://match.ichunqiu.com/index?k=...）或比赛链接 k".into(),
        );
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        let Some(rest) = s.strip_prefix("https://") else {
            return Err("春秋比赛链接必须使用 https://match.ichunqiu.com/...".into());
        };
        let authority = rest.split('/').next().unwrap_or_default();
        if !authority.eq_ignore_ascii_case("match.ichunqiu.com") {
            return Err("春秋比赛链接必须来自 match.ichunqiu.com".into());
        }
        let without_fragment = rest.split('#').next().unwrap_or(rest);
        let query = without_fragment
            .split_once('?')
            .map(|(_, q)| q)
            .unwrap_or("");
        let mut found: Option<&str> = None;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "k"
                && !v.is_empty()
            {
                found = Some(v);
                break;
            }
        }
        let Some(k) = found else {
            return Err("春秋比赛链接缺少 k 参数（应为 index?k=...）".into());
        };
        if !valid_contest_key(k) {
            return Err("春秋比赛链接 k 参数格式无效".into());
        }
        return Ok((canonical_chunqiu_url(k), k.to_string()));
    }
    if valid_contest_key(s) {
        return Ok((canonical_chunqiu_url(s), s.to_string()));
    }
    Err("春秋比赛链接需为 https://match.ichunqiu.com/index?k=... 或直接填 k".into())
}

fn check_chunqiu_token(token: &str) -> Result<(), String> {
    if !token.starts_with("login:match_") {
        return Err("春秋登录凭据必须以 login:match_ 开头（支持粘贴整段 JSON）".into());
    }
    if token.len() < 16
        || token.len() > 4096
        || token.trim() != token
        || token.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("春秋登录凭据格式无效（需为 login:match_ 开头的非空白字符串）".into());
    }
    Ok(())
}

fn find_chunqiu_token_in(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if s.starts_with("login:match_") => Some(s.clone()),
        Value::Array(rows) => rows.iter().find_map(find_chunqiu_token_in),
        Value::Object(map) => {
            if let Some(v) = map.get("token")
                && let Some(s) = v.as_str()
                && s.starts_with("login:match_")
            {
                return Some(s.to_string());
            }
            map.values().find_map(find_chunqiu_token_in)
        }
        _ => None,
    }
}

fn normalize_chunqiu_token(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("春秋登录凭据不能为空".into());
    }
    let token = if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let parsed: Value = serde_json::from_str(trimmed).map_err(|_| {
            "春秋登录凭据 JSON 解析失败（需包含 login:match_ 开头的 token）".to_string()
        })?;
        find_chunqiu_token_in(&parsed)
            .ok_or_else(|| "春秋登录凭据 JSON 中未找到 login:match_ 开头的 token".to_string())?
    } else {
        trimmed.to_string()
    };
    check_chunqiu_token(&token)?;
    Ok(token)
}

fn host_of_url(url: &str) -> String {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(authority)
        .to_ascii_lowercase()
}

fn looks_chunqiu(payload: &Value, base_url: &str) -> bool {
    let explicit = payload
        .get("contest_url")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        || payload
            .get("contest_key")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
    explicit || host_of_url(base_url) == "match.ichunqiu.com"
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ctfd" => "CTFd",
        "chunqiu" => "春秋",
        _ => "未配置",
    }
}

fn token_state_of(b: &Binding, has: bool) -> &'static str {
    if !has {
        return "missing";
    }
    let g = gate_of(b);
    if g.get("status").and_then(Value::as_str) == Some("failed")
        && g.get("error_kind").and_then(Value::as_str) == Some("auth_expired")
    {
        "expired"
    } else {
        "saved"
    }
}

fn config_view_binding(b: &Binding, secret_dir: &Path, layout: &Layout) -> Value {
    let cfg = load_config(layout);
    let kind = if b.kind.is_empty() {
        "none"
    } else {
        b.kind.as_str()
    };
    let has = binding_has_token(secret_dir, &b.contest, kind, &cfg);
    let gate = gate_of(b);
    let health = health_of(b);
    let facts = sync_facts_of(b, &gate, &health, store::now_ms());
    let direct = kind == "ctfd" && b.swarm_direct && has;
    let mut view = json!({
        "kind": kind,
        "kind_mode": b.kind_mode,
        "base_url": b.base_url,
        "contest_url": b.contest_url,
        "contest_key": b.contest_key,
        "contest": b.contest,
        "has_token": has,
        "token_saved": has,
        "token_state": token_state_of(b, has),
        "auto_sync": b.auto_sync,
        "swarm_direct": direct,
        "last_sync_ms": b.last_sync_ms,
        "last_error": b.last_error,
        "last_run": b.last_run,
        "auto_ingest": b.auto_ingest,
        "updated_ms": b.updated_ms,
        "supported": kind != "chunqiu",
        "unverified": kind == "chunqiu",
        "paused": b.paused,
        "pause_reason": b.pause_reason,
        "gate": gate,
        "health": health,
        "sync_interval_ms": b.sync_interval_ms.clamp(1000, 5000),
        "blood_capability": b.blood_capability,
        "swarm_env_path": plain_path(&swarm_env_path(layout)),
        "scope": "contest",
    });
    super::merge_sync_facts(&mut view, &facts);
    view
}

/// 旧版全局 platform.json（尚无按赛事绑定）自动迁移为当前赛事绑定。
/// 仅当旧配置的 contest 与请求赛事一致、类型 ctfd 且已有地址时才迁移；凭据仍通过旧 token 文件回退读取。
/// 迁移后 gate 保持 unchecked，由前端/用户触发一次连通性自检；旧同步历史只作为 last_success 展示并按 B2 规则判陈旧。
fn migrate_legacy_binding(
    host: &tools::Host,
    contest: &str,
) -> ccb_archive::Result<Option<Binding>> {
    if contest.is_empty() {
        return Ok(None);
    }
    let existing = load_bindings(host.layout);
    if let Some(b) = existing.get(contest) {
        return Ok(Some(b.clone()));
    }
    let cfg = load_config(host.layout);
    if cfg.kind != "ctfd" || cfg.base_url.is_empty() || cfg.contest != contest {
        return Ok(None);
    }
    let now = store::now_ms();
    let legacy_ok = cfg.last_sync_ms > 0 && cfg.last_error.is_none();
    let health = json!({
        "last_ok_ms": cfg.last_sync_ms,
        "last_attempt_ms": cfg.last_sync_ms,
        "last_attempt_ok": if cfg.last_sync_ms > 0 { Value::Bool(cfg.last_error.is_none()) } else { Value::Null },
        "last_error": cfg.last_error,
        "error_kind": Value::Null,
        "retry_after_ms": 0,
        "next_attempt_ms": 0,
        "consecutive_failures": 0,
        "last_success_ms": if legacy_ok { cfg.last_sync_ms } else { 0 },
        "last_failure_ms": if cfg.last_sync_ms > 0 && cfg.last_error.is_some() { cfg.last_sync_ms } else { 0 },
    });
    let gate = json!({
        "status": "unchecked",
        "ok": false,
        "checked_ms": 0,
        "elapsed_ms": 0,
        "checks": [],
        "missing": [],
        "error_kind": "unchecked",
        "message": "旧版平台配置已自动迁移，等待连通性自检",
        "migrated_from_legacy": true,
    });
    let binding = Binding {
        contest: contest.to_string(),
        kind: "ctfd".into(),
        kind_mode: String::new(),
        base_url: cfg.base_url.clone(),
        contest_url: String::new(),
        contest_key: String::new(),
        auto_sync: cfg.auto_sync,
        sync_interval_ms: DEFAULT_SYNC_MS,
        swarm_direct: cfg.swarm_direct,
        updated_ms: if cfg.updated_ms > 0 {
            cfg.updated_ms
        } else {
            now
        },
        last_sync_ms: cfg.last_sync_ms,
        last_error: cfg.last_error.clone(),
        gate: Some(gate),
        health: Some(health),
        last_run: cfg.last_run.clone(),
        auto_ingest: cfg.auto_ingest.clone(),
        paused: true,
        pause_reason: "旧版平台配置已自动迁移，等待连通性自检".into(),
        revision: 0,
        blood_capability: "unknown".into(),
    };
    mutate_binding(host.layout, contest, |bindings| {
        bindings.insert(contest.to_string(), binding.clone());
        true
    })
}

fn default_none_binding(contest: &str) -> Binding {
    Binding {
        contest: contest.to_string(),
        kind: "none".into(),
        sync_interval_ms: DEFAULT_SYNC_MS,
        gate: Some(unchecked_gate()),
        paused: true,
        pause_reason: "尚未绑定平台".into(),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// op: platform-info（按赛事绑定）
// ---------------------------------------------------------------------------

pub(super) fn info_for_contest(
    host: &tools::Host,
    payload: &Value,
) -> ccb_archive::Result<Option<Value>> {
    let Some(contest) = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let _ = migrate_legacy_binding(host, contest)?;
    let bindings = load_bindings(host.layout);
    let Some(binding) = bindings.get(contest) else {
        let cfg = load_config(host.layout);
        // 旧全局配置仅在其 contest 与本次赛事一致时兼容；新赛事未绑定必须显示未配置，不得串用别的赛事。
        if !cfg.kind.is_empty() && cfg.contest == contest {
            return Ok(None);
        }
        let none = default_none_binding(contest);
        let view = config_view_binding(&none, host.secret_dir, host.layout);
        let facts = view.get("sync_facts").cloned().unwrap_or(Value::Null);
        return Ok(Some(json!({
            "ok": true,
            "config": view,
            "sync_facts": facts,
            "last_run": Value::Null,
            "tasks": [],
            "counts": {"challenges": 0, "solved": 0, "files": 0, "bytes": 0},
            "task_count": 0,
            "scope": "contest",
        })));
    };
    let state = load_state(host.layout, contest);
    let mut tasks = Vec::new();
    let mut challenges = 0u64;
    let mut solved = 0u64;
    let mut files = 0u64;
    let mut bytes = 0u64;
    for task in state_tasks_sorted(&state) {
        challenges += 1;
        if task.solved {
            solved += 1;
        }
        files += task.files.len() as u64;
        bytes += task.files.iter().map(|f| f.bytes).sum::<u64>();
        tasks.push(task_summary(task));
    }
    let view = config_view_binding(binding, host.secret_dir, host.layout);
    let facts = view.get("sync_facts").cloned().unwrap_or(Value::Null);
    Ok(Some(json!({
        "ok": true,
        "config": view,
        "sync_facts": facts,
        "last_run": binding.last_run.clone().unwrap_or(Value::Null),
        "tasks": tasks,
        "task_count": state.tasks.len(),
        "counts": {
            "challenges": challenges,
            "solved": solved,
            "files": files,
            "bytes": bytes,
        },
    })))
}

// ---------------------------------------------------------------------------
// op: platform-save（按赛事）
// ---------------------------------------------------------------------------

pub(super) fn save_binding(
    host: &tools::Host,
    payload: &Value,
) -> ccb_archive::Result<Option<Value>> {
    let Some(contest) = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    if !valid_id(&contest) {
        return Err("赛事编号需为小写英文、数字、短横线或下划线（≤48 字符）".into());
    }
    let existing = load_bindings(host.layout)
        .get(&contest)
        .cloned()
        .unwrap_or_default();
    let kind_req = payload
        .get("kind")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if existing.kind.is_empty() {
                "ctfd".into()
            } else {
                existing.kind.clone()
            }
        });
    if !matches!(kind_req.as_str(), "ctfd" | "chunqiu" | "auto" | "none") {
        return Err("kind 只支持 ctfd、chunqiu、auto 或 none".into());
    }
    if kind_req == "none" {
        let _lock = ShortLock::acquire(&binding_dir(host.layout), "bindings.lock")?;
        let mut bindings = load_bindings(host.layout);
        bindings.remove(&contest);
        save_bindings(host.layout, &bindings)?;
        let _ = clear_binding_secret(host.secret_dir, &contest, "ctfd");
        let _ = clear_binding_secret(host.secret_dir, &contest, "chunqiu");
        let b = default_none_binding(&contest);
        let view = config_view_binding(&b, host.secret_dir, host.layout);
        return Ok(Some(json!({
            "ok": true, "saved": true, "supported": true, "unverified": false,
            "contest": contest, "config": view, "token_saved": false,
            "swarm_env_updated": false, "check_required": true, "gate": view["gate"],
        })));
    }
    let base_in = payload
        .get("base_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let contest_url_in = payload
        .get("contest_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let contest_key_in = payload
        .get("contest_key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let (kind, kind_mode) = if kind_req == "auto" {
        let detected = if looks_chunqiu(payload, &base_in) {
            "chunqiu"
        } else {
            "ctfd"
        };
        (detected.to_string(), "auto".to_string())
    } else {
        (kind_req.clone(), String::new())
    };
    let base_url: String;
    let mut contest_url = String::new();
    let mut contest_key = String::new();
    if kind == "ctfd" {
        let raw = if !base_in.is_empty() {
            base_in.as_str()
        } else {
            existing.base_url.as_str()
        };
        if raw.is_empty() {
            return Err("缺少必填参数：base_url".into());
        }
        base_url = validate_base_url(raw)?;
    } else if kind == "chunqiu" {
        let raw_url = if !contest_url_in.is_empty() {
            contest_url_in
        } else if !base_in.is_empty() {
            base_in
        } else {
            existing.contest_url.clone()
        };
        let raw_key = if !contest_key_in.is_empty() {
            contest_key_in
        } else if raw_url.is_empty() && !existing.contest_key.is_empty() {
            existing.contest_key.clone()
        } else {
            String::new()
        };
        let (url, k) = parse_chunqiu_link(&raw_url, &raw_key)?;
        base_url = url.clone();
        contest_url = url;
        contest_key = k;
    } else {
        return Err("不支持的平台类型".into());
    }
    let clear_token_req = payload.get("clear_token").and_then(Value::as_bool) == Some(true);
    let token_raw = payload
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if clear_token_req && !token_raw.is_empty() {
        return Err("不能同时清除并保存凭据".into());
    }
    let new_token: Option<String> = if !token_raw.is_empty() {
        if kind == "chunqiu" {
            Some(normalize_chunqiu_token(&token_raw)?)
        } else {
            check_token(&token_raw)?;
            Some(token_raw.clone())
        }
    } else {
        None
    };
    let auto_sync = match payload.get("auto_sync") {
        Some(Value::Bool(v)) => *v,
        None | Some(Value::Null) => existing.auto_sync,
        Some(_) => return Err("auto_sync 必须是布尔值".into()),
    };
    let sync_interval_ms = match payload.get("sync_interval_ms") {
        Some(Value::Number(n)) => n
            .as_u64()
            .map(|v| v.clamp(1000, 5000))
            .ok_or("sync_interval_ms 必须是 1000–5000 的整数")?,
        None | Some(Value::Null) => existing.sync_interval_ms.clamp(1000, 5000),
        Some(_) => return Err("sync_interval_ms 必须是 1000–5000 的整数".into()),
    };
    let apply_swarm = match payload.get("apply_swarm") {
        Some(Value::Bool(v)) => *v,
        None | Some(Value::Null) => true,
        Some(_) => return Err("apply_swarm 必须是布尔值".into()),
    };
    // 写凭据（先写密文，再写配置；不打印任何凭据内容）
    if clear_token_req {
        let _ = clear_binding_secret(host.secret_dir, &contest, &kind);
        if kind == "ctfd" {
            let _ = clear_token_file(host.secret_dir);
        }
    }
    if let Some(tok) = &new_token {
        save_binding_secret(host.secret_dir, &contest, &kind, tok)?;
        if kind == "ctfd" {
            save_token(host.secret_dir, tok)?;
        }
    }
    let now = store::now_ms();
    let target_changed = existing.kind != kind
        || existing.base_url != base_url
        || existing.contest_url != contest_url
        || existing.contest_key != contest_key;
    let existing_health = health_of(&existing);
    let kept_last_ok = if target_changed {
        0
    } else {
        existing_health
            .get("last_ok_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let kept_success = if target_changed {
        0
    } else {
        existing_health
            .get("last_success_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let kept_sync_ok = if target_changed {
        Value::Null
    } else {
        existing_health
            .get("last_sync_ok")
            .cloned()
            .unwrap_or(Value::Null)
    };
    let kept_failure_ms = if target_changed {
        0
    } else {
        existing_health
            .get("last_failure_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let mut binding = Binding {
        contest: contest.clone(),
        kind: kind.clone(),
        kind_mode: kind_mode.clone(),
        base_url: base_url.clone(),
        contest_url: contest_url.clone(),
        contest_key: contest_key.clone(),
        auto_sync,
        sync_interval_ms,
        swarm_direct: kind == "ctfd" && apply_swarm,
        updated_ms: now,
        last_sync_ms: if target_changed {
            0
        } else {
            existing.last_sync_ms
        },
        last_error: None,
        gate: Some(unchecked_gate()),
        health: Some(existing_health.clone()),
        last_run: if target_changed {
            None
        } else {
            existing.last_run.clone()
        },
        auto_ingest: if target_changed {
            None
        } else {
            existing.auto_ingest.clone()
        },
        paused: true,
        pause_reason: "已保存配置，尚未完成连通性自检".into(),
        revision: existing.revision.saturating_add(1),
        blood_capability: existing.blood_capability.clone(),
    };
    // 保存成功只表示配置已写入；旧同步成功时间在未换目标时保留为历史事实，
    // 但自检重置、last_attempt_ok 置空，旧时间不会单独把状态刷成绿色。
    binding.health = Some(json!({
        "last_ok_ms": kept_last_ok,
        "last_success_ms": kept_success,
        "last_sync_ok": kept_sync_ok,
        "last_attempt_ms": 0,
        "last_attempt_ok": Value::Null,
        "last_failure_ms": kept_failure_ms,
        "last_error": null,
        "error_kind": null,
        "retry_after_ms": 0,
        "next_attempt_ms": 0,
        "consecutive_failures": 0,
    }));
    mutate_binding(host.layout, &contest, |bindings| {
        bindings.insert(contest.clone(), binding.clone());
        true
    })?;
    // 旧全局配置镜像：保持旧同步/蜂群直读/自动化测试的兼容入口。
    let mut cfg = load_config(host.layout);
    let mirror_base = if kind == "chunqiu" {
        "https://match.ichunqiu.com".to_string()
    } else {
        base_url.clone()
    };
    let mirror_target_changed =
        cfg.kind != kind || cfg.base_url != mirror_base || cfg.contest != contest;
    if mirror_target_changed {
        super::reset_legacy_sync_history(&mut cfg);
    }
    cfg.kind = kind.clone();
    cfg.base_url = mirror_base;
    cfg.contest = contest.clone();
    cfg.auto_sync = auto_sync;
    cfg.swarm_direct = binding.swarm_direct;
    cfg.last_error = None;
    cfg.updated_ms = now;
    let mut warnings: Vec<String> = Vec::new();
    // 绑定已落盘；旧镜像/蜂群 .env 属于后续兼容步骤，失败只报告，不反悔“已保存”。
    let legacy_config_error = write_config(host.layout, &cfg).err().map(|e| e.to_string());
    if let Some(error) = legacy_config_error.as_ref() {
        warnings.push(format!(
            "本场绑定已保存，但旧全局平台镜像配置写入失败：{error}"
        ));
    }
    // 春秋凭据不写旧 CTFd token 文件；清除时也只清绑定自己的。
    let has = binding_has_token(host.secret_dir, &contest, &kind, &cfg);
    let mut swarm_updated = false;
    let mut swarm_note: Option<String> = None;
    let mut swarm_error: Option<String> = None;
    if kind == "ctfd" {
        if apply_swarm {
            match load_binding_token(host.secret_dir, &contest, "ctfd", &cfg) {
                Ok(token) => match apply_swarm_env(host.layout, &base_url, &token) {
                    Ok(changed) => {
                        swarm_updated = changed;
                        if !changed {
                            swarm_note = Some(
                                "尚未写入蜂群 .env（未找到可写的蜂群安装目录或尚无凭据）".into(),
                            );
                        }
                    }
                    Err(error) => {
                        let note = format!("平台配置已保存，但写入蜂群 .env 失败：{error}");
                        swarm_note = Some(note.clone());
                        swarm_error = Some(error);
                        warnings.push(note);
                    }
                },
                Err(_) => swarm_note = Some("尚未保存凭据，未写入蜂群 .env".into()),
            }
        }
    } else {
        swarm_note = Some(
            "春秋适配尚未实机验证，仅保存本场绑定与加密凭据；不写入蜂群直读、不发起真实同步".into(),
        );
    }
    if let Some(note) = swarm_note.as_ref()
        && swarm_error.is_none()
    {
        warnings.push(note.clone());
    }
    let view = config_view_binding(&binding, host.secret_dir, host.layout);
    Ok(Some(json!({
        "ok": true,
        "saved": true,
        "config_saved": true,
        "supported": kind != "chunqiu",
        "unverified": kind == "chunqiu",
        "message": if kind == "chunqiu" { Some("春秋适配待实机验证，暂不可用：已保存绑定与凭据，尚未发起真实同步") } else { None },
        "contest": contest,
        "config": view,
        "token_saved": has,
        "swarm_env_updated": swarm_updated,
        "swarm_env_error": swarm_error,
        "swarm_env_path": plain_path(&swarm_env_path(host.layout)),
        "swarm_env_note": swarm_note,
        "legacy_config_synced": legacy_config_error.is_none(),
        "legacy_config_error": legacy_config_error,
        "warnings": warnings,
        "check_required": true,
        "gate": view["gate"],
    })))
}

// ---------------------------------------------------------------------------
// 连通性自检
// ---------------------------------------------------------------------------

fn error_kind_from_status(status: u16) -> &'static str {
    match status {
        401 => "auth_expired",
        403 => "forbidden",
        404 => "not_found",
        429 => "rate_limited",
        500..=599 => "server_error",
        _ => "bad_response",
    }
}

fn classify_message(msg: &str) -> (String, u64) {
    let retry_after = msg
        .split("RETRY_AFTER_MS=")
        .nth(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    if let Some(pos) = msg.find("HTTP ") {
        let digits: String = msg[pos + 5..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(status) = digits.parse::<u16>() {
            let kind = match status {
                401 | 403 => "auth_expired",
                _ => error_kind_from_status(status),
            };
            return (kind.to_string(), retry_after);
        }
    }
    if msg.contains("无法连接") || msg.contains("超时") {
        ("unreachable".to_string(), 0)
    } else if msg.contains("不是 JSON") || msg.contains("缺少") {
        ("bad_response".to_string(), 0)
    } else {
        ("error".to_string(), 0)
    }
}

fn http_json(
    method: &str,
    base: &str,
    path: &str,
    token: &str,
    body: Option<&[u8]>,
    timeout_ms: u32,
) -> Result<(u16, Value), String> {
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let reply = ccb_win_platform::http(method, &url, &headers, body, timeout_ms)
        .map_err(|e| redact(&format!("无法连接平台：{e}"), token))?;
    let value = if reply.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&reply.body).unwrap_or(Value::Null)
    };
    Ok((reply.status, value))
}

fn check_row(
    id: &str,
    label: &str,
    ok: bool,
    required: bool,
    detail: &str,
    error_kind: &str,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "ok": ok,
        "required": required,
        "detail": store::truncate_chars(detail, 240),
        "error_kind": error_kind,
    })
}

#[derive(Clone, Default)]
struct Viewer {
    team_id: Option<String>,
    team_name: Option<String>,
    user_id: Option<String>,
    user_name: Option<String>,
}

impl Viewer {
    fn key(&self) -> Option<String> {
        if let Some(id) = &self.team_id {
            return Some(format!("team:{id}"));
        }
        if let Some(id) = &self.user_id {
            return Some(format!("user:{id}"));
        }
        None
    }
    fn display(&self) -> String {
        self.team_name
            .clone()
            .or_else(|| self.user_name.clone())
            .unwrap_or_else(|| "当前账号".into())
    }
}

fn value_id_text(value: &Value, key: &str) -> Option<String> {
    let v = value.get(key)?;
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(obj) => value_id_text(&Value::Object(obj.clone()), "id"),
        _ => None,
    }
}

fn fetch_viewer(base: &str, token: &str) -> Result<Viewer, (String, String)> {
    let (status, body) = http_json(
        "GET",
        base,
        "/api/v1/users/me",
        token,
        None,
        DETAIL_TIMEOUT_MS,
    )
    .map_err(|e| ("unreachable".to_string(), e))?;
    if status != 200 {
        let kind = match status {
            401 | 403 => "auth_expired",
            _ => error_kind_from_status(status),
        };
        return Err((
            kind.to_string(),
            format!("鉴权失败：平台返回 HTTP {status}，请检查登录凭据是否过期"),
        ));
    }
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        return Err((
            "bad_response".to_string(),
            "鉴权响应不是预期的 JSON（success!=true）".into(),
        ));
    }
    let data = body.get("data").filter(|v| v.is_object());
    let Some(data) = data else {
        return Err(("bad_response".to_string(), "鉴权响应缺少账号信息".into()));
    };
    let mut viewer = Viewer {
        team_id: value_id_text(data, "team_id")
            .or_else(|| data.get("team").and_then(|t| value_id_text(t, "id"))),
        team_name: data
            .get("team")
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string),
        user_id: value_id_text(data, "id"),
        user_name: data
            .get("name")
            .or_else(|| data.get("username"))
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    if viewer.team_id.is_none()
        && let Ok((200, team)) = http_json("GET", base, "/api/v1/teams/me", token, None, 3000)
        && team.get("success").and_then(Value::as_bool) == Some(true)
        && let Some(td) = team.get("data").filter(|v| v.is_object())
    {
        viewer.team_id = value_id_text(td, "id");
        viewer.team_name = td
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or(viewer.team_name);
    }
    if viewer.team_id.is_none() && viewer.user_id.is_none() {
        return Err((
            "bad_response".to_string(),
            "鉴权响应缺少账号/队伍 ID".into(),
        ));
    }
    Ok(viewer)
}

fn fetch_my_solves_detail(
    base: &str,
    token: &str,
    timeout_ms: u32,
) -> Result<HashSet<String>, (String, String)> {
    let (status, body) = http_json(
        "GET",
        base,
        &format!("/api/v1/users/me/solves?per_page={PAGE_SIZE}"),
        token,
        None,
        timeout_ms,
    )
    .map_err(|e| ("unreachable".to_string(), e))?;
    if status != 200 {
        let kind = match status {
            401 | 403 => "auth_expired",
            _ => error_kind_from_status(status),
        };
        return Err((
            kind.to_string(),
            format!("读取我方已解状态失败：HTTP {status}"),
        ));
    }
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        return Err((
            "bad_response".to_string(),
            "我方已解状态响应格式异常".into(),
        ));
    }
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let rows = data
        .as_array()
        .or_else(|| data.get("solves").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    let mut out = HashSet::new();
    for row in rows {
        if let Some(s) = row.as_str() {
            out.insert(s.to_string());
            continue;
        }
        if let Some(n) = row.as_u64() {
            out.insert(n.to_string());
            continue;
        }
        if let Some(cid) = row.get("challenge_id") {
            if let Some(n) = cid.as_u64() {
                out.insert(n.to_string());
            } else if let Some(s) = cid.as_str() {
                out.insert(s.to_string());
            }
        }
    }
    Ok(out)
}

fn parse_time_ms(value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(if n < 10_000_000_000 { n * 1000 } else { n });
    }
    let s = value.as_str()?.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let y = num(0, 4)?;
    let m = num(5, 7)?;
    let d = num(8, 10)?;
    let hh = num(11, 13)?;
    let mm = num(14, 16)?;
    let ss = num(17, 19)?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut millis = 0i64;
    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.')
        && let Some(end) = r.find(|c: char| !c.is_ascii_digit())
    {
        let frac = &r[..end];
        let f3: String = frac.chars().chain("000".chars()).take(3).collect();
        millis = f3.parse::<i64>().unwrap_or(0);
        rest = &r[end..];
    } else if let Some(r) = rest.strip_prefix('.') {
        let f3: String = r.chars().chain("000".chars()).take(3).collect();
        millis = f3.parse::<i64>().unwrap_or(0);
        rest = "";
    }
    let mut offset_min = 0i64;
    if let Some(tz) = rest
        .trim()
        .strip_prefix('+')
        .or_else(|| rest.trim().strip_prefix('-'))
    {
        let sign = if rest.trim().starts_with('-') {
            -1i64
        } else {
            1i64
        };
        if let Some((oh, om)) = tz.split_once(':')
            && let (Ok(oh), Ok(om)) = (oh.parse::<i64>(), om.parse::<i64>())
        {
            offset_min = sign * (oh * 60 + om);
        }
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + hh * 3600 + mm * 60 + ss - offset_min * 60;
    Some(((secs * 1000 + millis).max(0)) as u64)
}

#[derive(Clone, Debug)]
struct SolveRow {
    key: String,
    name: String,
    at_ms: Option<u64>,
    index: usize,
}

fn parse_solve_rows(value: &Value) -> Result<Vec<SolveRow>, String> {
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let rows = data
        .as_array()
        .or_else(|| data.get("solves").and_then(Value::as_array))
        .ok_or_else(|| "解出榜响应缺少列表".to_string())?;
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let team_id = value_id_text(row, "team_id")
            .or_else(|| row.get("team").and_then(|t| value_id_text(t, "id")));
        let user_id = value_id_text(row, "user_id")
            .or_else(|| value_id_text(row, "account_id"))
            .or_else(|| row.get("user").and_then(|u| value_id_text(u, "id")));
        let (key, fallback_name) = if let Some(tid) = team_id {
            (format!("team:{tid}"), format!("队伍 #{tid}"))
        } else if let Some(uid) = user_id {
            (format!("user:{uid}"), format!("选手 #{uid}"))
        } else {
            let name = row
                .get("name")
                .or_else(|| row.get("team_name"))
                .or_else(|| row.get("user_name"))
                .and_then(Value::as_str)
                .unwrap_or("未知");
            (format!("name:{name}"), name.to_string())
        };
        let name = row
            .get("team")
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .or_else(|| {
                row.get("user")
                    .and_then(|u| u.get("name"))
                    .and_then(Value::as_str)
            })
            .or_else(|| row.get("name").and_then(Value::as_str))
            .map(|s| clean_text(s, 80))
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name);
        let date = row
            .get("date")
            .or_else(|| row.get("solved_at"))
            .or_else(|| row.get("created_at"))
            .map(parse_time_ms)
            .unwrap_or(None);
        out.push(SolveRow {
            key,
            name,
            at_ms: date,
            index,
        });
    }
    out.sort_by_key(|r| (r.at_ms.unwrap_or(u64::MAX), r.index));
    let mut seen = HashSet::new();
    out.retain(|r| seen.insert(r.key.clone()));
    Ok(out)
}

#[derive(Clone, Debug)]
struct BloodErr {
    kind: &'static str,
    message: String,
}

fn fetch_solve_rows(
    base: &str,
    token: &str,
    external_id: &str,
    timeout_ms: u32,
) -> Result<Vec<SolveRow>, BloodErr> {
    let (status, body) = http_json(
        "GET",
        base,
        &format!("/api/v1/challenges/{external_id}/solves?per_page={PAGE_SIZE}"),
        token,
        None,
        timeout_ms,
    )
    .map_err(|e| BloodErr {
        kind: "unreachable",
        message: e,
    })?;
    if status != 200 {
        let kind = if status == 401 {
            "auth_expired"
        } else if status == 403 {
            "forbidden"
        } else {
            error_kind_from_status(status)
        };
        return Err(BloodErr {
            kind,
            message: format!("平台解出榜接口不可用（HTTP {status}）"),
        });
    }
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(BloodErr {
            kind: "bad_response",
            message: "平台解出榜响应格式异常".into(),
        });
    }
    parse_solve_rows(&body).map_err(|e| BloodErr {
        kind: "bad_response",
        message: e,
    })
}

fn top3_from_rows(rows: &[SolveRow]) -> Vec<Value> {
    let labels = ["first", "second", "third"];
    let zh = ["一血", "二血", "三血"];
    rows.iter()
        .take(3)
        .enumerate()
        .map(|(i, r)| {
            json!({
                "rank": labels[i],
                "label": zh[i],
                "team": r.name,
                "at_ms": r.at_ms,
            })
        })
        .collect()
}

fn make_blood(
    rows: &[SolveRow],
    viewer: &Viewer,
    our_solved: bool,
    solves_count: u64,
    checked_ms: u64,
) -> Value {
    let our_key = viewer.key();
    let our_pos = our_key
        .as_ref()
        .and_then(|key| rows.iter().position(|r| &r.key == key))
        .map(|i| (i + 1) as u64);
    let top = top3_from_rows(rows);
    let rank_name = |pos: u64| match pos {
        1 => "first",
        2 => "second",
        3 => "third",
        _ => "",
    };
    let blood = our_pos.map(rank_name).unwrap_or("");
    let (status, label, our_blood, message) = if !blood.is_empty() {
        let zh = match blood {
            "first" => "一血",
            "second" => "二血",
            _ => "三血",
        };
        (
            blood,
            zh,
            Some(blood),
            format!("本队第 {} 个解出，来自平台解出榜", our_pos.unwrap_or(0)),
        )
    } else if our_solved || our_pos.is_some() {
        let msg = match our_pos {
            Some(p) => format!("本队第 {p} 个解出，不在前 3 名，无血位"),
            None => "本队已解出，未进入前 3 名，无血位".into(),
        };
        ("solved_no_blood", "已解出 · 无血位", None, msg)
    } else {
        ("unsolved", "未解出", None, "本队尚未解出".into())
    };
    json!({
        "status": status,
        "label": label,
        "our_rank": our_pos,
        "our_blood": our_blood,
        "our_team": viewer.display(),
        "top": top,
        "solves_count": solves_count.max(rows.len() as u64),
        "checked_ms": checked_ms,
        "message": message,
        "error_kind": null,
    })
}

fn unavailable_blood(message: &str, error_kind: &str, checked_ms: u64) -> Value {
    json!({
        "status": "unavailable",
        "label": "血位不可用",
        "our_rank": null,
        "our_blood": null,
        "our_team": null,
        "top": [],
        "solves_count": 0,
        "checked_ms": checked_ms,
        "message": message,
        "error_kind": error_kind,
    })
}

fn unchecked_blood(checked_ms: u64, message: &str) -> Value {
    json!({
        "status": "unchecked",
        "label": "尚未同步",
        "our_rank": null,
        "our_blood": null,
        "our_team": null,
        "top": [],
        "solves_count": 0,
        "checked_ms": checked_ms,
        "message": message,
        "error_kind": null,
    })
}

fn chunqiu_checks(
    has_token: bool,
    token_valid: bool,
    link_ok: bool,
    link_detail: &str,
) -> Vec<Value> {
    vec![
        check_row(
            "url_reachable",
            "比赛链接/地址可达",
            link_ok,
            true,
            link_detail,
            if link_ok { "" } else { "missing_config" },
        ),
        check_row(
            "platform_recognized",
            "平台类型识别",
            false,
            true,
            "春秋适配尚未实机验证：已保留绑定与凭据，不发起真实同步；需辰辰本人登录后实测接口",
            "unverified",
        ),
        check_row(
            "credential_format",
            "登录凭据格式",
            has_token && token_valid,
            true,
            if has_token && token_valid {
                "符合 login:match_ 格式（整段 JSON 已解析）"
            } else if has_token {
                "凭据格式不符合 login:match_，请重新获取"
            } else {
                "尚未保存春秋登录凭据"
            },
            if has_token && token_valid {
                ""
            } else {
                "missing_config"
            },
        ),
        check_row(
            "auth_identity",
            "鉴权与账号/队伍身份",
            false,
            false,
            "待实机验证",
            "unverified",
        ),
        check_row(
            "challenges",
            "拉取题单",
            false,
            false,
            "待实机验证",
            "unverified",
        ),
        check_row(
            "my_solves",
            "我方已解状态",
            false,
            false,
            "待实机验证",
            "unverified",
        ),
        check_row(
            "solves_board",
            "解出榜/血位能力",
            false,
            false,
            "待实机验证",
            "unverified",
        ),
        check_row(
            "submit_permission",
            "提交权限探测",
            false,
            false,
            "待实机验证（不发送 flag）",
            "unverified",
        ),
        check_row(
            "contest_match",
            "赛事/赛季匹配",
            false,
            false,
            "待实机验证（错场校验）",
            "unverified",
        ),
    ]
}

pub(super) fn test_precheck(payload: &Value) -> Option<Value> {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let base = payload
        .get("base_url")
        .and_then(Value::as_str)
        .unwrap_or("");
    if kind == "chunqiu" || (kind == "auto" && looks_chunqiu(payload, base)) {
        return Some(json!({
            "ok": false,
            "message": "春秋适配待实机验证：保存后仅做绑定与格式自检，暂不支持连接测试或真实同步",
            "challenge_count": 0,
            "elapsed_ms": 0,
        }));
    }
    if kind == "auto" {
        return Some(json!({
            "ok": false,
            "message": "自动识别类型请先保存平台绑定，再执行连通性自检（platform-check）",
            "challenge_count": 0,
            "elapsed_ms": 0,
        }));
    }
    None
}

pub fn check(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let started = Instant::now();
    let contest = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("缺少 contest：请先选择并保存本场赛事的平台绑定")?
        .to_string();
    let _ = migrate_legacy_binding(host, &contest)?;
    let Some(binding) = load_bindings(host.layout).get(&contest).cloned() else {
        return Err("当前赛事尚未保存平台绑定，请先保存平台配置".into());
    };
    let cfg = load_config(host.layout);
    let mut checks: Vec<Value> = Vec::new();
    let mut status = "failed";
    let mut error_kind = String::new();
    let mut message = String::new();
    let mut blood_capability = "unknown".to_string();
    let mut token_state = "missing".to_string();
    if binding.kind == "chunqiu" {
        let has = binding_has_token(host.secret_dir, &contest, "chunqiu", &cfg);
        let token_valid = has
            && load_binding_secret(host.secret_dir, &contest, "chunqiu")
                .map(|t| check_chunqiu_token(&t).is_ok())
                .unwrap_or(false);
        let link_ok = !binding.contest_key.is_empty() && !binding.contest_url.is_empty();
        let link_detail = if link_ok {
            format!("已保存比赛链接 k={}（未发起网络请求）", binding.contest_key)
        } else {
            "缺少春秋比赛链接 k".to_string()
        };
        checks = chunqiu_checks(has, token_valid, link_ok, &link_detail);
        status = "unverified";
        error_kind = "unverified".into();
        message =
            "春秋适配尚未实机验证，暂不可用；已保存绑定与凭据，请辰辰本人登录后做真实接口核验"
                .into();
        token_state = if has {
            "saved".into()
        } else {
            "missing".into()
        };
    } else if binding.kind == "ctfd" {
        let base = binding.base_url.clone();
        let token = load_binding_token(host.secret_dir, &contest, "ctfd", &cfg);
        let has_token = token.is_ok();
        token_state = if has_token {
            "saved".into()
        } else {
            "missing".into()
        };
        // 1) 地址可达
        if base.is_empty() {
            checks.push(check_row(
                "url_reachable",
                "平台地址可达",
                false,
                true,
                "尚未保存 CTFd 平台地址",
                "missing_config",
            ));
        } else {
            match ccb_win_platform::http(
                "GET",
                &format!("{base}/"),
                &[("Accept", "text/html,application/json")],
                None,
                5000,
            ) {
                Ok(reply) => checks.push(check_row(
                    "url_reachable",
                    "平台地址可达",
                    true,
                    true,
                    &format!("HTTP {}", reply.status),
                    "",
                )),
                Err(e) => {
                    let msg = redact(
                        &format!("无法连接平台：{e}"),
                        token.as_deref().unwrap_or(""),
                    );
                    checks.push(check_row(
                        "url_reachable",
                        "平台地址可达",
                        false,
                        true,
                        &msg,
                        "unreachable",
                    ));
                }
            }
        }
        checks.push(check_row(
            "platform_recognized",
            "平台类型识别",
            true,
            true,
            "CTFd（按配置/链接识别）",
            "",
        ));
        if base.is_empty() || !has_token {
            let detail = if base.is_empty() {
                "缺少平台地址"
            } else {
                "尚未保存 CTFd 登录凭据"
            };
            let kind = if base.is_empty() {
                "missing_config"
            } else {
                "missing_token"
            };
            checks.push(check_row(
                "credential_format",
                "登录凭据格式",
                false,
                true,
                detail,
                kind,
            ));
            for (id, label) in [
                ("auth_identity", "鉴权与账号/队伍身份"),
                ("challenges", "拉取题单"),
                ("my_solves", "我方已解状态"),
                ("solves_board", "解出榜/血位能力"),
                ("submit_permission", "提交权限探测"),
                ("contest_match", "赛事/赛季匹配"),
            ] {
                checks.push(check_row(
                    id,
                    label,
                    false,
                    false,
                    "缺少地址或凭据，未探测",
                    kind,
                ));
            }
        } else {
            let token = token.unwrap_or_default();
            checks.push(check_row(
                "credential_format",
                "登录凭据格式",
                true,
                true,
                "已保存（格式校验通过，不回显）",
                "",
            ));
            // 鉴权/身份
            match fetch_viewer(&base, &token) {
                Ok(viewer) => checks.push(check_row(
                    "auth_identity",
                    "鉴权与账号/队伍身份",
                    true,
                    true,
                    &format!("已认证：{}", viewer.display()),
                    "",
                )),
                Err((kind, msg)) => checks.push(check_row(
                    "auth_identity",
                    "鉴权与账号/队伍身份",
                    false,
                    true,
                    &msg,
                    &kind,
                )),
            }
            // 题单
            let mut first_id: Option<String> = None;
            match fetch_challenges(&base, &token, TEST_TIMEOUT_MS) {
                Ok(items) => {
                    first_id = items
                        .iter()
                        .find_map(id_string)
                        .map(|v| normalize_external_id(&v))
                        .filter(|v| valid_external_id(v));
                    checks.push(check_row(
                        "challenges",
                        "拉取题单",
                        true,
                        true,
                        &format!("读取到 {} 道可见题目", items.len()),
                        "",
                    ));
                }
                Err(e) => {
                    let (kind, _) = classify_message(&e);
                    checks.push(check_row(
                        "challenges",
                        "拉取题单",
                        false,
                        true,
                        &redact(&e, &token),
                        &kind,
                    ));
                }
            }
            // 我方已解
            match fetch_my_solves_detail(&base, &token, TEST_TIMEOUT_MS) {
                Ok(set) => checks.push(check_row(
                    "my_solves",
                    "我方已解状态",
                    true,
                    true,
                    &format!("读取到 {} 题已解", set.len()),
                    "",
                )),
                Err((kind, msg)) => checks.push(check_row(
                    "my_solves",
                    "我方已解状态",
                    false,
                    true,
                    &msg,
                    &kind,
                )),
            }
            // 解出榜 / 血位能力（可选）
            if let Some(ext) = first_id {
                match fetch_solve_rows(&base, &token, &ext, DETAIL_TIMEOUT_MS) {
                    Ok(rows) => {
                        blood_capability = "ok".into();
                        checks.push(check_row(
                            "solves_board",
                            "解出榜/血位能力",
                            true,
                            false,
                            &format!(
                                "可读取解出队伍（示例题 #{ext} 有 {} 条解出记录）",
                                rows.len()
                            ),
                            "",
                        ));
                    }
                    Err(e) => {
                        blood_capability = "unavailable".into();
                        if e.kind == "auth_expired" {
                            token_state = "expired".into();
                        }
                        checks.push(check_row(
                            "solves_board",
                            "解出榜/血位能力",
                            false,
                            false,
                            &format!("{}；自动血位将显示为不可用", e.message),
                            e.kind,
                        ));
                    }
                }
            } else {
                checks.push(check_row(
                    "solves_board",
                    "解出榜/血位能力",
                    true,
                    false,
                    "暂无题目，暂不探测；同步后再判断",
                    "",
                ));
            }
            // 提交权限：仅空探测，绝不发送真实 flag
            match http_json(
                "POST",
                &base,
                "/api/v1/challenges/attempt",
                &token,
                Some(b"{}"),
                DETAIL_TIMEOUT_MS,
            ) {
                Ok((200, _)) | Ok((400, _)) | Ok((422, _)) => {
                    checks.push(check_row(
                        "submit_permission",
                        "提交权限探测",
                        true,
                        true,
                        "提交接口已响应（空探测，未发送 flag）",
                        "",
                    ));
                }
                Ok((404, _)) => {
                    // CTFd 的 /attempt 对空对象取不到 challenge_id，会按「题目不存在」返回 404；
                    // 前面题单/鉴权已通过，这里说明提交路由存在且被鉴权后处理，未发送任何 flag。
                    checks.push(check_row(
                        "submit_permission",
                        "提交权限探测",
                        true,
                        true,
                        "提交接口已响应（空探测缺少题号被平台以 404 拒绝，未发送 flag）",
                        "",
                    ));
                }
                Ok((code, _)) if code == 401 || code == 403 => {
                    token_state = "expired".into();
                    checks.push(check_row(
                        "submit_permission",
                        "提交权限探测",
                        false,
                        true,
                        &format!("平台拒绝提交鉴权：HTTP {code}，登录凭据可能已过期"),
                        "auth_expired",
                    ));
                }
                Ok((code, _)) => {
                    let kind = error_kind_from_status(code);
                    checks.push(check_row(
                        "submit_permission",
                        "提交权限探测",
                        false,
                        true,
                        &format!("提交接口不可用或未开放：HTTP {code}（空探测，未发送 flag）"),
                        kind,
                    ));
                }
                Err(e) => checks.push(check_row(
                    "submit_permission",
                    "提交权限探测",
                    false,
                    true,
                    &redact(&e, &token),
                    "unreachable",
                )),
            }
            // 错场校验（平台提供赛名时才强制）
            match http_json("GET", &base, "/api/v1/configs", &token, None, 3000) {
                Ok((200, body)) if body.get("success").and_then(Value::as_bool) == Some(true) => {
                    let name = body
                        .get("data")
                        .and_then(|d| {
                            d.get("ctf_name")
                                .or_else(|| d.get("ctfname"))
                                .or_else(|| d.get("name"))
                        })
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if let Some(platform_name) = name {
                        let contest_name = tools::Workspace::open(host.root, host.workspace_id)
                            .ok()
                            .and_then(|ws| ws.snapshot().ok())
                            .and_then(|snap| {
                                snap["contests"].as_array().and_then(|rows| {
                                    rows.iter()
                                        .find(|r| r["id"].as_str() == Some(contest.as_str()))
                                        .and_then(|r| r["name"].as_str().map(str::to_string))
                                })
                            });
                        if let Some(local_name) = contest_name {
                            if local_name.trim().starts_with("CTFd 同步 ") {
                                checks.push(check_row("contest_match", "赛事/赛季匹配", true, false, "当前赛事名为自动同步占位名，已跳过；请在赛事信息中改成真实赛名后重试自检", ""));
                            } else {
                                let norm = |s: &str| s.trim().to_lowercase();
                                if norm(&platform_name) == norm(&local_name) {
                                    checks.push(check_row(
                                        "contest_match",
                                        "赛事/赛季匹配",
                                        true,
                                        true,
                                        &format!(
                                            "平台赛名与当前赛事一致：{}",
                                            clean_text(&platform_name, 60)
                                        ),
                                        "",
                                    ));
                                } else {
                                    checks.push(check_row("contest_match", "赛事/赛季匹配", false, true, &format!("平台赛名「{}」与当前赛事「{}」不一致，可能绑到别的比赛/赛季", clean_text(&platform_name, 60), clean_text(&local_name, 60)), "mismatch"));
                                }
                            }
                        } else {
                            checks.push(check_row(
                                "contest_match",
                                "赛事/赛季匹配",
                                true,
                                false,
                                "未读取到当前赛事名称，已跳过",
                                "",
                            ));
                        }
                    } else {
                        checks.push(check_row(
                            "contest_match",
                            "赛事/赛季匹配",
                            true,
                            false,
                            "平台未提供赛名，已跳过",
                            "",
                        ));
                    }
                }
                _ => checks.push(check_row(
                    "contest_match",
                    "赛事/赛季匹配",
                    true,
                    false,
                    "平台未提供赛名/配置接口，已跳过错场校验",
                    "",
                )),
            }
        }
    } else {
        checks.push(check_row(
            "platform_recognized",
            "平台类型识别",
            false,
            true,
            "不支持的平台类型",
            "missing_config",
        ));
    }
    let mut missing: Vec<String> = Vec::new();
    for row in &checks {
        let ok = row["ok"].as_bool().unwrap_or(false);
        let required = row["required"].as_bool().unwrap_or(false);
        if required && !ok {
            missing.push(format!(
                "{}：{}",
                row["label"].as_str().unwrap_or("检查"),
                row["detail"].as_str().unwrap_or("失败")
            ));
            if error_kind.is_empty() {
                error_kind = row["error_kind"].as_str().unwrap_or("error").to_string();
            }
        }
    }
    let ok = binding.kind == "ctfd" && missing.is_empty();
    if binding.kind == "ctfd" {
        status = if ok { "ok" } else { "failed" };
        if ok {
            message = "平台已连通 · 自动同步可用".into();
            error_kind.clear();
        } else if message.is_empty() {
            message = missing
                .first()
                .cloned()
                .unwrap_or_else(|| "平台连通性自检未通过".into());
        }
        if token_state == "saved" {
            let auth_failed = checks.iter().any(|c| {
                c["error_kind"].as_str() == Some("auth_expired") && c["ok"].as_bool() == Some(false)
            });
            if auth_failed {
                token_state = "expired".into();
                if error_kind.is_empty() {
                    error_kind = "auth_expired".into();
                }
            }
        }
        if ok {
            blood_capability = if blood_capability.is_empty() {
                "unknown".into()
            } else {
                blood_capability.clone()
            };
        }
    }
    let checked_ms = store::now_ms();
    let gate = json!({
        "status": status,
        "ok": ok,
        "checked_ms": checked_ms,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "checks": checks,
        "missing": missing,
        "error_kind": error_kind,
        "message": message,
        "blood_capability": blood_capability,
        "token_state": token_state,
    });
    let gate_clone = gate.clone();
    let message_clone = message.clone();
    let error_clone = error_kind.clone();
    let status_owned = status.to_string();
    let blood_owned = blood_capability.clone();
    let saved = mutate_binding(host.layout, &contest, |bindings| {
        let Some(b) = bindings.get_mut(&contest) else {
            return false;
        };
        b.gate = Some(gate_clone.clone());
        b.paused = status_owned != "ok";
        b.pause_reason = if status_owned == "ok" {
            String::new()
        } else {
            message_clone.clone()
        };
        b.last_error = if status_owned == "ok" {
            None
        } else {
            Some(message_clone.clone())
        };
        b.blood_capability = blood_owned.clone();
        b.updated_ms = checked_ms;
        b.revision = b.revision.saturating_add(1);
        let mut health = health_of(b);
        if status_owned == "ok" {
            health["last_error"] = Value::Null;
            health["error_kind"] = Value::Null;
            health["consecutive_failures"] = json!(0);
            health["next_attempt_ms"] = json!(0);
        } else {
            health["last_error"] = json!(message_clone);
            if error_clone.is_empty() {
                health["error_kind"] = Value::Null;
            } else {
                health["error_kind"] = json!(error_clone);
            }
        }
        b.health = Some(health);
        true
    })?;
    if saved.is_none() {
        return Err("当前赛事平台绑定已不存在".into());
    }
    // 同步旧配置的错误字段，供旧 automation-status/提示读取。
    if cfg.contest == contest {
        let mut cfg = load_config(host.layout);
        cfg.last_error = if ok {
            None
        } else {
            Some(store::truncate_chars(&message, 300))
        };
        cfg.updated_ms = checked_ms;
        write_config(host.layout, &cfg)?;
    }
    Ok(json!({
        "ok": ok,
        "status": status,
        "checked_ms": checked_ms,
        "elapsed_ms": gate["elapsed_ms"],
        "checks": gate["checks"],
        "missing": gate["missing"],
        "error_kind": gate["error_kind"],
        "message": gate["message"],
        "token_state": token_state,
        "blood_capability": blood_capability,
        "gate": gate,
    }))
}

// ---------------------------------------------------------------------------
// op: platform-status / platform-blood
// ---------------------------------------------------------------------------

fn status_from_binding(b: &Binding, has_token: bool, now: u64) -> Value {
    let gate = gate_of(b);
    let health = health_of(b);
    let facts = sync_facts_of(b, &gate, &health, now);
    let stale = facts.get("stale").and_then(Value::as_bool).unwrap_or(true);
    let freshness = facts
        .get("freshness")
        .and_then(Value::as_str)
        .unwrap_or("never");
    let gstatus = gate
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unchecked");
    let has_sync_error = health.get("last_error").is_some_and(Value::is_string);
    let connected = b.kind == "ctfd" && task_connected(b, gstatus, has_sync_error) && !stale;
    let sync_available = connected && b.auto_sync && gstatus == "ok" && !has_sync_error;
    let (status, label) = if b.kind == "chunqiu" {
        ("unverified", "待验证不可用")
    } else if b.kind != "ctfd" {
        ("unconfigured", "未配置")
    } else if gstatus == "unchecked" {
        let last_success = facts
            .get("last_success_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let data_stale = facts
            .get("data_stale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if last_success > 0 && data_stale {
            ("unchecked", "数据已过期 · 需重新验证")
        } else {
            ("unchecked", "待自检")
        }
    } else if b.paused || gstatus == "failed" {
        ("failed", "未连通 · 已暂停")
    } else if gstatus == "ok" && has_sync_error {
        ("failed", "同步失败（退避重试中）")
    } else if gstatus == "ok" && stale {
        if freshness == "never" {
            ("unchecked", "已开启 · 待验证")
        } else {
            ("unchecked", "数据已过期 · 需重新验证")
        }
    } else if gstatus == "ok" {
        ("ok", "已连通 · 自动同步可用")
    } else {
        ("unchecked", "待自检")
    };
    let last_ok = health
        .get("last_ok_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let retry_after = health
        .get("retry_after_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut out = json!({
        "configured": b.kind == "ctfd",
        "kind": if b.kind.is_empty() { "none" } else { b.kind.as_str() },
        "kind_label": kind_label(&b.kind),
        "kind_mode": b.kind_mode,
        "supported": b.kind != "chunqiu",
        "unverified": b.kind == "chunqiu",
        "auto_sync": b.auto_sync,
        "paused": b.paused,
        "connected": connected,
        "sync_available": sync_available,
        "status": status,
        "status_label": label,
        "gate": gate,
        "health": health,
        "last_ok_ms": last_ok,
        "last_sync_ms": b.last_sync_ms,
        "last_check_ms": gate.get("checked_ms").and_then(Value::as_u64).unwrap_or(0),
        "last_error": health.get("last_error").and_then(Value::as_str).or(b.last_error.as_deref()),
        "error_kind": health.get("error_kind").and_then(Value::as_str).or(gate.get("error_kind").and_then(Value::as_str)),
        "next_attempt_ms": health.get("next_attempt_ms").and_then(Value::as_u64).unwrap_or(0),
        "retry_after_ms": retry_after,
        "sync_interval_ms": b.sync_interval_ms.clamp(1000, 5000),
        "revision": b.revision,
        "blood_capability": b.blood_capability,
        "token_state": token_state_of(b, has_token),
        "has_token": has_token,
        "archive_changed": health.get("archive_changed").and_then(Value::as_bool).unwrap_or(false),
    });
    super::merge_sync_facts(&mut out, &facts);
    out
}

fn task_connected(b: &Binding, gstatus: &str, has_sync_error: bool) -> bool {
    b.kind == "ctfd" && gstatus == "ok" && !b.paused && !has_sync_error
}

fn legacy_status(host: &tools::Host, contest: &str) -> Value {
    let cfg = load_config(host.layout);
    let configured = cfg.kind == "ctfd" && !cfg.base_url.is_empty() && has_token(host.secret_dir);
    let gate = unchecked_gate();
    let has_token_now = has_token(host.secret_dir);
    let now = store::now_ms();
    let last_sync_ok = if cfg.last_error.is_some() {
        Some(false)
    } else if cfg.last_sync_ms > 0 {
        Some(true)
    } else {
        None
    };
    let last_success_ms = if last_sync_ok == Some(true) {
        cfg.last_sync_ms
    } else {
        0
    };
    let last_failure_ms = if last_sync_ok == Some(false) {
        cfg.last_sync_ms
    } else {
        0
    };
    let facts = super::sync_trust_facts(
        now,
        last_sync_ok,
        last_success_ms,
        last_success_ms,
        cfg.last_sync_ms,
        last_failure_ms,
    );
    let verified_recently = facts
        .get("verified_recently")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut out = json!({
        "ok": true,
        "contest": contest,
        "configured": configured,
        "kind": if cfg.kind.is_empty() { "none" } else { cfg.kind.as_str() },
        "kind_label": kind_label(&cfg.kind),
        "kind_mode": "",
        "supported": cfg.kind != "chunqiu",
        "unverified": cfg.kind == "chunqiu",
        "auto_sync": cfg.auto_sync,
        "paused": false,
        "connected": configured && verified_recently && cfg.last_error.is_none(),
        "sync_available": configured && cfg.auto_sync && verified_recently && cfg.last_error.is_none(),
        "status": if cfg.kind == "chunqiu" { "unverified" } else if configured { "unchecked" } else { "unconfigured" },
        "status_label": if cfg.kind == "chunqiu" { "待验证不可用" } else if configured { "待自检" } else { "未配置" },
        "gate": gate,
        "health": {
            "last_ok_ms": cfg.last_sync_ms,
            "last_attempt_ms": cfg.last_sync_ms,
            "last_attempt_ok": last_sync_ok,
            "last_sync_ok": last_sync_ok,
            "last_success_ms": last_success_ms,
            "last_failure_ms": last_failure_ms,
            "last_error": cfg.last_error,
            "error_kind": null,
            "retry_after_ms": 0,
            "next_attempt_ms": 0,
            "consecutive_failures": 0
        },
        "last_ok_ms": cfg.last_sync_ms,
        "last_sync_ms": cfg.last_sync_ms,
        "last_check_ms": 0,
        "last_error": cfg.last_error,
        "error_kind": "",
        "next_attempt_ms": 0,
        "retry_after_ms": 0,
        "sync_interval_ms": DEFAULT_SYNC_MS,
        "revision": 0,
        "blood_capability": "unknown",
        "token_state": if has_token_now { "saved" } else { "missing" },
        "has_token": has_token_now,
        "archive_changed": false,
        "legacy": true,
    });
    super::merge_sync_facts(&mut out, &facts);
    out
}

pub fn status(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    let now = store::now_ms();
    let explicit = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let contest = explicit.clone().unwrap_or_else(|| cfg.contest.clone());
    let _ = migrate_legacy_binding(host, &contest)?;
    let Some(binding) = load_bindings(host.layout).get(&contest).cloned() else {
        if explicit.is_some() && (cfg.kind.is_empty() || cfg.contest != contest) {
            let none = default_none_binding(&contest);
            let mut out = status_from_binding(&none, false, now);
            out["ok"] = json!(true);
            out["contest"] = json!(contest);
            out["legacy"] = json!(false);
            let state = load_state(host.layout, &contest);
            out["task_count"] = json!(state.tasks.len());
            out["has_task_data"] = json!(!state.tasks.is_empty());
            return Ok(out);
        }
        let mut out = legacy_status(host, &contest);
        let state = load_state(host.layout, &contest);
        out["task_count"] = json!(state.tasks.len());
        out["has_task_data"] = json!(!state.tasks.is_empty());
        return Ok(out);
    };
    let has = binding_has_token(host.secret_dir, &contest, &binding.kind, &cfg);
    let mut out = status_from_binding(&binding, has, now);
    out["ok"] = json!(true);
    out["contest"] = json!(contest);
    let state = load_state(host.layout, &contest);
    out["task_count"] = json!(state.tasks.len());
    out["has_task_data"] = json!(!state.tasks.is_empty());
    Ok(out)
}

pub fn blood(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    let contest = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| cfg.contest.clone());
    let state = load_state(host.layout, &contest);
    let mut entries = serde_json::Map::new();
    let mut counts = json!({"total":0u64,"first":0u64,"second":0u64,"third":0u64,"solved_no_blood":0u64,"unsolved":0u64,"unavailable":0u64,"unchecked":0u64});
    let mut checked_max = 0u64;
    for task in state_tasks_sorted(&state) {
        let obj = task
            .blood
            .clone()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| unchecked_blood(0, "尚未同步平台解出榜"));
        let status_key = obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unchecked");
        counts["total"] = json!(counts["total"].as_u64().unwrap_or(0) + 1);
        if let Some(slot) = counts.get_mut(status_key) {
            *slot = json!(slot.as_u64().unwrap_or(0) + 1);
        }
        checked_max = checked_max.max(obj.get("checked_ms").and_then(Value::as_u64).unwrap_or(0));
        entries.insert(task.task.clone(), obj);
    }
    Ok(json!({
        "ok": true,
        "contest": contest,
        "checked_ms": checked_max,
        "entries": entries,
        "counts": counts,
    }))
}

// ---------------------------------------------------------------------------
// 凭据解析（供 sync/refresh 使用）
// ---------------------------------------------------------------------------

pub(super) struct CtfdCred {
    pub base_url: String,
    pub token: String,
}

pub(super) fn ctfd_cred(host: &tools::Host, contest: &str) -> Result<CtfdCred, String> {
    if let Some(b) = load_bindings(host.layout).get(contest).cloned() {
        if b.kind == "chunqiu" {
            return Err("春秋适配尚未实机验证，暂不支持同步".into());
        }
        if b.kind != "ctfd" {
            return Err("尚未配置 CTFd 平台，请先保存本场赛事平台绑定".into());
        }
        let gate = gate_of(&b);
        if gate.get("status").and_then(Value::as_str) == Some("failed")
            || gate.get("status").and_then(Value::as_str) == Some("unverified")
        {
            let msg = gate
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("平台连通性自检未通过");
            return Err(format!("平台连通性自检未通过，已暂停同步与提交：{msg}"));
        }
        if b.base_url.is_empty() {
            return Err("尚未配置 CTFd 平台地址".into());
        }
        let cfg = load_config(host.layout);
        let token = load_binding_token(host.secret_dir, contest, "ctfd", &cfg)?;
        let _ = &b;
        return Ok(CtfdCred {
            base_url: b.base_url.clone(),
            token,
        });
    }
    let cfg = load_config(host.layout);
    match cfg.kind.as_str() {
        "ctfd" => {}
        "chunqiu" => return Err("春秋适配尚未实机验证，暂不支持同步".into()),
        _ => return Err("尚未配置 CTFd 平台，请先保存平台地址与令牌".into()),
    }
    if cfg.base_url.is_empty() {
        return Err("尚未配置 CTFd 平台地址".into());
    }
    let token = load_token(host.secret_dir)?;
    let _ = contest;
    Ok(CtfdCred {
        base_url: cfg.base_url,
        token,
    })
}

pub(super) fn auto_sync_any(layout: &Layout) -> bool {
    load_bindings(layout)
        .values()
        .any(|b| b.kind == "ctfd" && b.auto_sync && !b.base_url.is_empty())
}

pub(super) fn on_full_sync(
    host: &tools::Host,
    contest: &str,
    now: u64,
    error: Option<String>,
    run: Value,
) {
    let _ = mutate_binding(host.layout, contest, |bindings| {
        let Some(b) = bindings.get_mut(contest) else {
            return false;
        };
        let ok = error.is_none() && run.get("errors").and_then(Value::as_u64).unwrap_or(0) == 0;
        let failure = if ok {
            None
        } else {
            Some(
                error
                    .clone()
                    .unwrap_or_else(|| "平台同步存在部分条目失败".into()),
            )
        };
        b.last_sync_ms = now;
        b.last_error = failure.clone();
        b.last_run = Some(run);
        b.revision = b.revision.saturating_add(1);
        b.updated_ms = now;
        let mut health = health_of(b);
        health["last_attempt_ms"] = json!(now);
        health["last_attempt_ok"] = json!(ok);
        health["last_sync_ok"] = json!(ok);
        if ok {
            health["last_ok_ms"] = json!(now);
            health["last_success_ms"] = json!(now);
            health["last_error"] = Value::Null;
            health["error_kind"] = Value::Null;
            health["retry_after_ms"] = json!(0);
            health["next_attempt_ms"] = json!(0);
            health["consecutive_failures"] = json!(0);
        } else {
            health["last_failure_ms"] = json!(now);
            let msg = failure.unwrap_or_default();
            let (kind, _) = classify_message(&msg);
            health["last_error"] = json!(msg);
            health["error_kind"] = json!(kind);
            let failures = health
                .get("consecutive_failures")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                + 1;
            health["consecutive_failures"] = json!(failures);
        }
        b.health = Some(health);
        true
    });
}

pub(super) fn on_refresh(
    host: &tools::Host,
    contest: &str,
    at: u64,
    ok: bool,
    error: Option<String>,
) {
    let _ = mutate_binding(host.layout, contest, |bindings| {
        let Some(b) = bindings.get_mut(contest) else {
            return false;
        };
        let mut health = health_of(b);
        health["last_attempt_ms"] = json!(at);
        health["last_attempt_ok"] = json!(ok);
        health["last_sync_ok"] = json!(ok);
        if ok {
            health["last_ok_ms"] = json!(at);
            health["last_success_ms"] = json!(at);
            health["last_error"] = Value::Null;
            health["error_kind"] = Value::Null;
            health["retry_after_ms"] = json!(0);
            health["next_attempt_ms"] = json!(0);
            health["consecutive_failures"] = json!(0);
            b.last_error = None;
        } else if let Some(msg) = error {
            let (kind, _) = classify_message(&msg);
            health["last_failure_ms"] = json!(at);
            health["last_error"] = json!(msg.clone());
            health["error_kind"] = json!(kind);
            let failures = health
                .get("consecutive_failures")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                + 1;
            health["consecutive_failures"] = json!(failures);
            b.last_error = Some(msg);
        }
        b.health = Some(health);
        true
    });
}

// ---------------------------------------------------------------------------
// 近实时状态同步 tick
// ---------------------------------------------------------------------------

struct FastOutcome {
    ok: bool,
    error: Option<String>,
    error_kind: String,
    retry_after_ms: u64,
    changed: u64,
    new_ids: Vec<String>,
    needs_ingest: bool,
}

fn sync_interval_ms_for(active: bool, configured_ms: u64) -> u64 {
    if active {
        let env_ms = std::env::var("CCB_STATUS_SYNC_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok());
        env_ms.unwrap_or(configured_ms).clamp(1000, 5000)
    } else {
        DEFAULT_INACTIVE_SYNC_MS
    }
}

fn interval_for_now(active: bool, configured_ms: u64) -> u64 {
    if let Ok(raw) = std::env::var("CCB_STATUS_SYNC_MS")
        && let Ok(ms) = raw.parse::<u64>()
    {
        return if active {
            ms.clamp(200, 60_000)
        } else {
            DEFAULT_INACTIVE_SYNC_MS
        };
    }
    sync_interval_ms_for(active, configured_ms)
}

fn backoff_ms(failures: u64, retry_after_ms: u64, now: u64) -> u64 {
    if retry_after_ms > 0 {
        return retry_after_ms.min(300_000);
    }
    let base = 1000u64.saturating_mul(1u64 << failures.min(5));
    let jitter = now % 397;
    (base + jitter).min(30_000)
}

fn fast_tick(host: &tools::Host, binding: &Binding, contest: &str, now: u64) -> FastOutcome {
    let fail = |kind: &str, error: String| FastOutcome {
        ok: false,
        error: Some(error),
        error_kind: kind.to_string(),
        retry_after_ms: 0,
        changed: 0,
        new_ids: Vec::new(),
        needs_ingest: false,
    };
    let cfg = load_config(host.layout);
    let token = match load_binding_token(host.secret_dir, contest, "ctfd", &cfg) {
        Ok(t) => t,
        Err(e) => return fail("missing_token", e),
    };
    let base = binding.base_url.trim_end_matches('/').to_string();
    let viewer = match fetch_viewer(&base, &token) {
        Ok(v) => v,
        Err((kind, msg)) => return fail(&kind, msg),
    };
    let my_solves = match fetch_my_solves_detail(&base, &token, DETAIL_TIMEOUT_MS) {
        Ok(set) => Some(set),
        Err((kind, msg)) => {
            if kind == "auth_expired" {
                return fail(&kind, msg);
            }
            None
        }
    };
    let items = match fetch_challenges(&base, &token, DETAIL_TIMEOUT_MS) {
        Ok(items) => items,
        Err(e) => {
            let (kind, retry) = classify_message(&e);
            return FastOutcome {
                ok: false,
                error: Some(redact(&e, &token)),
                error_kind: kind,
                retry_after_ms: retry,
                changed: 0,
                new_ids: Vec::new(),
                needs_ingest: false,
            };
        }
    };
    let existed = state_path(host.layout, contest).is_file();
    let mut state = load_state(host.layout, contest);
    state.contest = contest.to_string();
    state.kind = "ctfd".into();
    state.base_url = base.clone();
    let mut new_ids = Vec::new();
    let mut seen_new = HashSet::new();
    let mut old_fields: BTreeMap<String, Value> = BTreeMap::new();
    let mut fetch_queue: Vec<(String, u64)> = Vec::new();
    for item in &items {
        let Some(raw_id) = id_string(item) else {
            continue;
        };
        if !valid_external_id(&raw_id) {
            continue;
        }
        let ext = normalize_external_id(&raw_id);
        let solves_count = item
            .get("solves")
            .and_then(Value::as_u64)
            .or_else(|| item.get("solve_count").and_then(Value::as_u64))
            .unwrap_or(0);
        if !state.tasks.contains_key(&ext) {
            if seen_new.insert(ext.clone()) {
                new_ids.push(ext.clone());
            }
            continue;
        }
        let Some(task) = state.tasks.get_mut(&ext) else {
            continue;
        };
        old_fields.insert(
            ext.clone(),
            json!([
                task.title,
                task.category,
                task.value,
                task.solved,
                task.solved_by_me,
                task.solves_count,
                task.verify_pending,
                task.blood
            ]),
        );
        let title = clean_title(&object_text(item, "name"), &ext);
        let category = clean_category(&object_text(item, "category"));
        let value = value_u64(item);
        let solved = solved_flag(item, &ext, my_solves.as_ref());
        task.title = title;
        task.category = category;
        task.value = value;
        task.solves_count = solves_count;
        if let Some(flag) = solved {
            if flag {
                task.solved_by_me = true;
                task.solved = true;
                task.verify_pending = false;
                if task.solved_ms.is_none() {
                    task.solved_ms = Some(now);
                }
            } else {
                if task.solved || task.solved_by_me {
                    task.verify_pending = true;
                }
                task.solved_by_me = false;
                task.solved = false;
            }
        }
        task.last_poll_ms = now;
        if solves_count == 0 {
            let mut b = make_blood(&[], &viewer, task.solved_by_me, 0, now);
            b["status"] = json!(if task.solved_by_me {
                "solved_no_blood"
            } else {
                "unsolved"
            });
            b["label"] = json!(if task.solved_by_me {
                "已解出 · 无血位"
            } else {
                "未解出"
            });
            task.blood = Some(b);
        } else {
            let prev = task.blood.as_ref().filter(|v| v.is_object());
            let prev_count = prev
                .and_then(|b| b.get("solves_count"))
                .and_then(Value::as_u64);
            let prev_status = prev
                .and_then(|b| b.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let prev_checked = prev
                .and_then(|b| b.get("checked_ms"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let stale = prev_checked == 0 || now.saturating_sub(prev_checked) >= 60_000;
            let need = prev.is_none()
                || prev_count != Some(solves_count)
                || prev_status.is_empty()
                || stale
                || (task.verify_pending && prev_status != "unavailable");
            if need {
                fetch_queue.push((ext.clone(), solves_count));
            }
        }
    }
    let mut blood_fail_auth: Option<String> = None;
    if !fetch_queue.is_empty() {
        let results: Vec<(String, u64, Result<Vec<SolveRow>, BloodErr>)> =
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for (ext, count) in &fetch_queue {
                    let base_ref = base.as_str();
                    let token_ref = token.as_str();
                    let ext_owned = ext.clone();
                    let count = *count;
                    handles.push(scope.spawn(move || {
                        let res =
                            fetch_solve_rows(base_ref, token_ref, &ext_owned, DETAIL_TIMEOUT_MS);
                        (ext_owned, count, res)
                    }));
                }
                handles.into_iter().filter_map(|h| h.join().ok()).collect()
            });
        for (ext, count, result) in results {
            let Some(task) = state.tasks.get_mut(&ext) else {
                continue;
            };
            let our_solved = task.solved_by_me || task.solved;
            match result {
                Ok(rows) => {
                    task.blood = Some(make_blood(&rows, &viewer, our_solved, count, now));
                }
                Err(e) => {
                    if e.kind == "auth_expired" {
                        blood_fail_auth.get_or_insert_with(|| e.message.clone());
                    }
                    task.blood = Some(unavailable_blood(&e.message, e.kind, now));
                }
            }
        }
    }
    if let Some(msg) = blood_fail_auth {
        return FastOutcome {
            ok: false,
            error: Some(msg),
            error_kind: "auth_expired".into(),
            retry_after_ms: 0,
            changed: 0,
            new_ids: Vec::new(),
            needs_ingest: false,
        };
    }
    let mut changed: BTreeSet<String> = BTreeSet::new();
    for (ext, before) in &old_fields {
        if let Some(task) = state.tasks.get(ext) {
            let after = json!([
                task.title,
                task.category,
                task.value,
                task.solved,
                task.solved_by_me,
                task.solves_count,
                task.verify_pending,
                task.blood
            ]);
            if &after != before {
                changed.insert(ext.clone());
            }
        }
    }
    state.last_poll_ms = now;
    state.last_error = None;
    if (existed || !state.tasks.is_empty())
        && let Err(e) = save_state(host.layout, &state)
    {
        return fail("save_failed", format!("保存平台状态失败：{e}"));
    }
    let needs_ingest = !new_ids.is_empty();
    if new_ids.len() > 50 {
        new_ids.truncate(50);
    }
    FastOutcome {
        ok: true,
        error: None,
        error_kind: String::new(),
        retry_after_ms: 0,
        changed: changed.len() as u64,
        new_ids,
        needs_ingest,
    }
}

pub fn tick(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let now = store::now_ms();
    let force = payload.get("force").and_then(Value::as_bool) == Some(true);
    let active_filter: Option<Vec<String>> = payload
        .get("active_contests")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        });
    let filter = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bindings = load_bindings(host.layout);
    let mut results: Vec<Value> = Vec::new();
    for (contest, b) in bindings {
        if let Some(c) = &filter
            && c != &contest
        {
            continue;
        }
        if b.kind != "ctfd"
            || !b.auto_sync
            || b.paused
            || gate_of(&b).get("status").and_then(Value::as_str) != Some("ok")
        {
            continue;
        }
        if !force && fs::metadata(binding_dir(host.layout).join("auto-ingest.lock")).is_ok() {
            results.push(json!({"contest": contest, "skipped": "ingest_busy"}));
            continue;
        }
        let health = health_of(&b);
        let last_attempt = health
            .get("last_attempt_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let active = active_filter
            .as_ref()
            .map(|rows| rows.iter().any(|c| c == &contest))
            .unwrap_or(true);
        let active_interval = interval_for_now(active, b.sync_interval_ms.clamp(1000, 5000));
        if !force && last_attempt > 0 && now.saturating_sub(last_attempt) < active_interval {
            continue;
        }
        let outcome = fast_tick(host, &b, &contest, now);
        if outcome.ok && outcome.needs_ingest {
            let mut body = json!({"include_files": true, "mark_solved": true});
            body["contest"] = json!(contest);
            let _ = auto_ingest_payload(host, &body);
        }
        let interval = active_interval;
        let contest_owned = contest.clone();
        let updated = mutate_binding(host.layout, &contest, |map| {
            let Some(bb) = map.get_mut(&contest_owned) else {
                return false;
            };
            let mut health = health_of(bb);
            health["last_attempt_ms"] = json!(now);
            health["last_attempt_ok"] = json!(outcome.ok);
            health["last_sync_ok"] = json!(outcome.ok);
            if outcome.ok {
                health["last_ok_ms"] = json!(now);
                health["last_success_ms"] = json!(now);
                health["last_error"] = Value::Null;
                health["error_kind"] = Value::Null;
                health["retry_after_ms"] = json!(0);
                health["next_attempt_ms"] = json!(now.saturating_add(interval));
                health["consecutive_failures"] = json!(0);
                health["archive_changed"] = json!(outcome.needs_ingest);
                bb.last_error = None;
                if outcome.changed > 0 || outcome.needs_ingest {
                    bb.revision = bb.revision.saturating_add(1);
                }
            } else {
                let failures = health
                    .get("consecutive_failures")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    + 1;
                let retry_after = outcome.retry_after_ms;
                let backoff = backoff_ms(failures, retry_after, now);
                let msg = outcome
                    .error
                    .clone()
                    .unwrap_or_else(|| "平台同步失败".into());
                health["last_failure_ms"] = json!(now);
                health["last_error"] = json!(msg);
                health["error_kind"] = json!(outcome.error_kind.clone());
                health["consecutive_failures"] = json!(failures);
                health["retry_after_ms"] = json!(retry_after);
                health["next_attempt_ms"] = json!(now.saturating_add(backoff));
                bb.last_error = Some(store::truncate_chars(&msg, 300));
                bb.revision = bb.revision.saturating_add(1);
                if outcome.error_kind == "auth_expired" || outcome.error_kind == "missing_token" {
                    bb.paused = true;
                    bb.pause_reason = msg.clone();
                    let mut gate = gate_of(bb);
                    gate["status"] = json!("failed");
                    gate["ok"] = json!(false);
                    gate["error_kind"] = json!(outcome.error_kind);
                    gate["message"] = json!(msg);
                    gate["checked_ms"] = json!(now);
                    bb.gate = Some(gate);
                }
            }
            bb.health = Some(health);
            bb.updated_ms = now;
            true
        })?;
        let _ = updated;
        results.push(json!({
            "contest": contest,
            "ok": outcome.ok,
            "changed": outcome.changed,
            "new": outcome.new_ids.len(),
            "needs_ingest": outcome.needs_ingest,
            "error": outcome.error,
            "error_kind": outcome.error_kind,
        }));
    }
    Ok(json!({"ok": true, "at_ms": now, "results": results, "active": active_filter.is_some()}))
}

// 由 platform.rs 在 auto_ingest 中按 payload 调用（保留旧函数签名）。
pub(super) fn auto_ingest_payload(
    host: &tools::Host,
    payload: &Value,
) -> ccb_archive::Result<Value> {
    super::auto_ingest_inner(host, payload)
}

// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunqiu_link_and_token_format_checks_do_not_echo_raw() {
        let (url, key) =
            parse_chunqiu_link("https://match.ichunqiu.com/index?k=abc_DEF-123", "").unwrap();
        assert_eq!(key, "abc_DEF-123");
        assert_eq!(url, "https://match.ichunqiu.com/index?k=abc_DEF-123");
        assert!(parse_chunqiu_link("https://evil.example/index?k=abc", "").is_err());
        assert!(parse_chunqiu_link("http://match.ichunqiu.com/index?k=abc", "").is_err());
        let tok = "login:match_test-token-123456";
        assert_eq!(normalize_chunqiu_token(tok).unwrap(), tok);
        let wrapped = format!("{{\"value\":{{\"token\":\"{tok}\"}}}}");
        assert_eq!(normalize_chunqiu_token(&wrapped).unwrap(), tok);
        let err = normalize_chunqiu_token("bad-token-secret").unwrap_err();
        assert!(!err.contains("bad-token-secret"));
        assert!(check_chunqiu_token("login:match_").is_err());
    }

    #[test]
    fn blood_top3_rule_covers_our_rank_and_no_blood() {
        let rows = vec![
            SolveRow {
                key: "team:1".into(),
                name: "A".into(),
                at_ms: Some(100),
                index: 0,
            },
            SolveRow {
                key: "team:2".into(),
                name: "B".into(),
                at_ms: Some(200),
                index: 1,
            },
            SolveRow {
                key: "team:3".into(),
                name: "C".into(),
                at_ms: Some(300),
                index: 2,
            },
            SolveRow {
                key: "team:4".into(),
                name: "D".into(),
                at_ms: Some(400),
                index: 3,
            },
        ];
        let v1 = Viewer {
            team_id: Some("1".into()),
            team_name: Some("本队".into()),
            ..Default::default()
        };
        let b = make_blood(&rows, &v1, true, 4, 1);
        assert_eq!(b["status"], "first");
        assert_eq!(b["our_blood"], "first");
        assert_eq!(b["top"].as_array().unwrap().len(), 3);
        let v2 = Viewer {
            team_id: Some("2".into()),
            ..Default::default()
        };
        assert_eq!(make_blood(&rows, &v2, true, 4, 1)["status"], "second");
        let v3 = Viewer {
            team_id: Some("4".into()),
            team_name: Some("四队".into()),
            ..Default::default()
        };
        let b4 = make_blood(&rows, &v3, true, 4, 1);
        assert_eq!(b4["status"], "solved_no_blood");
        assert_eq!(b4["our_rank"], 4);
        assert_eq!(b4["our_blood"], Value::Null);
        let v5 = Viewer {
            team_id: Some("9".into()),
            ..Default::default()
        };
        assert_eq!(make_blood(&rows, &v5, false, 4, 1)["status"], "unsolved");
        let v_none = Viewer {
            team_id: Some("9".into()),
            ..Default::default()
        };
        let bnone = make_blood(&rows, &v_none, true, 4, 1);
        assert_eq!(bnone["status"], "solved_no_blood");
    }

    #[test]
    fn time_parser_orders_iso_dates() {
        let a = parse_time_ms(&json!("2026-12-26T01:02:03.456+00:00")).unwrap();
        let b = parse_time_ms(&json!("2026-12-26T01:02:04Z")).unwrap();
        assert!(a < b);
        assert!(b - a >= 500);
    }

    #[test]
    fn http_error_kinds_cover_auth_rate_limit_server_and_network() {
        let cases = [
            ("平台返回 HTTP 401", "auth_expired", 0),
            ("平台返回 HTTP 403", "auth_expired", 0),
            ("平台返回 HTTP 404", "not_found", 0),
            (
                "平台返回 HTTP 429 RETRY_AFTER_MS=4500",
                "rate_limited",
                4500,
            ),
            ("平台返回 HTTP 503", "server_error", 0),
            ("无法连接平台：连接超时", "unreachable", 0),
            ("平台响应不是 JSON", "bad_response", 0),
            ("平台响应缺少 data 字段", "bad_response", 0),
        ];
        for (msg, kind, retry) in cases {
            let (got, got_retry) = classify_message(msg);
            assert_eq!(got, kind, "msg={msg}");
            assert_eq!(got_retry, retry, "msg={msg}");
        }
    }

    #[test]
    fn intervals_and_backoff_are_bounded() {
        assert_eq!(sync_interval_ms_for(false, 2000), 10_000);
        let active = sync_interval_ms_for(true, 2000);
        assert!((1000..=5000).contains(&active));
        assert!(backoff_ms(0, 0, 1234) < 2000);
        assert_eq!(backoff_ms(10, 0, 0), 30_000);
        assert_eq!(backoff_ms(0, 4500, 0), 4500);
    }
}
