//! CTFd 平台同步层：只读拉取可见题目、完整留档、蜂群直读配置与交接派发（不向平台写入）。
use crate::{store, tools};
use ccb_domain::layout::Layout;
use ccb_domain::{Annotation, Record, Source, flag_ok, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime};

const CONFIG_SCHEMA: &str = "ccb-platform/1";
pub mod status;

const STATE_SCHEMA: &str = "ccb-platform-state/1";
const CHALLENGE_SCHEMA: &str = "ccb-platform-challenge/1";
const TOKEN_FILE: &str = "platform-token.bin";
const PAGE_SIZE: usize = 500;
const MAX_PAGES: usize = 20;
const GET_TIMEOUT_MS: u32 = 20_000;
const TEST_TIMEOUT_MS: u32 = 15_000;
const DOWNLOAD_TIMEOUT_MS: u32 = 60_000;
/// 自动值守拉新题的最小间隔（毫秒），避免新题解析失败或平台抖动时每轮 tick 全量同步。
pub const AUTO_INGEST_INTERVAL_MS: u64 = 60_000;

/// 平台同步可信窗口（毫秒）：超过该时长没有任何成功验证（同步/刷新成功或连通性自检通过），
/// 状态必须标记为陈旧，前端不得沿用旧配置亮绿。
pub(super) const SYNC_STALE_AFTER_MS: u64 = 300_000;

/// 同步状态可信事实：只报告观测到的成功/失败/时间，不把“配置已保存”或“历史同步”推断成当前成功。
/// - `last_sync_ok`: 最近一次同步/刷新尝试是否成功；`null` 表示尚未尝试
/// - `last_success_ms`: 最近一次成功同步/刷新（实际读到平台数据）的时间；0 表示从未成功
/// - `last_verified_ms`: 最近一次成功验证时间（成功同步或连通性自检通过）
/// - `last_failure_ms`: 最近一次失败尝试时间；0 表示无记录
/// - `stale` / `freshness` / `data_age_ms`: 数据是否超出有效期
/// - `verified_recently`: 仅在本场近期验证成功且最近一次尝试未失败时为 true
pub(super) fn sync_trust_facts(
    now_ms: u64,
    last_sync_ok: Option<bool>,
    last_success_ms: u64,
    last_verified_ms: u64,
    last_attempt_ms: u64,
    last_failure_ms: u64,
) -> Value {
    let last_verified_ms = last_verified_ms.max(last_success_ms);
    let stale =
        last_verified_ms == 0 || now_ms.saturating_sub(last_verified_ms) > SYNC_STALE_AFTER_MS;
    let freshness = if last_verified_ms == 0 {
        "never"
    } else if stale {
        "stale"
    } else {
        "fresh"
    };
    let data_age_ms = (last_success_ms > 0).then(|| now_ms.saturating_sub(last_success_ms));
    let data_stale =
        last_success_ms == 0 || now_ms.saturating_sub(last_success_ms) > SYNC_STALE_AFTER_MS;
    let data_freshness = if last_success_ms == 0 {
        "never"
    } else if data_stale {
        "stale"
    } else {
        "fresh"
    };
    let verified_recently = last_verified_ms > 0 && !stale && last_sync_ok != Some(false);
    json!({
        "last_sync_ok": last_sync_ok,
        "last_success_ms": last_success_ms,
        "last_verified_ms": last_verified_ms,
        "last_attempt_ms": last_attempt_ms,
        "last_failure_ms": last_failure_ms,
        "data_age_ms": data_age_ms,
        "data_stale": data_stale,
        "data_freshness": data_freshness,
        "stale": stale,
        "stale_after_ms": SYNC_STALE_AFTER_MS,
        "freshness": freshness,
        "verified_recently": verified_recently,
    })
}

/// 把可信事实平铺到状态对象顶层，并保留结构化 `sync_facts`，旧字段全部保留。
pub(super) fn merge_sync_facts(target: &mut Value, facts: &Value) {
    let Some(dst) = target.as_object_mut() else {
        return;
    };
    if let Some(src) = facts.as_object() {
        for (key, value) in src {
            dst.insert(key.clone(), value.clone());
        }
    }
    dst.insert("sync_facts".to_string(), facts.clone());
}

fn legacy_sync_facts(cfg: &Config, now_ms: u64) -> Value {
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
    sync_trust_facts(
        now_ms,
        last_sync_ok,
        last_success_ms,
        last_success_ms,
        cfg.last_sync_ms,
        last_failure_ms,
    )
}

#[derive(Clone, Copy)]
struct Limits {
    file_max: u64,
    total_max: u64,
}

const DEFAULT_LIMITS: Limits = Limits {
    file_max: 256 * 1024 * 1024,
    total_max: 512 * 1024 * 1024,
};

#[derive(Clone, Debug)]
struct Config {
    kind: String,
    base_url: String,
    contest: String,
    auto_sync: bool,
    swarm_direct: bool,
    last_sync_ms: u64,
    last_error: Option<String>,
    last_run: Option<Value>,
    /// 自动值守拉新题的最近状态（上次尝试/成功时间、新增题数、错误、限频依据）。
    auto_ingest: Option<Value>,
    /// 可选：蜂群 solved-flags.jsonl 自定义路径（相对安装根或绝对路径）。
    swarm_solved_path: String,
    updated_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            kind: "none".into(),
            base_url: String::new(),
            contest: "ctfd".into(),
            auto_sync: false,
            swarm_direct: false,
            last_sync_ms: 0,
            last_error: None,
            last_run: None,
            auto_ingest: None,
            swarm_solved_path: String::new(),
            updated_ms: 0,
        }
    }
}

fn state_schema() -> String {
    STATE_SCHEMA.to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct FileEntry {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source_name: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    imported_rev: Option<u64>,
    #[serde(default)]
    downloaded_ms: u64,
    #[serde(default)]
    source_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct TaskState {
    #[serde(default)]
    external_id: String,
    #[serde(default)]
    task: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    value: u64,
    #[serde(default)]
    solved: bool,
    #[serde(default)]
    solved_by_me: bool,
    #[serde(default)]
    files: Vec<FileEntry>,
    #[serde(default)]
    prompt_sha: String,
    #[serde(default)]
    prompt_rev: Option<u64>,
    #[serde(default)]
    version: u64,
    #[serde(default)]
    last_synced_ms: u64,
    #[serde(default)]
    last_poll_ms: u64,
    #[serde(default)]
    solved_ms: Option<u64>,
    #[serde(default)]
    verify_pending: bool,
    #[serde(default)]
    solves_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blood: Option<Value>,
    #[serde(default)]
    source_url: String,
    /// 平台侧原始 checkpoint 编号（桥接详情里的 external_id；缺省回落 external_id）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    checkpoint_id: String,
    /// 平台确认已解出的 flag 与验证证据（来自已解出账本/蜂群同步/提交回执）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    solved_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    is_duplicate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    submit_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct SyncState {
    #[serde(default = "state_schema")]
    schema: String,
    #[serde(default)]
    contest: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    last_synced_ms: u64,
    #[serde(default)]
    last_poll_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
    #[serde(default)]
    tasks: BTreeMap<String, TaskState>,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA.into(),
            contest: String::new(),
            kind: String::new(),
            base_url: String::new(),
            last_synced_ms: 0,
            last_poll_ms: 0,
            last_error: None,
            tasks: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
struct Counters {
    fetched: u64,
    created: u64,
    updated: u64,
    files_downloaded: u64,
    files_skipped: u64,
    files_imported: u64,
    bytes: u64,
}

struct ChallengeMeta {
    external_id: String,
    task: String,
    title: String,
    category: String,
    value: u64,
    kind_type: String,
    description_html: String,
    description_text: String,
    connection_info: String,
    hints: Value,
    tags: Value,
    file_names: Vec<String>,
}

struct PreparedFile {
    url: String,
    source_name: String,
    name: String,
    source_sha: String,
}

// ---------------------------------------------------------------------------
// 路径与配置
// ---------------------------------------------------------------------------

fn config_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("platform.json")
}

fn platform_dir(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("platform")
}

fn state_path(layout: &Layout, contest: &str) -> PathBuf {
    platform_dir(layout).join(format!("state-{contest}.json"))
}

fn archive_dir(layout: &Layout, contest: &str) -> PathBuf {
    platform_dir(layout).join("archive").join(contest)
}

fn token_path(secret_dir: &Path) -> PathBuf {
    secret_dir.join(TOKEN_FILE)
}

fn swarm_env_path(layout: &Layout) -> PathBuf {
    layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join(".env")
}

fn plain_path(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

fn validate_base_url(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.len() > 500 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("平台地址不能包含空白或控制字符".into());
    }
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .ok_or_else(|| "平台地址必须是 http:// 或 https:// 开头的绝对地址".to_string())?;
    if rest.is_empty() || rest.contains(['@', '?', '#', '\\']) {
        return Err("平台地址不能包含凭据、查询串或片段".into());
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() {
        return Err("平台地址缺少主机名".into());
    }
    let host = match authority.rsplit_once(':') {
        Some((h, p)) => {
            if !p.parse::<u16>().is_ok_and(|n| n > 0) {
                return Err("平台地址端口无效".into());
            }
            h
        }
        None => authority,
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("平台地址主机名无效".into());
    }
    Ok(s.trim_end_matches('/').to_string())
}

fn load_config(layout: &Layout) -> Config {
    let mut out = Config::default();
    let Some(v) = store::read_json(&config_path(layout)) else {
        return out;
    };
    if let Some(kind) = v.get("kind").and_then(Value::as_str) {
        match kind {
            "ctfd" => out.kind = "ctfd".into(),
            "chunqiu" => out.kind = "chunqiu".into(),
            _ => {}
        }
    }
    if let Some(url) = v.get("base_url").and_then(Value::as_str)
        && let Ok(clean) = validate_base_url(url)
    {
        out.base_url = clean;
    }
    if let Some(c) = v.get("contest").and_then(Value::as_str)
        && valid_id(c)
    {
        out.contest = c.to_string();
    }
    out.auto_sync = v.get("auto_sync").and_then(Value::as_bool).unwrap_or(false);
    out.swarm_direct = v
        .get("swarm_direct")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    out.last_sync_ms = v.get("last_sync_ms").and_then(Value::as_u64).unwrap_or(0);
    out.last_error = v
        .get("last_error")
        .and_then(Value::as_str)
        .map(|s| store::truncate_chars(s, 300));
    out.last_run = v.get("last_run").filter(|x| x.is_object()).cloned();
    out.auto_ingest = v.get("auto_ingest").filter(|x| x.is_object()).cloned();
    out.swarm_solved_path = v
        .get("swarm_solved_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.len() <= 500 && !s.chars().any(|c| c.is_control()))
        .unwrap_or("")
        .to_string();
    out.updated_ms = v.get("updated_ms").and_then(Value::as_u64).unwrap_or(0);
    out
}

/// 自动轮询开关：仅 CTFd 已配置地址且勾选 auto_sync 时启用，供 auto_tick 定时刷新平台已解状态。
pub fn auto_sync_enabled(layout: &Layout) -> bool {
    let cfg = load_config(layout);
    (cfg.auto_sync && cfg.kind == "ctfd" && !cfg.base_url.is_empty())
        || status::auto_sync_any(layout)
}

fn write_config(layout: &Layout, cfg: &Config) -> ccb_archive::Result<()> {
    let value = json!({
        "schema": CONFIG_SCHEMA,
        "kind": cfg.kind,
        "base_url": cfg.base_url,
        "contest": cfg.contest,
        "auto_sync": cfg.auto_sync,
        "swarm_direct": cfg.swarm_direct,
        "last_sync_ms": cfg.last_sync_ms,
        "last_error": cfg.last_error,
        "last_run": cfg.last_run,
        "auto_ingest": cfg.auto_ingest,
        "swarm_solved_path": cfg.swarm_solved_path,
        "updated_ms": cfg.updated_ms,
    });
    store::write_json(&config_path(layout), &value)
}

fn set_last_error(host: &tools::Host, msg: &str, token: &str) -> ccb_archive::Result<()> {
    let mut cfg = load_config(host.layout);
    cfg.last_error = Some(store::truncate_chars(&redact(msg, token), 300));
    cfg.updated_ms = store::now_ms();
    write_config(host.layout, &cfg)
}

fn config_view(cfg: &Config, secret_dir: &Path, layout: &Layout) -> Value {
    let saved = has_token(secret_dir);
    let direct = cfg.kind == "ctfd" && cfg.swarm_direct && saved;
    let facts = legacy_sync_facts(cfg, store::now_ms());
    let mut view = json!({
        "kind": if cfg.kind.is_empty() { "none" } else { cfg.kind.as_str() },
        "base_url": cfg.base_url,
        "has_token": saved,
        "token_saved": saved,
        "contest": cfg.contest,
        "auto_sync": cfg.auto_sync,
        "swarm_direct": direct,
        "last_sync_ms": cfg.last_sync_ms,
        "last_error": cfg.last_error,
        "auto_ingest": cfg.auto_ingest,
        "updated_ms": cfg.updated_ms,
        "supported": cfg.kind != "chunqiu",
        "swarm_env_path": plain_path(&swarm_env_path(layout)),
    });
    merge_sync_facts(&mut view, &facts);
    view
}

/// 旧全局配置切换平台目标时不得沿用上一目标的同步成功时间/运行记录。
fn reset_legacy_sync_history(cfg: &mut Config) {
    cfg.last_sync_ms = 0;
    cfg.last_error = None;
    cfg.last_run = None;
    cfg.auto_ingest = None;
}

// ---------------------------------------------------------------------------
// DPAPI 令牌：只存密文，任何返回/错误/状态都不含明文
// ---------------------------------------------------------------------------

fn has_token(secret_dir: &Path) -> bool {
    token_path(secret_dir).is_file()
}

fn check_token(token: &str) -> Result<(), String> {
    if token.len() < 8
        || token.len() > 512
        || token.trim() != token
        || token.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("平台令牌需为 8–512 个非空白字符".into());
    }
    Ok(())
}

fn save_token(secret_dir: &Path, token: &str) -> Result<(), String> {
    let blob = ccb_win_platform::protect(token.as_bytes())
        .map_err(|e| format!("平台令牌加密失败：{e}"))?;
    fs::create_dir_all(secret_dir).map_err(|e| format!("无法创建凭据目录：{e}"))?;
    let path = token_path(secret_dir);
    let tmp = secret_dir.join(format!("platform-token.bin.tmp-{}", std::process::id()));
    fs::write(&tmp, &blob).map_err(|e| format!("无法写入平台令牌临时文件：{e}"))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法保存平台令牌：{e}"));
    }
    Ok(())
}

fn clear_token_file(secret_dir: &Path) -> Result<bool, String> {
    match fs::remove_file(token_path(secret_dir)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("无法删除平台令牌：{e}")),
    }
}

fn load_token(secret_dir: &Path) -> Result<String, String> {
    let path = token_path(secret_dir);
    if !path.is_file() {
        return Err("尚未保存平台令牌，请先配置".into());
    }
    let blob = fs::read(&path).map_err(|_| "无法读取平台令牌文件".to_string())?;
    let plain = ccb_win_platform::unprotect(&blob)
        .map_err(|e| format!("平台令牌无法解密（请重新保存）：{e}"))?;
    let token = String::from_utf8(plain).map_err(|_| "平台令牌编码无效".to_string())?;
    check_token(&token)?;
    Ok(token)
}

fn redact(text: &str, token: &str) -> String {
    let mut out = if token.is_empty() {
        text.to_string()
    } else {
        text.replace(token, "***")
    };
    if out.chars().count() > 300 {
        out = store::truncate_chars(&out, 300);
    }
    out
}

// ---------------------------------------------------------------------------
// 蜂群 .env：保留注释、空行、未知键与行尾风格
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct EnvLine {
    text: String,
    ending: String,
}

#[derive(Clone, Debug)]
struct EnvDoc {
    lines: Vec<EnvLine>,
    newline: String,
}

fn env_parse_pair(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    let (key, rest) = trimmed.split_once('=')?;
    let key = key.trim();
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return None;
    }
    let mut value = rest.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value = &value[1..value.len() - 1];
    }
    Some((key.to_string(), value.to_string()))
}

impl EnvDoc {
    fn parse(text: &str) -> EnvDoc {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut lines = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            match rest.find('\n') {
                Some(i) => {
                    let raw = &rest[..i];
                    let (line, ending) = match raw.strip_suffix('\r') {
                        Some(stripped) => (stripped, "\r\n"),
                        None => (raw, "\n"),
                    };
                    lines.push(EnvLine {
                        text: line.to_string(),
                        ending: ending.to_string(),
                    });
                    rest = &rest[i + 1..];
                }
                None => {
                    lines.push(EnvLine {
                        text: rest.to_string(),
                        ending: String::new(),
                    });
                    rest = "";
                }
            }
        }
        EnvDoc {
            lines,
            newline: newline.to_string(),
        }
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            out.push_str(&line.text);
            out.push_str(&line.ending);
        }
        out
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        let new_text = format!("{key}={value}");
        let mut changed = false;
        let mut found = false;
        for line in &mut self.lines {
            if let Some((k, _)) = env_parse_pair(&line.text)
                && k == key
            {
                found = true;
                if line.text != new_text {
                    line.text.clone_from(&new_text);
                    changed = true;
                }
            }
        }
        if !found {
            if let Some(last) = self.lines.last_mut()
                && last.ending.is_empty()
            {
                last.ending.clone_from(&self.newline);
            }
            self.lines.push(EnvLine {
                text: new_text,
                ending: self.newline.clone(),
            });
            changed = true;
        }
        changed
    }

    fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines
            .retain(|line| !matches!(env_parse_pair(&line.text), Some((k, _)) if k == key));
        self.lines.len() != before
    }
}

fn read_swarm_env(layout: &Layout) -> Result<(PathBuf, bool, EnvDoc), String> {
    let env = swarm_env_path(layout);
    let existed = env.is_file();
    let text = if existed {
        fs::read_to_string(&env).map_err(|e| format!("无法读取蜂群 .env：{e}"))?
    } else {
        let example = env.with_file_name(".env.example");
        match fs::read_to_string(&example) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("无法读取蜂群 .env.example：{e}")),
        }
    };
    Ok((env, existed, EnvDoc::parse(&text)))
}

fn write_swarm_env(env: &Path, doc: &EnvDoc) -> Result<(), String> {
    let parent = env.parent().ok_or("蜂群 .env 路径无效")?;
    fs::create_dir_all(parent).map_err(|e| format!("无法创建蜂群配置目录：{e}"))?;
    let text = doc.render();
    let tmp = env.with_file_name(format!(
        ".env.ccb-platform-tmp-{}-{}",
        std::process::id(),
        store::next_seq()
    ));
    fs::write(&tmp, text.as_bytes()).map_err(|e| format!("无法写入蜂群 .env 临时文件：{e}"))?;
    if let Err(e) = fs::rename(&tmp, env) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法保存蜂群 .env：{e}"));
    }
    Ok(())
}

fn apply_swarm_env(layout: &Layout, base_url: &str, token: &str) -> Result<bool, String> {
    let (env, existed, mut doc) = read_swarm_env(layout)?;
    let mut changed = doc.set("CTFD_URL", base_url);
    changed |= doc.set("CTFD_TOKEN", token);
    if changed || !existed {
        write_swarm_env(&env, &doc)?;
        return Ok(true);
    }
    Ok(false)
}

fn clear_swarm_env(layout: &Layout) -> Result<Vec<String>, String> {
    let env = swarm_env_path(layout);
    if !env.is_file() {
        return Ok(vec![]);
    }
    let text = fs::read_to_string(&env).map_err(|e| format!("无法读取蜂群 .env：{e}"))?;
    let mut doc = EnvDoc::parse(&text);
    let mut removed = Vec::new();
    for key in ["CTFD_URL", "CTFD_TOKEN"] {
        if doc.remove(key) {
            removed.push(key.to_string());
        }
    }
    if !removed.is_empty() {
        write_swarm_env(&env, &doc)?;
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// 状态读写
// ---------------------------------------------------------------------------

type StateCache = HashMap<PathBuf, (Option<SystemTime>, u64, SyncState)>;

fn state_cache() -> &'static Mutex<StateCache> {
    static CACHE: OnceLock<Mutex<StateCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn state_stamp(path: &Path) -> (Option<SystemTime>, u64) {
    match fs::metadata(path) {
        Ok(meta) => (meta.modified().ok(), meta.len()),
        Err(_) => (None, 0),
    }
}

/// 平台状态（含每道题门禁/健康/血位）常驻内存单一真值：按文件戳校验缓存，
/// 本进程写入即刷新缓存；文件被外部修改或删除时自动回落读盘/默认值。
fn load_state(layout: &Layout, contest: &str) -> SyncState {
    let path = state_path(layout, contest);
    let stamp = state_stamp(&path);
    if let Ok(cache) = state_cache().lock()
        && let Some((mtime, len, value)) = cache.get(&path)
        && *mtime == stamp.0
        && *len == stamp.1
    {
        return value.clone();
    }
    let Some(v) = store::read_json(&path) else {
        return SyncState {
            contest: contest.to_string(),
            ..Default::default()
        };
    };
    let mut state: SyncState = serde_json::from_value(v).unwrap_or_default();
    state.schema = STATE_SCHEMA.into();
    state.contest = contest.to_string();
    for (key, task) in state.tasks.iter_mut() {
        if task.external_id.is_empty() {
            task.external_id = key.clone();
        }
        if task.task.is_empty() {
            task.task = task_id_for(&task.external_id);
        }
    }
    if let Ok(mut cache) = state_cache().lock() {
        cache.insert(path, (stamp.0, stamp.1, state.clone()));
    }
    state
}

fn save_state(layout: &Layout, state: &SyncState) -> ccb_archive::Result<()> {
    let mut out = state.clone();
    out.schema = STATE_SCHEMA.into();
    let value = serde_json::to_value(&out)?;
    let path = state_path(layout, &out.contest);
    store::write_json(&path, &value)?;
    let stamp = state_stamp(&path);
    if let Ok(mut cache) = state_cache().lock() {
        cache.insert(path, (stamp.0, stamp.1, out));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP 与 CTFd 响应解析
// ---------------------------------------------------------------------------

fn headers_for(auth: &str) -> [(&str, &str); 3] {
    [
        ("Authorization", auth),
        ("Accept", "application/json"),
        ("Content-Type", "application/json"),
    ]
}

fn ctfd_json_get(
    url: &str,
    headers: &[(&str, &str)],
    token: &str,
    timeout_ms: u32,
) -> Result<Value, String> {
    let reply = ccb_win_platform::http("GET", url, headers, None, timeout_ms)
        .map_err(|e| format!("无法连接平台：{}", redact(&e.to_string(), token)))?;
    if reply.status != 200 {
        let retry = if reply.retry_after_ms > 0 {
            format!(" RETRY_AFTER_MS={}", reply.retry_after_ms)
        } else {
            String::new()
        };
        return Err(format!(
            "平台返回 HTTP {}（请检查平台地址与令牌权限）{}",
            reply.status, retry
        ));
    }
    let body: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| "平台返回的不是 JSON（请检查地址或令牌是否生效）".to_string())?;
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        let detail = body
            .get("errors")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("；")
            })
            .unwrap_or_default();
        let msg = if detail.trim().is_empty() {
            "平台返回 success=false".to_string()
        } else {
            format!("平台返回失败：{}", store::truncate_chars(&detail, 120))
        };
        return Err(redact(&msg, token));
    }
    Ok(body)
}

fn fetch_challenges(base: &str, token: &str, timeout_ms: u32) -> Result<Vec<Value>, String> {
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let mut all = Vec::new();
    for page in 1..=MAX_PAGES {
        let url = format!("{base}/api/v1/challenges?per_page={PAGE_SIZE}&page={page}");
        let body = ctfd_json_get(&url, &headers, token, timeout_ms)?;
        let items = body
            .get("data")
            .and_then(|d| {
                d.as_array()
                    .or_else(|| d.get("challenges").and_then(Value::as_array))
            })
            .cloned()
            .unwrap_or_default();
        let n = items.len();
        all.extend(items);
        if n < PAGE_SIZE {
            break;
        }
    }
    Ok(all)
}

fn fetch_detail(base: &str, token: &str, external_id: &str) -> Result<Value, String> {
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let url = format!("{base}/api/v1/challenges/{external_id}");
    let body = ctfd_json_get(&url, &headers, token, GET_TIMEOUT_MS)?;
    body.get("data")
        .filter(|d| d.is_object())
        .cloned()
        .ok_or_else(|| "题目详情响应缺少 data".to_string())
}

fn fetch_my_solves(base: &str, token: &str) -> Option<HashSet<String>> {
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let url = format!("{base}/api/v1/users/me/solves?per_page={PAGE_SIZE}");
    let reply = ccb_win_platform::http("GET", &url, &headers, None, 8000).ok()?;
    if reply.status != 200 {
        return None;
    }
    let body: Value = serde_json::from_slice(&reply.body).ok()?;
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let data = body.get("data")?;
    let rows = data
        .as_array()
        .or_else(|| data.get("solves").and_then(Value::as_array))?;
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
    Some(out)
}

fn solved_flag(obj: &Value, id: &str, solved_ids: Option<&HashSet<String>>) -> Option<bool> {
    let direct = obj
        .get("solved_by_me")
        .and_then(Value::as_bool)
        .or_else(|| obj.get("solved").and_then(Value::as_bool));
    match (direct, solved_ids) {
        (Some(true), _) => Some(true),
        (Some(false), Some(set)) if set.contains(id) => Some(true),
        (Some(value), _) => Some(value),
        (None, Some(set)) => Some(set.contains(id)),
        (None, None) => None,
    }
}

fn id_string(value: &Value) -> Option<String> {
    match value.get("id")? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn valid_external_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn normalize_external_id(id: &str) -> String {
    id.to_ascii_lowercase()
}

fn task_id_for(external_id: &str) -> String {
    format!("ctfd-{}", normalize_external_id(external_id))
}

fn value_u64(value: &Value) -> u64 {
    value
        .get("value")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)))
        .unwrap_or(0)
}

fn object_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn clean_text(text: &str, max_chars: usize) -> String {
    let no_ctrl: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let joined = no_ctrl.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = joined.chars().take(max_chars).collect();
    while out.len() > 600 {
        out.pop();
    }
    out
}

fn clean_title(text: &str, external_id: &str) -> String {
    let title = clean_text(text, 160);
    if title.is_empty() {
        format!("题目 {external_id}")
    } else {
        title
    }
}

fn clean_category(text: &str) -> String {
    let category = clean_text(text, 80);
    if category.is_empty() {
        "misc".into()
    } else {
        category
    }
}

fn ext_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        _ => a.cmp(b),
    }
}

// ---------------------------------------------------------------------------
// 文本与文件名处理
// ---------------------------------------------------------------------------

fn decode_entities(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '&'
            && let Some(rel) = chars[i..]
                .iter()
                .position(|&c| c == ';')
                .filter(|&p| p > 1 && p <= 10)
        {
            let ent: String = chars[i + 1..i + rel].iter().collect();
            let mut rep: Option<String> = match ent.as_str() {
                "amp" => Some("&".into()),
                "lt" => Some("<".into()),
                "gt" => Some(">".into()),
                "quot" => Some("\"".into()),
                "apos" => Some("'".into()),
                "nbsp" => Some(" ".into()),
                _ => None,
            };
            if rep.is_none() {
                if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    rep = u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string());
                } else if let Some(dec) = ent.strip_prefix('#') {
                    rep = dec
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string());
                }
            }
            if let Some(replacement) = rep {
                out.push_str(&replacement);
                i += rel + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < html.len() {
        if bytes[i] == b'<'
            && let Some(rel) = lower[i..].find('>')
        {
            let end = i + rel + 1;
            let tag = &lower[i + 1..end - 1];
            let closing = tag.starts_with('/');
            let name = tag
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if matches!(name, "script" | "style") && !closing {
                if let Some(close_rel) = lower[end..].find(&format!("</{name}")) {
                    if let Some(gt) = lower[end + close_rel..].find('>') {
                        i = end + close_rel + gt + 1;
                    } else {
                        i = html.len();
                    }
                } else {
                    i = html.len();
                }
                continue;
            }
            if matches!(
                name,
                "br" | "p"
                    | "div"
                    | "li"
                    | "tr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "section"
                    | "article"
            ) && !out.ends_with('\n')
            {
                out.push('\n');
            }
            i = end;
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = decode_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
        } else {
            lines.push(trimmed.to_string());
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 < bytes.len()
                && let (Some(a), Some(b)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                )
            {
                out.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
            return Err("附件文件名 URL 编码无效".into());
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "附件文件名编码无效".to_string())
}

fn url_path_only(url: &str) -> &str {
    let without_frag = url.split('#').next().unwrap_or(url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    if let Some(rest) = without_query
        .strip_prefix("https://")
        .or_else(|| without_query.strip_prefix("http://"))
    {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "/",
        }
    } else {
        without_query
    }
}

fn truncate_filename(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .filter(|e| e.chars().count() <= 12)
        .unwrap_or_default();
    let stem: String = name
        .chars()
        .take(max_chars.saturating_sub(ext.chars().count()))
        .collect();
    format!("{stem}{ext}")
}

fn safe_attachment_names(
    raw_url: &str,
    explicit: Option<&str>,
) -> Result<(String, String), String> {
    let path = url_path_only(raw_url);
    let decoded = percent_decode(path)?;
    if decoded.chars().any(char::is_control) {
        return Err("附件文件名含控制字符".into());
    }
    if decoded.contains(':') {
        return Err("附件文件名不合法".into());
    }
    let segments: Vec<&str> = decoded.split(['/', '\\']).collect();
    if segments.contains(&"..") {
        return Err("附件路径含目录穿越".into());
    }
    let raw_name = if let Some(name) = explicit.filter(|n| !n.trim().is_empty()) {
        if name.chars().any(char::is_control) || name.contains(['/', '\\', ':']) {
            return Err("附件文件名不合法".into());
        }
        if name == "." || name == ".." {
            return Err("附件路径含目录穿越".into());
        }
        name.to_string()
    } else {
        segments
            .iter()
            .rev()
            .find(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| "附件缺少文件名".to_string())?
    };
    if raw_name == "." || raw_name == ".." {
        return Err("附件文件名不合法".into());
    }
    let mut cleaned: String = raw_name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if cleaned.trim().is_empty() || cleaned == "." || cleaned == ".." {
        return Err("附件文件名不合法".into());
    }
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        cleaned = format!("_{cleaned}");
    }
    let cleaned = truncate_filename(&cleaned, 100);
    Ok((raw_name, cleaned))
}

fn add_suffix(name: &str, n: u32) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let ext = path.extension().and_then(|e| e.to_str());
    match ext {
        Some(ext) => format!("{stem}-{n}.{ext}"),
        None => format!("{stem}-{n}"),
    }
}

fn validate_download_url(url: &str) -> Result<(), String> {
    if url.len() > 4096 {
        return Err("附件地址过长".into());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("附件地址含空白或控制字符".into());
    }
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return Err("附件地址必须是 http(s) 绝对地址".into());
    };
    if rest.is_empty() || rest.contains('#') {
        return Err("附件地址无效".into());
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err("附件地址不能包含凭据".into());
    }
    let host = match authority.rsplit_once(':') {
        Some((h, p)) => {
            if !p.parse::<u16>().is_ok_and(|n| n > 0) {
                return Err("附件地址端口无效".into());
            }
            h
        }
        None => authority,
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("附件地址主机名无效".into());
    }
    Ok(())
}

fn resolve_file_url(base: &str, raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("附件地址无效".into());
    }
    let url = if raw.starts_with("https://") || raw.starts_with("http://") {
        raw.to_string()
    } else if let Some(rest) = raw.strip_prefix("//") {
        let scheme = if base.starts_with("https://") {
            "https:"
        } else {
            "http:"
        };
        format!("{scheme}{rest}")
    } else if raw.starts_with('/') {
        format!("{base}{raw}")
    } else {
        format!("{base}/{raw}")
    };
    validate_download_url(&url)?;
    Ok(url)
}

fn file_ref(item: &Value) -> Result<(String, Option<String>), String> {
    if let Some(s) = item.as_str() {
        if s.trim().is_empty() {
            return Err("附件地址为空".into());
        }
        return Ok((s.to_string(), None));
    }
    if let Some(obj) = item.as_object() {
        let url = obj
            .get("url")
            .or_else(|| obj.get("download_url"))
            .and_then(Value::as_str)
            .ok_or_else(|| "附件条目缺少地址".to_string())?;
        let name = obj
            .get("name")
            .or_else(|| obj.get("filename"))
            .and_then(Value::as_str)
            .map(str::to_string);
        return Ok((url.to_string(), name));
    }
    Err("附件条目格式无效".into())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取下载文件：{e}"))?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("无法读取下载文件：{e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

struct Downloaded {
    bytes: u64,
    sha256: String,
}

fn download_attachment(
    url: &str,
    dest: &Path,
    max_bytes: u64,
    token: &str,
) -> Result<Downloaded, String> {
    let auth = format!("Token {token}");
    let mut headers = vec![("Accept", "*/*")];
    if !token.trim().is_empty() {
        headers.push(("Authorization", auth.as_str()));
    }
    let reply = ccb_win_platform::download_to_file(
        "GET",
        url,
        &headers,
        dest,
        max_bytes,
        DOWNLOAD_TIMEOUT_MS,
    )
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidData && e.to_string().contains("上限") {
            "附件超过大小上限".to_string()
        } else {
            format!("附件下载失败：{e}")
        }
    })?;
    if reply.status != 200 {
        let _ = fs::remove_file(dest);
        return Err(format!("附件下载返回 HTTP {}", reply.status));
    }
    let (sha256, bytes) = sha256_file(dest)?;
    if bytes != reply.bytes {
        return Err("附件下载字节数不一致".into());
    }
    Ok(Downloaded { bytes, sha256 })
}

fn hints_lines(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|hint| {
                    if let Some(s) = hint.as_str() {
                        return Some(s.to_string());
                    }
                    let content = hint.get("content").and_then(Value::as_str)?;
                    Some(match hint.get("cost").and_then(Value::as_u64) {
                        Some(cost) => format!("{content}（{cost} 分）"),
                        None => content.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tags_lines(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|tag| {
                    if let Some(s) = tag.as_str() {
                        Some(s.to_string())
                    } else {
                        tag.get("value")
                            .or_else(|| tag.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn build_prompt_md(meta: &ChallengeMeta, source_url: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", meta.title));
    out.push_str(&format!(
        "- 题号：{}\n- 平台题目 ID：{}\n- 分类：{}\n- 分值：{}\n- 类型：{}\n- 来源 URL：{}\n\n",
        meta.task, meta.external_id, meta.category, meta.value, meta.kind_type, source_url
    ));
    out.push_str("## 题目描述（原始 HTML）\n\n");
    out.push_str(&meta.description_html);
    out.push_str("\n\n");
    out.push_str("## 题目描述（纯文本）\n\n");
    out.push_str(&meta.description_text);
    out.push_str("\n\n");
    out.push_str("## 连接信息\n\n");
    if meta.connection_info.trim().is_empty() {
        out.push_str("（无）\n\n");
    } else {
        out.push_str(&meta.connection_info);
        out.push_str("\n\n");
    }
    out.push_str("## Hints\n\n");
    let hints = hints_lines(&meta.hints);
    if hints.is_empty() {
        out.push_str("（无）\n\n");
    } else {
        for hint in hints {
            out.push_str(&format!("- {hint}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Tags\n\n");
    let tags = tags_lines(&meta.tags);
    if tags.is_empty() {
        out.push_str("（无）\n\n");
    } else {
        out.push_str(&tags.join("、"));
        out.push_str("\n\n");
    }
    out.push_str("## 附件\n\n");
    if meta.file_names.is_empty() {
        out.push_str("（无）\n");
    } else {
        for name in &meta.file_names {
            out.push_str(&format!("- `{name}`\n"));
        }
    }
    out
}

fn build_readme_md(
    meta: &ChallengeMeta,
    source_url: &str,
    synced_ms: u64,
    files: &[FileEntry],
) -> String {
    let mut out = build_prompt_md(meta, source_url);
    out.push_str(&format!(
        "\n- 同步时间（Unix 毫秒）：{synced_ms}\n\n## 附件清单（含 SHA-256 与字节数）\n\n"
    ));
    if files.is_empty() {
        out.push_str("（无）\n");
    } else {
        for file in files {
            let rev = file
                .imported_rev
                .map(|r| format!("r{r}"))
                .unwrap_or_else(|| "未归档".into());
            out.push_str(&format!(
                "- `{}`：{} 字节，SHA-256 `{}`，归档修订 {}，下载时间（Unix 毫秒）{}\n",
                file.name, file.bytes, file.sha256, rev, file.downloaded_ms
            ));
        }
    }
    out
}

fn task_summary(task: &TaskState) -> Value {
    json!({
        "external_id": task.external_id,
        "task": task.task,
        "title": task.title,
        "category": task.category,
        "value": task.value,
        "solved": task.solved,
        "solved_by_me": task.solved_by_me,
        "solved_ms": task.solved_ms,
        "synced_ms": task.last_synced_ms,
        "file_count": task.files.len(),
        "prompt_rev": task.prompt_rev,
        "version": task.version,
        "last_poll_ms": task.last_poll_ms,
        "verify_pending": task.verify_pending,
        "solves_count": task.solves_count,
        "blood": task.blood,
        "error": task.error,
        "checkpoint_id": task.checkpoint_id,
        "flag": task.flag,
        "solved_by": task.solved_by,
        "verified_at": task.verified_at,
        "is_duplicate": task.is_duplicate,
        "submit_url": task.submit_url,
    })
}

fn state_tasks_sorted(state: &SyncState) -> Vec<&TaskState> {
    let mut rows: Vec<&TaskState> = state.tasks.values().collect();
    rows.sort_by(|a, b| ext_cmp(&a.external_id, &b.external_id));
    rows
}

// ---------------------------------------------------------------------------
// op: platform-info
// ---------------------------------------------------------------------------

/// 只读平台配置快照（不打开档案工作区、不抢工作区互斥锁）。
/// 用于 `automation-status` 等可能运行在桌面进程/归档后台之外的只读状态查询。
pub fn config_status(host: &tools::Host) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    Ok(json!({
        "ok": true,
        "config": config_view(&cfg, host.secret_dir, host.layout),
    }))
}

pub fn info(host: &tools::Host) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    let mut tasks = Vec::new();
    let mut challenges = 0u64;
    let mut solved = 0u64;
    let mut files = 0u64;
    let mut bytes = 0u64;
    if cfg.kind == "ctfd" {
        let state = load_state(host.layout, &cfg.contest);
        for task in state_tasks_sorted(&state) {
            challenges += 1;
            if task.solved {
                solved += 1;
            }
            files += task.files.len() as u64;
            bytes += task.files.iter().map(|f| f.bytes).sum::<u64>();
            tasks.push(task_summary(task));
        }
    }
    let facts = legacy_sync_facts(&cfg, store::now_ms());
    Ok(json!({
        "ok": true,
        "config": config_view(&cfg, host.secret_dir, host.layout),
        "sync_facts": facts,
        "last_run": cfg.last_run.clone().unwrap_or(Value::Null),
        "tasks": tasks,
        "counts": {
            "challenges": challenges,
            "solved": solved,
            "files": files,
            "bytes": bytes,
        },
    }))
}

pub fn info_with_payload(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    if let Some(v) = status::info_for_contest(host, payload)? {
        return Ok(v);
    }
    info(host)
}

// ---------------------------------------------------------------------------
// op: platform-test
// ---------------------------------------------------------------------------

pub fn test(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    if let Some(v) = status::test_precheck(payload) {
        return Ok(v);
    }
    let started = Instant::now();
    let cfg = load_config(host.layout);
    let base_result: Result<String, String> = match payload.get("base_url") {
        Some(Value::String(s)) if !s.trim().is_empty() => validate_base_url(s.trim()),
        None | Some(Value::Null) | Some(Value::String(_)) => {
            if cfg.base_url.is_empty() {
                Err("请先保存平台地址或填写测试地址".into())
            } else if cfg.kind == "chunqiu" {
                Err("春秋页面暂不可访问，适配待实机，暂不支持测试".into())
            } else {
                Ok(cfg.base_url.clone())
            }
        }
        Some(_) => Err("base_url 必须是字符串".into()),
    };
    let base = match base_result {
        Ok(base) => base,
        Err(message) => {
            return Ok(json!({
                "ok": false,
                "message": message,
                "challenge_count": 0,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            }));
        }
    };
    let token_result: Result<String, String> = match payload.get("token") {
        Some(Value::String(s)) if !s.is_empty() => check_token(s).map(|_| s.clone()),
        None | Some(Value::Null) | Some(Value::String(_)) => {
            if cfg.kind == "chunqiu" {
                Err("春秋页面暂不可访问，适配待实机，暂不支持测试".into())
            } else {
                load_token(host.secret_dir)
            }
        }
        Some(_) => Err("token 必须是字符串".into()),
    };
    let token = match token_result {
        Ok(token) => token,
        Err(message) => {
            return Ok(json!({
                "ok": false,
                "message": message,
                "challenge_count": 0,
                "elapsed_ms": started.elapsed().as_millis() as u64,
            }));
        }
    };
    let result = fetch_challenges(&base, &token, TEST_TIMEOUT_MS);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(items) => Ok(json!({
            "ok": true,
            "message": format!("连接成功，读取到 {} 道可见题目", items.len()),
            "challenge_count": items.len(),
            "elapsed_ms": elapsed_ms,
        })),
        Err(error) => Ok(json!({
            "ok": false,
            "message": redact(&error, &token),
            "challenge_count": 0,
            "elapsed_ms": elapsed_ms,
        })),
    }
}

// ---------------------------------------------------------------------------
// op: platform-save / platform-apply-swarm / platform-clear-swarm
// ---------------------------------------------------------------------------

pub fn save(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    if let Some(v) = status::save_binding(host, payload)? {
        return Ok(v);
    }
    let existing = load_config(host.layout);
    let kind = match payload.get("kind") {
        None | Some(Value::Null) => {
            if existing.kind == "ctfd" || existing.kind == "chunqiu" {
                existing.kind.clone()
            } else if payload
                .get("base_url")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                "ctfd".into()
            } else {
                "none".into()
            }
        }
        Some(value) => {
            let text = value
                .as_str()
                .ok_or("kind 必须是字符串")?
                .trim()
                .to_ascii_lowercase();
            match text.as_str() {
                "ctfd" | "none" | "chunqiu" => text,
                _ => return Err("kind 只支持 ctfd、none 或 chunqiu".into()),
            }
        }
    };
    let base_url = match payload.get("base_url") {
        None | Some(Value::Null) => existing.base_url.clone(),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                if kind == "none" {
                    existing.base_url.clone()
                } else {
                    return Err("缺少必填参数：base_url".into());
                }
            } else {
                validate_base_url(s.trim())?
            }
        }
        Some(_) => return Err("base_url 必须是字符串".into()),
    };
    if (kind == "ctfd" || kind == "chunqiu") && base_url.is_empty() {
        return Err("缺少必填参数：base_url".into());
    }
    let contest = match payload.get("contest") {
        None | Some(Value::Null) => existing.contest.clone(),
        Some(Value::String(s)) => {
            let c = s.trim();
            if !valid_id(c) {
                return Err("赛事编号需为小写英文、数字、短横线或下划线（≤48 字符）".into());
            }
            c.to_string()
        }
        Some(_) => return Err("contest 必须是字符串".into()),
    };
    let auto_sync = match payload.get("auto_sync") {
        None | Some(Value::Null) => existing.auto_sync,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("auto_sync 必须是布尔值".into()),
    };
    let apply_swarm = match payload.get("apply_swarm") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("apply_swarm 必须是布尔值".into()),
    };
    let clear_token_req = match payload.get("clear_token") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("clear_token 必须是布尔值".into()),
    };
    let new_token = match payload.get("token") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.is_empty() {
                if clear_token_req {
                    None
                } else {
                    return Err("令牌不能为空".into());
                }
            } else {
                check_token(s)?;
                Some(s.clone())
            }
        }
        Some(_) => return Err("token 必须是字符串".into()),
    };
    if clear_token_req && new_token.is_some() {
        return Err("不能同时清除并保存令牌".into());
    }
    let mut token_note: Option<String> = None;
    if kind == "ctfd" {
        if clear_token_req {
            clear_token_file(host.secret_dir)?;
            if !existing.contest.is_empty() {
                status::clear_binding_token(host.secret_dir, &existing.contest);
            }
        }
        if let Some(token) = &new_token {
            save_token(host.secret_dir, token)?;
        }
    } else {
        let _ = clear_token_file(host.secret_dir)?;
        if new_token.is_some() {
            token_note = Some("非 CTFd 平台未保存令牌".into());
        }
    }
    let has = kind == "ctfd" && has_token(host.secret_dir);
    // 更换平台目标（类型/地址/赛事）时不得沿用旧目标的同步成功时间与运行记录。
    let target_changed =
        existing.kind != kind || existing.base_url != base_url || existing.contest != contest;
    let cfg = Config {
        kind: kind.clone(),
        base_url: base_url.clone(),
        contest: contest.clone(),
        auto_sync,
        swarm_direct: kind == "ctfd" && apply_swarm,
        last_sync_ms: if target_changed {
            0
        } else {
            existing.last_sync_ms
        },
        last_error: if target_changed {
            None
        } else {
            existing.last_error.clone()
        },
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
        swarm_solved_path: if target_changed {
            String::new()
        } else {
            existing.swarm_solved_path.clone()
        },
        updated_ms: store::now_ms(),
    };
    write_config(host.layout, &cfg)?;
    let mut swarm_updated = false;
    let mut swarm_note: Option<String> = None;
    let mut swarm_error: Option<String> = None;
    if kind == "ctfd" {
        if apply_swarm {
            if has {
                // 配置已落盘；蜂群 .env 写入属于后续应用步骤，失败只结构化报告，不回滚/不误报保存失败。
                match load_token(host.secret_dir) {
                    Ok(token) => match apply_swarm_env(host.layout, &base_url, &token) {
                        Ok(changed) => swarm_updated = changed,
                        Err(error) => {
                            let note = format!("平台配置已保存，但写入蜂群 .env 失败：{error}");
                            swarm_note = Some(note);
                            swarm_error = Some(error);
                        }
                    },
                    Err(error) => {
                        let note =
                            format!("平台配置已保存，但无法读取平台令牌，未写入蜂群 .env：{error}");
                        swarm_note = Some(note);
                        swarm_error = Some(error);
                    }
                }
            } else {
                swarm_note = Some("尚未保存令牌，未写入蜂群 .env".into());
            }
        }
    } else if kind == "chunqiu" {
        swarm_note = Some("春秋页面暂不可访问，适配待实机，暂不支持同步；已仅保存地址占位".into());
    }
    let mut warnings: Vec<String> = Vec::new();
    if let Some(note) = swarm_note.as_ref() {
        warnings.push(note.clone());
    }
    if let Some(note) = token_note.as_ref() {
        warnings.push(note.clone());
    }
    let swarm_note_out = swarm_note.or(token_note);
    let supported = kind != "chunqiu";
    let message = if kind == "chunqiu" {
        Some("春秋页面暂不可访问，适配待实机，暂不支持同步；已仅保存地址占位")
    } else {
        None
    };
    Ok(json!({
        "ok": true,
        "saved": true,
        "config_saved": true,
        "supported": supported,
        "unverified": kind == "chunqiu",
        "message": message,
        "config": config_view(&cfg, host.secret_dir, host.layout),
        "token_saved": has,
        "swarm_env_updated": swarm_updated,
        "swarm_env_error": swarm_error,
        "swarm_env_path": plain_path(&swarm_env_path(host.layout)),
        "swarm_env_note": swarm_note_out,
        "warnings": warnings,
    }))
}

pub fn apply_swarm(host: &tools::Host, _payload: &Value) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    if cfg.kind != "ctfd" {
        return Err("尚未配置 CTFd 平台，请先保存平台配置".into());
    }
    if cfg.base_url.is_empty() {
        return Err("尚未配置平台地址".into());
    }
    let token = load_token(host.secret_dir)?;
    let changed = apply_swarm_env(host.layout, &cfg.base_url, &token)?;
    Ok(json!({
        "ok": true,
        "swarm_env_updated": changed,
        "swarm_env_path": plain_path(&swarm_env_path(host.layout)),
    }))
}

pub fn clear_swarm(host: &tools::Host, _payload: &Value) -> ccb_archive::Result<Value> {
    let removed = clear_swarm_env(host.layout)?;
    Ok(json!({
        "ok": true,
        "swarm_env_updated": !removed.is_empty(),
        "removed": removed,
        "swarm_env_path": plain_path(&swarm_env_path(host.layout)),
    }))
}

// ---------------------------------------------------------------------------
// 公共校验
// ---------------------------------------------------------------------------

fn contest_arg(payload: &Value, cfg: &Config) -> Result<String, String> {
    match payload.get("contest") {
        None | Some(Value::Null) => Ok(cfg.contest.clone()),
        Some(Value::String(s)) => {
            let c = s.trim();
            if !valid_id(c) {
                Err("赛事编号需为小写英文、数字、短横线或下划线（≤48 字符）".into())
            } else {
                Ok(c.to_string())
            }
        }
        Some(_) => Err("contest 必须是字符串".into()),
    }
}

fn bool_arg(payload: &Value, key: &str, default: bool) -> Result<bool, String> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{key} 必须是布尔值")),
    }
}

// ---------------------------------------------------------------------------
// op: platform-sync
// ---------------------------------------------------------------------------

pub fn sync(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    sync_at(host, payload, DEFAULT_LIMITS)
}

fn verify_records(
    ws: &tools::Workspace<'_>,
    contest: &str,
    task: &str,
) -> ccb_archive::Result<Vec<Record>> {
    let v = ws.call("verify", &[contest.to_string(), task.to_string()])?;
    let raw = v.get("records").cloned().ok_or("档案校验结果缺少记录")?;
    serde_json::from_value(raw).map_err(|e| format!("解析档案校验结果失败：{e}").into())
}

fn import_record(
    ws: &tools::Workspace<'_>,
    contest: &str,
    task: &str,
    source: Source,
    path: &Path,
    key: &str,
    rev: u64,
) -> ccb_archive::Result<Record> {
    let src = serde_json::to_value(source)?
        .as_str()
        .unwrap_or_default()
        .to_string();
    let v = ws.call(
        "import",
        &[
            contest.to_string(),
            task.to_string(),
            src,
            path.to_string_lossy().to_string(),
            key.to_string(),
            rev.to_string(),
        ],
    )?;
    let raw = v.get("record").cloned().ok_or("档案导入结果缺少记录")?;
    serde_json::from_value(raw).map_err(|e| format!("解析档案导入结果失败：{e}").into())
}

fn sync_at(host: &tools::Host, payload: &Value, limits: Limits) -> ccb_archive::Result<Value> {
    let started = Instant::now();
    let cfg = load_config(host.layout);
    let contest = contest_arg(payload, &cfg)?;
    let include_files = bool_arg(payload, "include_files", true)?;
    let mark_solved = bool_arg(payload, "mark_solved", true)?;
    let force = bool_arg(payload, "force", false)?;
    let limit = match payload.get("limit") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let n = value.as_u64().ok_or("limit 必须是 1–1000 的整数")?;
            if !(1..=1000).contains(&n) {
                return Err("limit 必须是 1–1000 的整数".into());
            }
            Some(n as usize)
        }
    };
    let cred = match status::ctfd_cred(host, &contest) {
        Ok(c) => c,
        Err(error) => {
            let _ = set_last_error(host, &error, "");
            return Err(error.into());
        }
    };
    let base_url = cred.base_url;
    let token = cred.token;
    let items = match fetch_challenges(&base_url, &token, GET_TIMEOUT_MS) {
        Ok(items) => items,
        Err(error) => {
            let message = redact(&error, &token);
            let _ = set_last_error(host, &message, &token);
            return Err(message.into());
        }
    };
    let total_visible = items.len();
    let items: Vec<Value> = match limit {
        Some(n) => items.into_iter().take(n).collect(),
        None => items,
    };
    let solved_ids = fetch_my_solves(&base_url, &token);

    // 优先通过正在运行的档案后台转发档案操作（后台独占工作区锁；直接 Archive::open 会失败）。
    // 桌面/测试等没有后台的场景，Workspace::open 会退回本进程直接打开工作区。
    let ws = tools::Workspace::open(host.root, host.workspace_id)
        .map_err(|e| format!("无法连接档案工作区：{e}"))?;
    let snap = ws
        .snapshot()
        .map_err(|e| format!("无法读取档案赛况：{e}"))?;
    let contest_exists = snap["contests"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["id"].as_str() == Some(contest.as_str()))
    });
    if !contest_exists {
        ws.call(
            "contest",
            &[contest.clone(), format!("CTFd 同步 {contest}")],
        )
        .map_err(|e| format!("无法创建赛事 {contest}：{e}"))?;
    }
    let archive_root = archive_dir(host.layout, &contest);
    let tmp_root = platform_dir(host.layout).join("tmp").join(&contest);

    let state_file_existed = state_path(host.layout, &contest).is_file();
    let mut state = load_state(host.layout, &contest);
    state.contest = contest.clone();
    state.kind = "ctfd".into();
    state.base_url = base_url.clone();

    let now = store::now_ms();
    let mut counters = Counters::default();
    let mut errors: Vec<Value> = Vec::new();

    for list_item in &items {
        let Some(raw_id) = id_string(list_item) else {
            errors.push(json!({"id": "?", "error": "平台题目缺少编号"}));
            continue;
        };
        if !valid_external_id(&raw_id) {
            errors.push(json!({"id": raw_id, "error": "平台题目编号不合法"}));
            continue;
        }
        let ext = normalize_external_id(&raw_id);
        let task_id = task_id_for(&ext);
        counters.fetched += 1;
        let list_title = clean_title(&object_text(list_item, "name"), &ext);
        let list_category = clean_category(&object_text(list_item, "category"));
        let list_value = value_u64(list_item);
        let list_solved = solved_flag(list_item, &ext, solved_ids.as_ref());
        let existing_state = state.tasks.get(&ext).cloned();

        let lightweight = !include_files
            && existing_state
                .as_ref()
                .is_some_and(|task| task.prompt_rev.is_some());
        if lightweight {
            let old = existing_state.unwrap_or_default();
            let mut task = old.clone();
            let before = (
                task.solved,
                task.solved_by_me,
                task.value,
                task.title.clone(),
                task.category.clone(),
            );
            task.title = list_title;
            task.category = list_category;
            task.value = list_value;
            if let Some(solved) = list_solved {
                task.solved_by_me = solved;
                if mark_solved {
                    task.solved = solved;
                }
            }
            if task.solved && !old.solved && task.solved_ms.is_none() {
                task.solved_ms = Some(now);
            }
            task.last_synced_ms = now;
            task.last_poll_ms = now;
            task.error = None;
            let after = (
                task.solved,
                task.solved_by_me,
                task.value,
                task.title.clone(),
                task.category.clone(),
            );
            if before != after {
                counters.updated += 1;
            }
            counters.files_skipped += task.files.len() as u64;
            state.tasks.insert(ext.clone(), task);
            continue;
        }

        let detail = match fetch_detail(&base_url, &token, &ext) {
            Ok(detail) => detail,
            Err(error) => {
                let message = redact(&error, &token);
                errors.push(json!({"id": ext, "error": message}));
                if let Some(old) = existing_state {
                    let mut task = old;
                    if let Some(solved) = list_solved {
                        task.solved_by_me = solved;
                        if mark_solved {
                            task.solved = solved;
                        }
                    }
                    task.title = list_title;
                    task.category = list_category;
                    task.value = list_value;
                    task.last_synced_ms = now;
                    task.error = Some(message);
                    state.tasks.insert(ext.clone(), task);
                }
                continue;
            }
        };

        let title = clean_title(
            detail
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&list_title),
            &ext,
        );
        let category = clean_category(
            detail
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or(&list_category),
        );
        let value = if detail.get("value").is_some() {
            value_u64(&detail)
        } else {
            list_value
        };
        let old_solved = existing_state
            .as_ref()
            .map(|task| task.solved)
            .unwrap_or(false);
        let detail_solved = solved_flag(&detail, &ext, solved_ids.as_ref());
        let solved_by_me = detail_solved.or(list_solved);
        let solved = if mark_solved {
            solved_by_me.unwrap_or(old_solved)
        } else {
            old_solved
        };
        let meta = ChallengeMeta {
            external_id: ext.clone(),
            task: task_id.clone(),
            title: title.clone(),
            category: category.clone(),
            value,
            kind_type: object_text(&detail, "type"),
            description_html: object_text(&detail, "description"),
            description_text: html_to_text(&object_text(&detail, "description")),
            connection_info: object_text(&detail, "connection_info"),
            hints: detail.get("hints").cloned().unwrap_or_else(|| json!([])),
            tags: detail.get("tags").cloned().unwrap_or_else(|| json!([])),
            file_names: Vec::new(),
        };
        let source_url = format!("{}/api/v1/challenges/{}", base_url, ext);
        let platform_ext = object_text(&detail, "external_id").trim().to_string();
        let detail_checkpoint = if platform_ext.is_empty() {
            ext.clone()
        } else {
            platform_ext
        };
        let mut task_error: Option<String> = None;

        let mut prepared_files: Vec<PreparedFile> = Vec::new();
        let mut used_names: HashSet<String> = HashSet::new();
        let raw_files: Vec<Value> = detail
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for file_value in &raw_files {
            let parsed = file_ref(file_value).and_then(|(raw_url, explicit)| {
                let url = resolve_file_url(&base_url, &raw_url)?;
                let (source_name, name) = safe_attachment_names(&raw_url, explicit.as_deref())?;
                Ok((url, source_name, name))
            });
            match parsed {
                Ok((url, source_name, mut name)) => {
                    let mut suffix = 2u32;
                    while used_names.contains(&name.to_ascii_lowercase()) {
                        name = add_suffix(&name, suffix);
                        suffix += 1;
                    }
                    used_names.insert(name.to_ascii_lowercase());
                    // CTFd 的签名 URL 每次请求 ?token=... 会变化（file path /files/<hash>/ 稳定），
                    // 去重指纹必须忽略 query/fragment，否则二次同步会重复下载全部附件。
                    let stable_url = url.split(['?', '#']).next().unwrap_or(url.as_str());
                    let source_sha = sha256_hex(stable_url.as_bytes());
                    prepared_files.push(PreparedFile {
                        url,
                        source_name,
                        name,
                        source_sha,
                    });
                }
                Err(error) => {
                    counters.files_skipped += 1;
                    let message = format!("附件地址无效：{}", redact(&error, &token));
                    errors.push(json!({"id": ext, "error": message}));
                    task_error.get_or_insert(message);
                }
            }
        }
        let mut meta = meta;
        meta.file_names = prepared_files
            .iter()
            .map(|file| file.source_name.clone())
            .collect();

        let (mut records, mut rev, created_now) = match verify_records(&ws, &contest, &task_id) {
            Ok(records) => {
                let len = records.len() as u64;
                (records, len, false)
            }
            Err(first_error) => match ws.call(
                "task",
                &[
                    contest.clone(),
                    task_id.clone(),
                    category.clone(),
                    title.clone(),
                ],
            ) {
                Ok(_) => {
                    counters.created += 1;
                    let records = verify_records(&ws, &contest, &task_id)
                        .map_err(|e| format!("题目档案校验失败：{e}"))?;
                    let len = records.len() as u64;
                    (records, len, true)
                }
                Err(error) if error.to_string().contains("题号已存在") => {
                    let message = format!("题目档案校验失败：{first_error}");
                    errors.push(json!({"id": ext, "error": message}));
                    continue;
                }
                Err(error) => {
                    let message = format!("创建题目档案失败：{error}");
                    errors.push(json!({"id": ext, "error": message}));
                    continue;
                }
            },
        };

        // 题面 markdown：内容版本变化时追加导入
        let prompt_md = build_prompt_md(&meta, &source_url);
        let prompt_sha = sha256_hex(prompt_md.as_bytes());
        let prompt_filename = format!("{task_id}-prompt.md");
        let prompt_key = format!(
            "ctfd-p-{}",
            &sha256_hex(format!("{task_id}|{prompt_sha}").as_bytes())[..16]
        );
        let old_prompt_sha = existing_state
            .as_ref()
            .map(|task| task.prompt_sha.clone())
            .unwrap_or_default();
        let old_prompt_rev = existing_state.as_ref().and_then(|task| task.prompt_rev);
        let old_version = existing_state
            .as_ref()
            .map(|task| task.version)
            .unwrap_or(0);
        let prompt_rev: Option<u64>;
        let mut version = old_version;
        let mut prompt_changed = false;
        let mut prompt_sha_stored = old_prompt_sha.clone();
        if let Some(record) = records
            .iter()
            .find(|r| r.sha256 == prompt_sha && r.filename == prompt_filename)
            .or_else(|| {
                records
                    .iter()
                    .find(|r| r.key == prompt_key && r.sha256 == prompt_sha)
            })
        {
            prompt_rev = Some(record.revision);
            prompt_sha_stored = prompt_sha.clone();
            version = version.max(1);
        } else {
            let tmp_dir = tmp_root.join(&ext);
            let write_tmp = fs::create_dir_all(&tmp_dir)
                .map_err(|e| format!("无法创建题面临时目录：{e}"))
                .and_then(|_| {
                    fs::write(tmp_dir.join(&prompt_filename), prompt_md.as_bytes())
                        .map_err(|e| format!("无法写入题面临时文件：{e}"))
                });
            if let Err(error) = write_tmp {
                errors.push(json!({"id": ext, "error": error}));
                task_error.get_or_insert(error);
                prompt_rev = old_prompt_rev;
            } else {
                let imported = import_record(
                    &ws,
                    &contest,
                    &task_id,
                    Source::Attachment,
                    &tmp_dir.join(&prompt_filename),
                    &prompt_key,
                    rev,
                );
                let _ = fs::remove_dir_all(&tmp_dir);
                match imported {
                    Ok(record) => {
                        rev = record.revision;
                        records.push(record.clone());
                        prompt_rev = Some(record.revision);
                        prompt_sha_stored = prompt_sha.clone();
                        prompt_changed = true;
                        version = if old_prompt_rev.is_some() {
                            old_version.saturating_add(1).max(1)
                        } else {
                            1
                        };
                    }
                    Err(error) => {
                        let message = format!("题面归档失败：{error}");
                        errors.push(json!({"id": ext, "error": message}));
                        task_error.get_or_insert(message);
                        prompt_rev = old_prompt_rev;
                        if let Ok(records_now) = verify_records(&ws, &contest, &task_id) {
                            rev = records_now.len() as u64;
                            records = records_now;
                        }
                    }
                }
            }
        }

        // 附件下载与归档
        let old_files: Vec<FileEntry> = existing_state
            .as_ref()
            .map(|task| task.files.clone())
            .unwrap_or_default();
        let mut new_files: Vec<FileEntry> = Vec::new();
        let mut files_imported_here = 0u64;
        if !include_files {
            counters.files_skipped += prepared_files.len() as u64;
            new_files = old_files;
        } else {
            for prepared in &prepared_files {
                if !force
                    && let Some(old) = old_files.iter().find(|file| {
                        !file.source_sha.is_empty()
                            && file.source_sha == prepared.source_sha
                            && file.imported_rev.is_some()
                    })
                    && let Some(old_rev) = old.imported_rev
                    && records
                        .iter()
                        .any(|r| r.revision == old_rev && r.sha256 == old.sha256)
                {
                    new_files.push(old.clone());
                    counters.files_skipped += 1;
                    continue;
                }
                let remaining = limits.total_max.saturating_sub(counters.bytes);
                if remaining == 0 {
                    counters.files_skipped += 1;
                    let message = format!(
                        "本次同步附件总量超过 {} 字节上限，已跳过 {}",
                        limits.total_max, prepared.name
                    );
                    errors.push(json!({"id": ext, "error": message}));
                    task_error.get_or_insert(message);
                    if let Some(old) = old_files
                        .iter()
                        .find(|f| f.name == prepared.name && f.imported_rev.is_some())
                    {
                        new_files.push(old.clone());
                    }
                    continue;
                }
                let max_bytes = limits.file_max.min(remaining);
                let total_limited = max_bytes < limits.file_max;
                let dest_dir = archive_root.join(&ext).join("files");
                if let Err(error) = fs::create_dir_all(&dest_dir) {
                    counters.files_skipped += 1;
                    let message = format!("无法创建附件目录：{error}");
                    errors.push(json!({"id": ext, "error": message}));
                    task_error.get_or_insert(message);
                    continue;
                }
                let dest = dest_dir.join(&prepared.name);
                match download_attachment(&prepared.url, &dest, max_bytes, &token) {
                    Ok(downloaded) => {
                        counters.files_downloaded += 1;
                        counters.bytes += downloaded.bytes;
                        let mut imported_rev = records
                            .iter()
                            .find(|r| {
                                r.source == Source::Attachment && r.sha256 == downloaded.sha256
                            })
                            .map(|r| r.revision);
                        if imported_rev.is_none() {
                            let key = format!("ctfd-a-{}", &downloaded.sha256[..20]);
                            match import_record(
                                &ws,
                                &contest,
                                &task_id,
                                Source::Attachment,
                                &dest,
                                &key,
                                rev,
                            ) {
                                Ok(record) => {
                                    rev = record.revision;
                                    records.push(record.clone());
                                    imported_rev = Some(record.revision);
                                    files_imported_here += 1;
                                }
                                Err(error) => {
                                    let message =
                                        format!("附件归档失败（{}）：{error}", prepared.name);
                                    errors.push(json!({"id": ext, "error": message}));
                                    task_error.get_or_insert(message);
                                    if let Ok(records_now) = verify_records(&ws, &contest, &task_id)
                                    {
                                        rev = records_now.len() as u64;
                                        records = records_now;
                                    }
                                    imported_rev = records
                                        .iter()
                                        .find(|r| r.sha256 == downloaded.sha256)
                                        .map(|r| r.revision);
                                }
                            }
                        }
                        new_files.push(FileEntry {
                            name: prepared.name.clone(),
                            source_name: prepared.source_name.clone(),
                            bytes: downloaded.bytes,
                            sha256: downloaded.sha256,
                            imported_rev,
                            downloaded_ms: store::now_ms(),
                            source_sha: prepared.source_sha.clone(),
                            error: None,
                        });
                    }
                    Err(error) => {
                        counters.files_skipped += 1;
                        let message = if error.contains("上限") && total_limited {
                            format!(
                                "本次同步附件总量超过 {} 字节上限，跳过 {}",
                                limits.total_max, prepared.name
                            )
                        } else if error.contains("上限") {
                            format!(
                                "附件 {} 超过单文件 {} 字节上限，跳过",
                                prepared.name, limits.file_max
                            )
                        } else {
                            format!(
                                "附件 {} 下载失败：{}",
                                prepared.name,
                                redact(&error, &token)
                            )
                        };
                        errors.push(json!({"id": ext, "error": message}));
                        task_error.get_or_insert(message);
                        if let Some(old) = old_files
                            .iter()
                            .find(|f| f.name == prepared.name && f.imported_rev.is_some())
                        {
                            new_files.push(old.clone());
                        }
                    }
                }
            }
        }
        counters.files_imported += files_imported_here;

        // README 与 challenge.json 完整留档
        let challenge_dir = archive_root.join(&ext);
        let files_json: Vec<Value> = new_files
            .iter()
            .map(|file| {
                json!({
                    "name": file.name,
                    "source_name": file.source_name,
                    "bytes": file.bytes,
                    "sha256": file.sha256,
                    "imported_rev": file.imported_rev,
                    "downloaded_ms": file.downloaded_ms,
                    "error": file.error,
                })
            })
            .collect();
        let readme = build_readme_md(&meta, &source_url, now, &new_files);
        if let Err(error) = store::atomic_write(&challenge_dir.join("README.md"), readme.as_bytes())
        {
            let message = format!("撰写题面 README 失败：{error}");
            errors.push(json!({"id": ext, "error": message}));
            task_error.get_or_insert(message);
        }
        let challenge_json = json!({
            "schema": CHALLENGE_SCHEMA,
            "external_id": meta.external_id,
            "contest": contest,
            "task": meta.task,
            "title": meta.title,
            "category": meta.category,
            "value": meta.value,
            "type": meta.kind_type,
            "solved": solved,
            "description_html": meta.description_html,
            "description_text": meta.description_text,
            "connection_info": meta.connection_info,
            "hints": meta.hints,
            "tags": meta.tags,
            "files": files_json,
            "downloaded_ms": now,
            "synced_ms": now,
            "source_url": source_url,
            "raw": detail,
        });
        if let Err(error) =
            store::write_json(&challenge_dir.join("challenge.json"), &challenge_json)
        {
            let message = format!("撰写 challenge.json 失败：{error}");
            errors.push(json!({"id": ext, "error": message}));
            task_error.get_or_insert(message);
        }

        let old_meta = existing_state.as_ref();
        let changed_existing = !created_now
            && (prompt_changed
                || files_imported_here > 0
                || solved != old_solved
                || old_meta.is_some_and(|task| {
                    task.title != title || task.category != category || task.value != value
                }));
        if changed_existing {
            counters.updated += 1;
        }
        let mut entry = existing_state.unwrap_or_default();
        entry.external_id = ext.clone();
        entry.task = task_id.clone();
        entry.title = title;
        entry.category = category;
        entry.value = value;
        entry.solved = solved;
        entry.solved_by_me = solved_by_me.unwrap_or(solved);
        entry.files = new_files;
        entry.prompt_sha = prompt_sha_stored;
        entry.prompt_rev = prompt_rev;
        entry.version = version;
        entry.last_synced_ms = now;
        entry.last_poll_ms = now;
        entry.source_url = source_url;
        entry.checkpoint_id = detail_checkpoint;
        if solved && !old_solved && entry.solved_ms.is_none() {
            entry.solved_ms = Some(now);
        }
        entry.error = task_error;
        state.tasks.insert(ext, entry);
    }

    // 蜂群已解出同步：solved-flags.jsonl → 匹配任务 → 账本/状态/回执；再用账本补全任务 flag 证据。
    let swarm_solved = sync_swarm_solved_inner(
        host.root,
        host.layout,
        &contest,
        &mut state,
        &base_url,
        &token,
        Some(&ws),
        now,
    );
    let ledger = ccb_archive::solved::read_entries(host.root).unwrap_or_default();
    for task in state.tasks.values_mut() {
        apply_ledger_enrichment(task, &ledger, &contest);
    }

    let solved_count = state.tasks.values().filter(|t| t.solved).count() as u64;
    state.last_synced_ms = now;
    state.last_poll_ms = now;
    state.last_error = errors
        .first()
        .and_then(|e| e["error"].as_str())
        .map(|s| redact(s, &token));
    if state_file_existed || !state.tasks.is_empty() {
        save_state(host.layout, &state)?;
    }
    let mut tasks = Vec::new();
    for task in state_tasks_sorted(&state) {
        tasks.push(task_summary(task));
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let run_json = json!({
        "at_ms": now,
        "ok": true,
        "contest": contest,
        "fetched": counters.fetched,
        "created": counters.created,
        "updated": counters.updated,
        "files_downloaded": counters.files_downloaded,
        "files_skipped": counters.files_skipped,
        "files_imported": counters.files_imported,
        "bytes": counters.bytes,
        "solved": solved_count,
        "errors": errors.len(),
        "elapsed_ms": elapsed_ms,
    });
    let mut updated_cfg = load_config(host.layout);
    updated_cfg.last_sync_ms = now;
    updated_cfg.last_error = state.last_error.clone();
    updated_cfg.last_run = Some(run_json.clone());
    write_config(host.layout, &updated_cfg)?;
    status::on_full_sync(host, &contest, now, state.last_error.clone(), run_json);
    Ok(json!({
        "ok": true,
        "fetched": counters.fetched,
        "created": counters.created,
        "updated": counters.updated,
        "files_downloaded": counters.files_downloaded,
        "files_skipped": counters.files_skipped,
        "files_imported": counters.files_imported,
        "bytes": counters.bytes,
        "solved": solved_count,
        "errors": errors,
        "partial": !errors.is_empty(),
        "elapsed_ms": elapsed_ms,
        "archive_dir": plain_path(&archive_root),
        "tasks": tasks,
        "contest": contest,
        "visible": total_visible,
        "last_sync_ms": now,
        "swarm_solved": swarm_solved,
    }))
}

// ---------------------------------------------------------------------------
// op: platform-refresh（轻量轮询，只更新 state，不下载、不 import、不改档案）
// ---------------------------------------------------------------------------

pub fn refresh(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    let contest = contest_arg(payload, &cfg)?;
    let cred = match status::ctfd_cred(host, &contest) {
        Ok(c) => c,
        Err(error) => {
            let _ = set_last_error(host, &error, "");
            return Err(error.into());
        }
    };
    let base_url = cred.base_url;
    let token = cred.token;
    let items = match fetch_challenges(&base_url, &token, GET_TIMEOUT_MS) {
        Ok(items) => items,
        Err(error) => {
            let message = redact(&error, &token);
            let _ = set_last_error(host, &message, &token);
            status::on_refresh(
                host,
                &contest,
                store::now_ms(),
                false,
                Some(message.clone()),
            );
            return Err(message.into());
        }
    };
    let at = store::now_ms();
    let existed = state_path(host.layout, &contest).is_file();
    let mut state = load_state(host.layout, &contest);
    state.contest = contest.clone();
    state.kind = "ctfd".into();
    state.base_url = base_url.clone();
    let mut fetched = 0u64;
    let mut changed = 0u64;
    let mut new_ids: Vec<String> = Vec::new();
    let mut seen_new: HashSet<String> = HashSet::new();
    for item in &items {
        let Some(raw_id) = id_string(item) else {
            continue;
        };
        if !valid_external_id(&raw_id) {
            continue;
        }
        let ext = normalize_external_id(&raw_id);
        fetched += 1;
        let title = clean_title(&object_text(item, "name"), &ext);
        let category = clean_category(&object_text(item, "category"));
        let value = value_u64(item);
        let solved = solved_flag(item, &ext, None);
        let Some(task) = state.tasks.get_mut(&ext) else {
            if seen_new.insert(ext.clone()) {
                new_ids.push(ext.clone());
            }
            continue;
        };
        let before = (
            task.solved,
            task.solved_by_me,
            task.value,
            task.title.clone(),
            task.category.clone(),
        );
        task.title = title;
        task.category = category;
        task.value = value;
        if let Some(solved) = solved {
            task.solved_by_me = solved;
            task.solved = solved;
        }
        task.last_poll_ms = at;
        if task.solved && !before.0 && task.solved_ms.is_none() {
            task.solved_ms = Some(at);
        }
        let after = (
            task.solved,
            task.solved_by_me,
            task.value,
            task.title.clone(),
            task.category.clone(),
        );
        if before != after {
            changed += 1;
        }
    }
    state.last_poll_ms = at;
    // 蜂群已解出同步 + 账本补全（flag/证据/提交页），避免刷新后已解出题目缺 flag。
    let swarm_path = swarm_solved_file(host.layout, host.root, &cfg);
    let swarm_solved = if swarm_path.is_file() {
        let ws = tools::Workspace::open(host.root, host.workspace_id).ok();
        sync_swarm_solved_inner(
            host.root,
            host.layout,
            &contest,
            &mut state,
            &base_url,
            &token,
            ws.as_ref(),
            at,
        )
    } else {
        json!({"ok": true, "skipped": "missing", "path": plain_path(&swarm_path), "lines": 0})
    };
    let ledger = ccb_archive::solved::read_entries(host.root).unwrap_or_default();
    for task in state.tasks.values_mut() {
        apply_ledger_enrichment(task, &ledger, &contest);
    }
    if existed || !state.tasks.is_empty() || swarm_solved["new"].as_u64().unwrap_or(0) > 0 {
        save_state(host.layout, &state)?;
    }
    let solved_count = state.tasks.values().filter(|task| task.solved).count() as u64;
    let new_count = new_ids.len() as u64;
    let needs_sync = needs_auto_ingest(new_count, fetched, cfg.last_sync_ms);
    if new_ids.len() > 50 {
        new_ids.truncate(50);
    }
    let mut tasks = Vec::new();
    for task in state_tasks_sorted(&state) {
        tasks.push(json!({
            "external_id": task.external_id,
            "task": task.task,
            "title": task.title,
            "solved": task.solved,
            "value": task.value,
        }));
    }
    status::on_refresh(host, &contest, at, true, None);
    Ok(json!({
        "ok": true,
        "fetched": fetched,
        "solved": solved_count,
        "changed": changed,
        "new": new_count,
        "new_ids": new_ids,
        "needs_sync": needs_sync,
        "at_ms": at,
        "tasks": tasks,
        "swarm_solved": swarm_solved,
    }))
}

// ---------------------------------------------------------------------------
// 自动值守：发现新题/未完成首次同步时自动触发完整同步（含附件入档）
// ---------------------------------------------------------------------------

/// 是否需要在自动值守中触发完整同步：平台有新题未登记，或平台有可见题但从未完整同步过。
pub(crate) fn needs_auto_ingest(new_count: u64, fetched: u64, last_sync_ms: u64) -> bool {
    new_count > 0 || (fetched > 0 && last_sync_ms == 0)
}

/// 距离下一次允许自动拉题还需等待的毫秒数；0 表示可立即执行。
pub(crate) fn auto_ingest_wait_ms(now: u64, last_attempt_ms: u64, interval_ms: u64) -> u64 {
    if last_attempt_ms == 0 {
        return 0;
    }
    interval_ms.saturating_sub(now.saturating_sub(last_attempt_ms))
}

/// 自动拉题互斥锁：独立于 Harness 状态锁，sync 期间不持有状态锁，只阻止并发自动同步。
struct AutoIngestLock {
    path: PathBuf,
}

impl AutoIngestLock {
    fn try_acquire(dir: &Path) -> Option<AutoIngestLock> {
        let _ = fs::create_dir_all(dir);
        let path = dir.join("auto-ingest.lock");
        if let Ok(lock) = Self::create(&path) {
            return Some(lock);
        }
        let stale = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
            .is_some_and(|d| d.as_secs() >= 900);
        if stale {
            let _ = fs::remove_dir_all(&path);
            if let Ok(lock) = Self::create(&path) {
                return Some(lock);
            }
        }
        None
    }

    fn create(path: &Path) -> std::io::Result<AutoIngestLock> {
        fs::create_dir(path)?;
        Ok(AutoIngestLock {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for AutoIngestLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.path);
    }
}

/// 自动拉新题：由 auto_tick 在 refresh 报告 needs_sync 后调用。
/// 复用 platform::sync（include_files=true、mark_solved=true）完成建档与附件入档；
/// 限频 60s 且用独立锁防并发；成功后由 sync 写入 last_sync_ms，失败写入 last_error 与 auto_ingest 状态。
pub fn auto_ingest(host: &tools::Host) -> ccb_archive::Result<Value> {
    auto_ingest_inner(host, &json!({}))
}

pub(super) fn auto_ingest_inner(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let started_ms = store::now_ms();
    let payload_contest = payload
        .get("contest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cfg = load_config(host.layout);
    let prev = cfg
        .auto_ingest
        .as_ref()
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let last_attempt_ms = prev
        .get("last_attempt_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let wait_ms = auto_ingest_wait_ms(started_ms, last_attempt_ms, AUTO_INGEST_INTERVAL_MS);
    if wait_ms > 0 {
        return Ok(json!({
            "ok": true,
            "skipped": "interval",
            "at_ms": started_ms,
            "last_attempt_ms": last_attempt_ms,
            "retry_after_ms": wait_ms,
        }));
    }
    let Some(_lock) = AutoIngestLock::try_acquire(&platform_dir(host.layout)) else {
        return Ok(json!({
            "ok": true,
            "skipped": "busy",
            "at_ms": started_ms,
        }));
    };

    // 先落盘尝试时间：即便本轮同步耗时或中途失败，下一轮仍受限频保护。
    let mut start_cfg = load_config(host.layout);
    let mut start_status = start_cfg
        .auto_ingest
        .clone()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    start_status["last_attempt_ms"] = json!(started_ms);
    start_status["running"] = json!(true);
    start_cfg.auto_ingest = Some(start_status);
    start_cfg.updated_ms = started_ms;
    write_config(host.layout, &start_cfg)?;

    // 复用现有完整同步：含附件下载/归档与已解状态回写；网络阶段不持有 Harness 状态锁。
    let mut sync_payload = json!({"include_files": true, "mark_solved": true});
    if let Some(contest) = &payload_contest {
        sync_payload["contest"] = json!(contest);
    }
    let synced = sync(host, &sync_payload);
    let finished_ms = store::now_ms();
    let mut after = load_config(host.layout);
    let mut status = after
        .auto_ingest
        .clone()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    let previous_failures = status
        .get("consecutive_failures")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    status["running"] = json!(false);
    status["last_attempt_ms"] = json!(started_ms);
    status["finished_ms"] = json!(finished_ms);
    match synced {
        Ok(r) => {
            let error_count = r["errors"].as_array().map(Vec::len).unwrap_or(0) as u64;
            status["ok"] = json!(true);
            status["last_ok_ms"] = json!(finished_ms);
            status["error"] = Value::Null;
            status["consecutive_failures"] = json!(0);
            status["created"] = r.get("created").cloned().unwrap_or(json!(0));
            status["updated"] = r.get("updated").cloned().unwrap_or(json!(0));
            status["files_downloaded"] = r.get("files_downloaded").cloned().unwrap_or(json!(0));
            status["files_imported"] = r.get("files_imported").cloned().unwrap_or(json!(0));
            status["error_count"] = json!(error_count);
            status["partial"] = r.get("partial").cloned().unwrap_or(json!(false));
            status["last_sync_ms"] = r.get("last_sync_ms").cloned().unwrap_or(json!(finished_ms));
            after.auto_ingest = Some(status);
            after.updated_ms = finished_ms;
            write_config(host.layout, &after)?;
            Ok(json!({
                "ok": true,
                "skipped": false,
                "at_ms": started_ms,
                "created": r["created"],
                "updated": r["updated"],
                "files_downloaded": r["files_downloaded"],
                "files_imported": r["files_imported"],
                "solved": r["solved"],
                "error_count": error_count,
                "partial": r["partial"],
                "last_sync_ms": r["last_sync_ms"],
            }))
        }
        Err(e) => {
            let message = store::truncate_chars(&e.to_string(), 300);
            status["ok"] = json!(false);
            status["error"] = json!(message);
            status["consecutive_failures"] = json!(previous_failures.saturating_add(1));
            after.auto_ingest = Some(status);
            after.last_error = Some(message.clone());
            after.updated_ms = finished_ms;
            write_config(host.layout, &after)?;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// op: platform-dispatch-btfly
// ---------------------------------------------------------------------------

fn outbox_path(bridge: &str, contest: &str, task: &str, id: &str) -> String {
    let base = fs::canonicalize(bridge).unwrap_or_else(|_| PathBuf::from(bridge));
    plain_path(
        &base
            .join("outbox")
            .join(format!("{contest}-{task}-{id}.json")),
    )
}

fn dispatch_one(
    ws: &tools::Workspace<'_>,
    contest: &str,
    task: &str,
    reason: &str,
    bridge: &str,
) -> Result<(String, String, String, bool), String> {
    let view = ws
        .call("handoff-view", &[contest.to_string(), task.to_string()])
        .map_err(|e| format!("无法读取交接状态：{e}"))?;
    let last = view
        .get("handoffs")
        .and_then(Value::as_array)
        .and_then(|rows| rows.last())
        .cloned();
    if let Some(last) = &last {
        let state = last.get("state").and_then(Value::as_str).unwrap_or("");
        let id = last.get("id").and_then(Value::as_str).unwrap_or("");
        if state == "dispatched" {
            let dir = last
                .get("dir")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default();
            return Ok((
                id.to_string(),
                dir,
                outbox_path(bridge, contest, task, id),
                true,
            ));
        }
        if state == "queued" {
            if id.is_empty() {
                return Err("交接单记录缺少编号".into());
            }
            let rev = verify_records(ws, contest, task)
                .map_err(|e| format!("档案校验失败：{e}"))?
                .len() as u64;
            let key = store::random_key();
            let v = ws
                .call(
                    "handoff-dispatch",
                    &[
                        contest.to_string(),
                        task.to_string(),
                        key.clone(),
                        rev.to_string(),
                    ],
                )
                .map_err(|e| format!("投递交接单失败：{e}"))?;
            let record: Record =
                serde_json::from_value(v).map_err(|e| format!("解析交接投递记录失败：{e}"))?;
            let dir = match &record.annotation {
                Some(Annotation::HandoffDispatch { dir, .. }) => dir.clone(),
                _ => return Err("交接投递记录缺少目录".into()),
            };
            return Ok((
                id.to_string(),
                dir,
                outbox_path(bridge, contest, task, id),
                false,
            ));
        }
        if state == "returned" {
            return Err(format!(
                "该题交接单 {id} 已收回传结果、尚未提交平台，暂不能新建交接单"
            ));
        }
    }
    let rev = verify_records(ws, contest, task)
        .map_err(|e| format!("档案校验失败：{e}"))?
        .len() as u64;
    let key = store::random_key();
    let v = ws
        .call(
            "handoff-create",
            &[
                contest.to_string(),
                task.to_string(),
                reason.to_string(),
                key.clone(),
                rev.to_string(),
            ],
        )
        .map_err(|e| format!("创建交接单失败：{e}"))?;
    let created: Record =
        serde_json::from_value(v).map_err(|e| format!("解析交接单记录失败：{e}"))?;
    let handoff_id = match &created.annotation {
        Some(Annotation::Handoff { id, .. }) => id.clone(),
        _ => return Err("交接单记录缺少编号".into()),
    };
    let key2 = store::random_key();
    let v2 = ws
        .call(
            "handoff-dispatch",
            &[
                contest.to_string(),
                task.to_string(),
                key2.clone(),
                created.revision.to_string(),
            ],
        )
        .map_err(|e| format!("交接单 {handoff_id} 已创建但投递失败：{e}"))?;
    let dispatched: Record =
        serde_json::from_value(v2).map_err(|e| format!("解析交接投递记录失败：{e}"))?;
    let dir = match &dispatched.annotation {
        Some(Annotation::HandoffDispatch { dir, .. }) => dir.clone(),
        _ => return Err(format!("交接单 {handoff_id} 投递记录缺少目录")),
    };
    Ok((
        handoff_id.clone(),
        dir,
        outbox_path(bridge, contest, task, &handoff_id),
        false,
    ))
}

pub fn dispatch_btfly(host: &tools::Host, payload: &Value) -> ccb_archive::Result<Value> {
    let contest = match payload.get("contest") {
        Some(Value::String(s)) if valid_id(s.trim()) => s.trim().to_string(),
        Some(Value::String(_)) => {
            return Err("赛事编号需为小写英文、数字、短横线或下划线（≤48 字符）".into());
        }
        _ => return Err("缺少必填参数：contest".into()),
    };
    let reason = match payload.get("reason") {
        None | Some(Value::Null) => "manual".to_string(),
        Some(Value::String(s)) if s.trim().is_empty() => "manual".to_string(),
        Some(Value::String(s)) => {
            let r = s.trim();
            if !valid_id(r) {
                return Err("交接原因无效".into());
            }
            r.to_string()
        }
        Some(_) => return Err("reason 必须是字符串".into()),
    };
    let all = bool_arg(payload, "all", false)?;
    let task_arg = payload
        .get("task")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let ext_arg = payload.get("external_id").and_then(|v| match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    if all && (task_arg.is_some() || ext_arg.is_some()) {
        return Err("all 不能与 task 或 external_id 同时使用".into());
    }
    let state = load_state(host.layout, &contest);
    let mut targets: Vec<(String, Option<String>)> = Vec::new();
    if all {
        for task in state.tasks.values() {
            targets.push((task.task.clone(), Some(task.external_id.clone())));
        }
        targets.sort_by(|a, b| ext_cmp(a.1.as_deref().unwrap_or(""), b.1.as_deref().unwrap_or("")));
        if targets.is_empty() {
            return Err("该赛事尚无已同步的平台题目，请先同步题目".into());
        }
    } else if let Some(ext) = ext_arg {
        if !valid_external_id(&ext) {
            return Err("external_id 不合法".into());
        }
        let ext_norm = normalize_external_id(&ext);
        let task_id = state
            .tasks
            .get(&ext_norm)
            .map(|task| task.task.clone())
            .unwrap_or_else(|| task_id_for(&ext_norm));
        if let Some(task) = &task_arg
            && task != &task_id
        {
            return Err("task 与 external_id 不一致".into());
        }
        targets.push((task_id, Some(ext_norm)));
    } else if let Some(task) = task_arg {
        if !valid_id(&task) {
            return Err("题号无效".into());
        }
        let ext = state
            .tasks
            .values()
            .find(|row| row.task == task)
            .map(|row| row.external_id.clone());
        targets.push((task, ext));
    } else {
        return Err("请指定 task、external_id 或 all:true".into());
    }

    let ws = tools::Workspace::open(host.root, host.workspace_id)
        .map_err(|e| format!("无法连接档案工作区：{e}"))?;
    let snap = ws
        .snapshot()
        .map_err(|e| format!("无法读取档案赛况：{e}"))?;
    let contest_exists = snap["contests"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["id"].as_str() == Some(contest.as_str()))
    });
    if !contest_exists {
        return Err(format!("未找到赛事：{contest}").into());
    }
    if targets.len() == 1 {
        verify_records(&ws, &contest, &targets[0].0)
            .map_err(|e| format!("未找到题目：{}（{e}）", targets[0].0))?;
    }
    let mut any_valid: Option<String> = None;
    for (task, _) in &targets {
        if verify_records(&ws, &contest, task).is_ok() {
            any_valid = Some(task.clone());
            break;
        }
    }
    let Some(valid_task) = any_valid else {
        return Err("未找到可派发的题目".into());
    };
    let view = ws
        .call("handoff-view", &[contest.clone(), valid_task.clone()])
        .map_err(|e| format!("无法读取交接配置：{e}"))?;
    let config = view
        .get("config")
        .filter(|v| v.is_object())
        .ok_or("尚未配置交接目录与平台地址，请先到「比赛工具 → 交接」配置后再派发")?;
    let bridge = config
        .get("bridge")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("交接配置缺少交接目录，请先到「比赛工具 → 交接」配置")?
        .to_string();
    if config
        .get("platform")
        .and_then(Value::as_str)
        .is_none_or(|s| s.is_empty())
    {
        return Err("交接配置缺少平台地址，请先到「比赛工具 → 交接」配置".into());
    }

    let mut results: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    let mut dispatched = 0u64;
    for (task, ext) in &targets {
        match dispatch_one(&ws, &contest, task, &reason, &bridge) {
            Ok((id, dir, outbox, already)) => {
                if !already {
                    dispatched += 1;
                }
                results.push(json!({
                    "task": task,
                    "external_id": ext,
                    "ok": true,
                    "handoff": id,
                    "handoff_id": id,
                    "dir": dir,
                    "outbox": outbox,
                    "state": "dispatched",
                    "already_dispatched": already,
                }));
            }
            Err(error) => {
                errors.push(json!({"task": task, "external_id": ext, "error": error}));
                results.push(json!({
                    "task": task,
                    "external_id": ext,
                    "ok": false,
                    "error": error,
                }));
            }
        }
    }
    Ok(json!({
        "ok": errors.is_empty(),
        "contest": contest,
        "dispatched": dispatched,
        "results": results,
        "errors": errors,
        "at_ms": store::now_ms(),
    }))
}

// ---------------------------------------------------------------------------
// 蜂群已解出同步：<install>/01-Swarm/extension/solved-flags.jsonl（或 workspace/环境变量）
// ---------------------------------------------------------------------------

const SWARM_SYNC_SCHEMA: &str = "ccb-swarm-solved-sync/1";
const SWARM_RETRY_MS: u64 = 60_000;
const SWARM_FILE_MAX: u64 = 8 * 1024 * 1024;
const SWARM_LINES_MAX: usize = 4000;
const SWARM_SEEN_MAX: usize = 2000;

fn swarm_sync_schema() -> String {
    SWARM_SYNC_SCHEMA.to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct SwarmLineState {
    #[serde(default)]
    last_attempt_ms: u64,
    #[serde(default)]
    attempts: u64,
    #[serde(default)]
    result: String,
    #[serde(default)]
    task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct SwarmSyncDoc {
    #[serde(default = "swarm_sync_schema")]
    schema: String,
    #[serde(default)]
    lines: BTreeMap<String, SwarmLineState>,
    #[serde(default)]
    updated_ms: u64,
}

fn swarm_sync_doc_path(layout: &Layout) -> PathBuf {
    platform_dir(layout).join("swarm-solved.json")
}

fn load_swarm_doc(layout: &Layout) -> SwarmSyncDoc {
    store::read_json(&swarm_sync_doc_path(layout))
        .and_then(|v| serde_json::from_value::<SwarmSyncDoc>(v).ok())
        .unwrap_or_default()
}

fn save_swarm_doc(layout: &Layout, doc: &mut SwarmSyncDoc) {
    doc.schema = SWARM_SYNC_SCHEMA.to_string();
    doc.updated_ms = store::now_ms();
    if let Ok(value) = serde_json::to_value(&*doc) {
        let _ = store::write_json(&swarm_sync_doc_path(layout), &value);
    }
}

/// 蜂群 `solved-flags.jsonl` 路径：
/// `CCB_SOLVED_FLAGS_FILE` 环境变量 > 平台配置 `swarm_solved_path` >
/// `<workspace>/solved-flags.jsonl`（存在时）> `<install_root>/01-Swarm/extension/solved-flags.jsonl`。
fn swarm_solved_file(layout: &Layout, workspace_root: &Path, cfg: &Config) -> PathBuf {
    if let Some(raw) = std::env::var_os("CCB_SOLVED_FLAGS_FILE") {
        let p = PathBuf::from(raw);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    let custom = cfg.swarm_solved_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        return if p.is_absolute() {
            p
        } else {
            layout.install_root().join(p)
        };
    }
    let ws_file = workspace_root.join("solved-flags.jsonl");
    if ws_file.is_file() {
        return ws_file;
    }
    layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("solved-flags.jsonl")
}

/// 匹配用的标题规范化：全角→半角、去全部空白、小写。
fn normalize_match_text(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let c = if ('\u{FF01}'..='\u{FF5E}').contains(&ch) {
            char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch)
        } else if ch == '\u{3000}' {
            ' '
        } else {
            ch
        };
        if c.is_whitespace() {
            continue;
        }
        for lc in c.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
struct SwarmFlagLine {
    ts_ms: Option<u64>,
    title: String,
    challenge_name: String,
    challenge_id: String,
    category: String,
    flag: String,
    submit_ok: bool,
    score: Option<u64>,
    submit_response: Option<Value>,
}

fn parse_iso_ms(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.len() < 19 {
        return None;
    }
    let b = t.as_bytes();
    if b[4] != b'-'
        || b[7] != b'-'
        || (b[10] != b'T' && b[10] != b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let year: i64 = t.get(0..4)?.parse().ok()?;
    let month: i64 = t.get(5..7)?.parse().ok()?;
    let day: i64 = t.get(8..10)?.parse().ok()?;
    let hour: i64 = t.get(11..13)?.parse().ok()?;
    let min: i64 = t.get(14..16)?.parse().ok()?;
    let sec: i64 = t.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    let mut millis = 0i64;
    let mut rest = &t[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits: String = after_dot
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            let first3: String = digits.chars().take(3).collect();
            let padded = format!("{first3:0<3}");
            millis = padded.parse::<i64>().ok()?;
            rest = &after_dot[digits.len()..];
        }
    }
    let mut offset_min = 0i64;
    let r = rest.trim();
    if r.starts_with('+') || r.starts_with('-') {
        let sign = if r.starts_with('-') { -1 } else { 1 };
        let parts: Vec<&str> = r.get(1..)?.split(':').collect();
        if parts.len() == 2 {
            let oh: i64 = parts[0].parse().ok()?;
            let om: i64 = parts[1].parse().ok()?;
            offset_min = sign * (oh * 60 + om);
        }
    }
    // Howard Hinnant civil-from-days 逆算法
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + hour * 3600 + min * 60 + sec - offset_min * 60;
    if secs < 0 {
        return None;
    }
    Some(
        (secs as u64)
            .saturating_mul(1000)
            .saturating_add(millis as u64),
    )
}

fn parse_ts_ms(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => {
            let raw = n
                .as_u64()
                .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))?;
            Some(if raw >= 100_000_000_000 {
                raw
            } else {
                raw.saturating_mul(1000)
            })
        }
        Value::String(s) => parse_iso_ms(s),
        _ => None,
    }
}

fn parse_swarm_line(raw: &str) -> Result<SwarmFlagLine, String> {
    let line = raw.trim();
    if line.is_empty() {
        return Err("空行".into());
    }
    let v: Value = serde_json::from_str(line).map_err(|_| "不是有效 JSON".to_string())?;
    if !v.is_object() {
        return Err("不是 JSON 对象".into());
    }
    let title = object_text(&v, "title");
    let challenge_name = object_text(&v, "challenge_name");
    let challenge_id = match v.get("challenge_id") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let flag = object_text(&v, "flag").trim().to_string();
    let submit_ok = v.get("submit_ok").and_then(Value::as_bool).unwrap_or(false);
    let submit_response = match v.get("submit_response") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => serde_json::from_str::<Value>(s)
            .ok()
            .or(Some(Value::String(s.clone()))),
        Some(other) => Some(other.clone()),
    };
    let score = match v.get("score") {
        Some(Value::Number(n)) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| *f >= 0.0 && f.is_finite())
                .map(|f| f as u64)
        }),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    };
    Ok(SwarmFlagLine {
        ts_ms: parse_ts_ms(v.get("ts")),
        title: if title.is_empty() {
            challenge_name.clone()
        } else {
            title
        },
        challenge_name,
        challenge_id,
        category: object_text(&v, "category"),
        flag,
        submit_ok,
        score,
        submit_response,
    })
}

/// 按题号（checkpoint_id / external_id / task / 去前缀）或规范化标题匹配当前赛事任务。
fn match_swarm_task<'a>(state: &'a SyncState, line: &SwarmFlagLine) -> Option<&'a TaskState> {
    let titles: Vec<String> = [line.title.as_str(), line.challenge_name.as_str()]
        .into_iter()
        .map(normalize_match_text)
        .filter(|t| !t.is_empty())
        .collect();
    if !titles.is_empty() {
        for task in state.tasks.values() {
            let norm = normalize_match_text(&task.title);
            if !norm.is_empty() && titles.iter().any(|t| t == &norm) {
                return Some(task);
            }
        }
    }
    let cid = line.challenge_id.trim().to_ascii_lowercase();
    if !cid.is_empty() {
        for task in state.tasks.values() {
            if task.checkpoint_id.eq_ignore_ascii_case(&cid)
                || task.external_id.eq_ignore_ascii_case(&cid)
                || task.task.eq_ignore_ascii_case(&cid)
                || task
                    .task
                    .strip_prefix("ctfd-")
                    .is_some_and(|x| x.eq_ignore_ascii_case(&cid))
            {
                return Some(task);
            }
        }
    }
    None
}

fn resolve_submit_url_platform(base_url: &str, token: &str) -> Option<String> {
    if let Some(url) = ccb_archive::solved::derive_submit_url(base_url, "") {
        return Some(url);
    }
    if base_url.is_empty() {
        return None;
    }
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let url = format!("{base_url}/api/bridge/status");
    let reply = ccb_win_platform::http("GET", &url, &headers, None, 4000).ok()?;
    if reply.status != 200 {
        return None;
    }
    let body: Value = serde_json::from_slice(&reply.body).ok()?;
    let race = body["config"]["race_url"].as_str().unwrap_or("");
    ccb_archive::solved::derive_submit_url("", race)
}

fn ctfd_attempt(
    base_url: &str,
    token: &str,
    challenge_key: &str,
    flag: &str,
) -> Result<Value, String> {
    let auth = format!("Token {token}");
    let headers = headers_for(&auth);
    let challenge_id: Value = match challenge_key.trim().parse::<u64>() {
        Ok(n) => json!(n),
        Err(_) => json!(challenge_key.trim()),
    };
    let payload = json!({"challenge_id": challenge_id, "submission": flag}).to_string();
    let url = format!("{base_url}/api/v1/challenges/attempt");
    let reply = ccb_win_platform::http("POST", &url, &headers, Some(payload.as_bytes()), 15_000)
        .map_err(|e| redact(&format!("无法连接平台提交：{e}"), token))?;
    if reply.status != 200 {
        return Err(format!("平台提交返回 HTTP {}", reply.status));
    }
    serde_json::from_slice(&reply.body).map_err(|_| "平台提交响应不是 JSON".to_string())
}

/// 用账本里的已验证记录补全平台状态任务（flag / 解出方式 / 证据 / 提交页）。
fn apply_ledger_enrichment(
    task: &mut TaskState,
    ledger: &[ccb_archive::solved::SolvedEntry],
    contest: &str,
) {
    let found = ledger.iter().rev().find(|e| {
        if !e.verified {
            return false;
        }
        if !e.contest.is_empty() && e.contest != contest {
            return false;
        }
        let by_task = !e.task_id.is_empty()
            && (e.task_id.eq_ignore_ascii_case(&task.task)
                || e.task_id.eq_ignore_ascii_case(&task.external_id));
        let by_ckpt = !e.checkpoint_id.is_empty()
            && ((!task.checkpoint_id.is_empty()
                && e.checkpoint_id.eq_ignore_ascii_case(&task.checkpoint_id))
                || e.checkpoint_id.eq_ignore_ascii_case(&task.external_id));
        by_task || by_ckpt
    });
    let Some(entry) = found else { return };
    task.solved = true;
    task.solved_by_me = true;
    if task.solved_ms.is_none() {
        task.solved_ms = entry.solved_at.or(entry.verified_at);
    }
    if !entry.flag.is_empty() {
        task.flag = Some(entry.flag.clone());
    }
    task.solved_by = Some(entry.solver.clone());
    task.verified_at = entry.verified_at.or(task.verified_at);
    task.is_duplicate = entry.is_duplicate;
    if entry.submit_url.is_some() {
        task.submit_url = entry.submit_url.clone();
    }
}

struct SwarmTarget {
    ext: String,
    task_id: String,
    title: String,
    category: String,
    value: u64,
    checkpoint: String,
    blood: Option<Value>,
}

#[allow(clippy::too_many_arguments)]
fn swarm_verified(
    workspace_root: &Path,
    layout: &Layout,
    contest: &str,
    ws: Option<&tools::Workspace<'_>>,
    state: &mut SyncState,
    target: &SwarmTarget,
    flag: &str,
    score: Option<u64>,
    at: u64,
    is_duplicate: bool,
    submit_response: Option<Value>,
    submit_url: Option<String>,
    line_hash: &str,
    now: u64,
) -> ccb_archive::Result<ccb_archive::solved::SolvedEntry> {
    let checkpoint = if target.checkpoint.trim().is_empty() {
        target.ext.clone()
    } else {
        target.checkpoint.clone()
    };
    let prev_verified = ccb_archive::solved::lookup(workspace_root, contest, &target.task_id)
        .is_some_and(|e| e.verified);
    let score = score.or(Some(target.value)).filter(|v| *v > 0);
    let entry = ccb_archive::solved::SolvedEntry {
        contest: contest.to_string(),
        task_id: target.task_id.clone(),
        task: target.task_id.clone(),
        checkpoint_id: checkpoint.clone(),
        title: target.title.clone(),
        category: target.category.clone(),
        score,
        flag: flag.to_string(),
        solver: "swarm".to_string(),
        source: "swarm".to_string(),
        verified: true,
        is_duplicate: Some(is_duplicate),
        verified_at: Some(at),
        solved_at: Some(at),
        updated_ms: now,
        pending: false,
        submit_url: submit_url.clone(),
        submit_response,
        blood: target.blood.clone(),
        last_error: None,
        verify_attempts: 0,
        last_attempt_ms: now,
        line_hash: Some(line_hash.to_string()),
        evidence: Some("swarm-jsonl".to_string()),
    };
    let saved = ccb_archive::solved::record_solved(workspace_root, entry)?;
    if let Some(task) = state.tasks.get_mut(&target.ext) {
        task.solved = true;
        task.solved_by_me = true;
        if task.solved_ms.is_none() {
            task.solved_ms = Some(at);
        }
        task.flag = Some(flag.to_string());
        task.solved_by = Some("swarm".to_string());
        task.verified_at = Some(at);
        task.is_duplicate = Some(is_duplicate);
        if task.checkpoint_id.is_empty() {
            task.checkpoint_id = checkpoint;
        }
        if submit_url.is_some() {
            task.submit_url = submit_url;
        }
        if task.blood.is_none() {
            task.blood = target.blood.clone();
        }
    }
    // 归档回执（任务修订链）：首次确认时追加平台回执，供复核/进度统计认定已解出。
    if !prev_verified
        && let Some(ws) = ws
        && let Ok(records) = verify_records(ws, contest, &target.task_id)
    {
        let rev = records.len() as u64;
        let proof_dir = platform_dir(layout).join("tmp");
        let _ = fs::create_dir_all(&proof_dir);
        let proof_path = proof_dir.join(format!("swarm-{line_hash}.json"));
        let proof = json!({
            "schema": "ccb-swarm-solved-proof/1",
            "contest": contest,
            "task": target.task_id,
            "source": "swarm",
            "flag": flag,
            "is_duplicate": is_duplicate,
            "submit_response": saved.submit_response,
            "verified_at": at,
        });
        if fs::write(&proof_path, serde_json::to_vec(&proof)?).is_ok() {
            let outcome = if is_duplicate {
                "already-solved"
            } else {
                "correct"
            };
            let _ = ws.call(
                "receipt-proof",
                &[
                    contest.to_string(),
                    target.task_id.clone(),
                    format!("swarm-{}", &line_hash[..line_hash.len().min(8)]),
                    outcome.to_string(),
                    "platform-api".to_string(),
                    at.to_string(),
                    plain_path(&proof_path),
                    format!("swarm-solved-{line_hash}"),
                    rev.to_string(),
                ],
            );
        }
    }
    Ok(saved)
}

/// 同步蜂群 solved-flags.jsonl（核心）。
#[allow(clippy::too_many_arguments)]
fn sync_swarm_solved_inner(
    workspace_root: &Path,
    layout: &Layout,
    contest: &str,
    state: &mut SyncState,
    base_url: &str,
    token: &str,
    ws: Option<&tools::Workspace<'_>>,
    now: u64,
) -> Value {
    let cfg = load_config(layout);
    let path = swarm_solved_file(layout, workspace_root, &cfg);
    if !path.is_file() {
        return json!({"ok": true, "skipped": "missing", "path": plain_path(&path), "lines": 0});
    }
    if fs::metadata(&path)
        .map(|m| m.len() > SWARM_FILE_MAX)
        .unwrap_or(false)
    {
        return json!({"ok": true, "skipped": "too_large", "path": plain_path(&path), "lines": 0});
    }
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            return json!({
                "ok": false,
                "path": plain_path(&path),
                "lines": 0,
                "error": format!("无法读取蜂群已解文件：{e}"),
            });
        }
    };
    let mut doc = load_swarm_doc(layout);
    let mut submit_url_cache: Option<Option<String>> = None;
    let mut errors: Vec<Value> = Vec::new();
    let mut verified = 0u64;
    let mut pending = 0u64;
    let mut unmatched = 0u64;
    let mut skipped = 0u64;
    let mut submitted = 0u64;
    let mut new_lines = 0u64;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(SWARM_LINES_MAX);
    for raw in &lines[start..] {
        let line_hash = sha256_hex(raw.trim().as_bytes())[..24].to_string();
        let prev_state = doc.lines.get(&line_hash).cloned();
        if let Some(prev) = &prev_state {
            if matches!(prev.result.as_str(), "verified" | "invalid") {
                skipped += 1;
                continue;
            }
            if now < prev.last_attempt_ms.saturating_add(SWARM_RETRY_MS) {
                skipped += 1;
                continue;
            }
        }
        new_lines += 1;
        let parsed = match parse_swarm_line(raw) {
            Ok(p) => p,
            Err(e) => {
                errors.push(json!({"line": line_hash, "error": e}));
                doc.lines.insert(
                    line_hash.clone(),
                    SwarmLineState {
                        last_attempt_ms: now,
                        attempts: 1,
                        result: "invalid".into(),
                        task: String::new(),
                        error: Some(e),
                    },
                );
                continue;
            }
        };
        let attempts = prev_state.as_ref().map(|p| p.attempts).unwrap_or(0) + 1;
        if parsed.flag.is_empty() || !flag_ok(&parsed.flag) {
            let message = "flag 为空或格式不合法";
            errors.push(json!({"line": line_hash, "title": parsed.title, "error": message}));
            doc.lines.insert(
                line_hash.clone(),
                SwarmLineState {
                    last_attempt_ms: now,
                    attempts,
                    result: "invalid".into(),
                    task: String::new(),
                    error: Some(message.into()),
                },
            );
            continue;
        }
        let target = match_swarm_task(state, &parsed).map(|t| SwarmTarget {
            ext: t.external_id.clone(),
            task_id: t.task.clone(),
            title: if t.title.trim().is_empty() {
                parsed.title.clone()
            } else {
                t.title.clone()
            },
            category: if t.category.trim().is_empty() {
                parsed.category.clone()
            } else {
                t.category.clone()
            },
            value: t.value,
            checkpoint: t.checkpoint_id.clone(),
            blood: t.blood.clone(),
        });
        let Some(target) = target else {
            unmatched += 1;
            errors.push(json!({
                "line": line_hash,
                "title": parsed.title,
                "error": "未匹配到当前赛事题目",
            }));
            doc.lines.insert(
                line_hash.clone(),
                SwarmLineState {
                    last_attempt_ms: now,
                    attempts,
                    result: "unmatched".into(),
                    task: String::new(),
                    error: Some("未匹配到当前赛事题目".into()),
                },
            );
            continue;
        };
        // 首个需要落账的行才解析提交页 URL（避免每轮都对 bridge 发状态查询）。
        let submit_url = submit_url_cache
            .get_or_insert_with(|| resolve_submit_url_platform(base_url, token))
            .clone();
        let at = parsed.ts_ms.map(|t| t.min(now)).unwrap_or(now);
        // submit_ok===true 且 submit_response 不矛盾 → 平台已确认
        let response_verdict = parsed
            .submit_response
            .as_ref()
            .map(ccb_archive::solved::verdict_from_response);
        let contradictory = parsed.submit_ok
            && matches!(
                response_verdict,
                Some(ccb_archive::solved::SubmitVerdict::Incorrect)
            );
        if parsed.submit_ok && !contradictory {
            let is_dup = matches!(
                response_verdict,
                Some(ccb_archive::solved::SubmitVerdict::AlreadySolved)
            );
            let summary = parsed
                .submit_response
                .as_ref()
                .map(|r| {
                    let mut s = ccb_archive::solved::summarize_submit_response(r);
                    if s["verdict"] == "unknown" {
                        s["verdict"] = json!(if is_dup { "already_solved" } else { "correct" });
                        s["is_pass"] = json!(true);
                        s["is_duplicate"] = json!(is_dup);
                    }
                    s["source"] = json!("swarm-jsonl");
                    s
                })
                .unwrap_or_else(|| {
                    json!({
                        "verdict": if is_dup { "already_solved" } else { "correct" },
                        "is_pass": true,
                        "is_duplicate": is_dup,
                        "status": "swarm-confirmed",
                        "score": parsed.score,
                        "message": "",
                        "source": "swarm-jsonl",
                        "result_unknown": false,
                    })
                });
            match swarm_verified(
                workspace_root,
                layout,
                contest,
                ws,
                state,
                &target,
                &parsed.flag,
                parsed.score,
                at,
                is_dup,
                Some(summary),
                submit_url.clone(),
                &line_hash,
                now,
            ) {
                Ok(_) => {
                    verified += 1;
                    doc.lines.insert(
                        line_hash.clone(),
                        SwarmLineState {
                            last_attempt_ms: now,
                            attempts,
                            result: "verified".into(),
                            task: target.task_id.clone(),
                            error: None,
                        },
                    );
                }
                Err(e) => {
                    let message = store::truncate_chars(&e.to_string(), 160);
                    errors
                        .push(json!({"line": line_hash, "task": target.task_id, "error": message}));
                    doc.lines.insert(
                        line_hash.clone(),
                        SwarmLineState {
                            last_attempt_ms: now,
                            attempts,
                            result: "pending".into(),
                            task: target.task_id.clone(),
                            error: Some(message),
                        },
                    );
                }
            }
            continue;
        }

        // 未获平台确认：写入待确认条目（verified=false, pending=true），并尝试通过平台提交接口校验。
        let mut reason = if contradictory {
            "submit_ok=true 但 submit_response 显示未通过，待平台确认".to_string()
        } else if parsed.submit_ok {
            "平台确认信息不完整，待平台确认".to_string()
        } else {
            "蜂群已写入 flag，尚未获得平台确认".to_string()
        };
        let mut final_verified = false;
        if !contradictory && !base_url.is_empty() && !token.is_empty() {
            submitted += 1;
            let challenge_key = if target.ext.trim().is_empty() {
                target.task_id.as_str()
            } else {
                target.ext.as_str()
            };
            match ctfd_attempt(base_url, token, challenge_key, &parsed.flag) {
                Ok(body) => {
                    let verdict = ccb_archive::solved::verdict_from_response(&body);
                    if verdict.is_pass() {
                        let summary = ccb_archive::solved::summarize_submit_response(&body);
                        let is_dup = verdict.is_duplicate();
                        let platform_score = summary["score"].as_u64();
                        match swarm_verified(
                            workspace_root,
                            layout,
                            contest,
                            ws,
                            state,
                            &target,
                            &parsed.flag,
                            platform_score.or(parsed.score),
                            now,
                            is_dup,
                            Some(summary),
                            submit_url.clone(),
                            &line_hash,
                            now,
                        ) {
                            Ok(_) => {
                                final_verified = true;
                                doc.lines.insert(
                                    line_hash.clone(),
                                    SwarmLineState {
                                        last_attempt_ms: now,
                                        attempts,
                                        result: "verified".into(),
                                        task: target.task_id.clone(),
                                        error: None,
                                    },
                                );
                            }
                            Err(e) => {
                                reason = format!(
                                    "平台已确认但账本写入失败：{}",
                                    store::truncate_chars(&e.to_string(), 120)
                                );
                            }
                        }
                    } else {
                        reason = match verdict {
                            ccb_archive::solved::SubmitVerdict::Incorrect => {
                                "平台校验未通过：flag 错误（incorrect）".to_string()
                            }
                            _ => "平台校验结果未知，待平台确认".to_string(),
                        };
                    }
                }
                Err(e) => {
                    reason = format!("平台校验失败（待确认）：{}", store::truncate_chars(&e, 120));
                }
            }
        } else if !contradictory {
            reason = format!("{reason}（缺少平台登录态/令牌，未自动校验）");
        }
        if final_verified {
            verified += 1;
            continue;
        }
        pending += 1;
        let checkpoint = if target.checkpoint.trim().is_empty() {
            target.ext.clone()
        } else {
            target.checkpoint.clone()
        };
        let pending_entry = ccb_archive::solved::SolvedEntry {
            contest: contest.to_string(),
            task_id: target.task_id.clone(),
            task: target.task_id.clone(),
            checkpoint_id: checkpoint,
            title: target.title.clone(),
            category: target.category.clone(),
            score: parsed.score.or(Some(target.value)).filter(|v| *v > 0),
            flag: parsed.flag.clone(),
            solver: "swarm".to_string(),
            source: "swarm".to_string(),
            verified: false,
            is_duplicate: None,
            verified_at: None,
            solved_at: None,
            updated_ms: now,
            pending: true,
            submit_url: submit_url.clone(),
            submit_response: parsed
                .submit_response
                .as_ref()
                .map(ccb_archive::solved::summarize_submit_response),
            blood: target.blood.clone(),
            last_error: Some(reason.clone()),
            verify_attempts: attempts,
            last_attempt_ms: now,
            line_hash: Some(line_hash.clone()),
            evidence: Some("swarm-jsonl".to_string()),
        };
        if let Err(e) = ccb_archive::solved::record_solved(workspace_root, pending_entry) {
            errors.push(json!({
                "line": line_hash,
                "task": target.task_id,
                "error": store::truncate_chars(&e.to_string(), 160),
            }));
        }
        doc.lines.insert(
            line_hash.clone(),
            SwarmLineState {
                last_attempt_ms: now,
                attempts,
                result: "pending".into(),
                task: target.task_id.clone(),
                error: Some(reason),
            },
        );
    }
    // 限制已处理行记录规模，保留最近 SWARM_SEEN_MAX 条（按尝试时间）。
    if doc.lines.len() > SWARM_SEEN_MAX {
        let mut rows: Vec<(String, u64)> = doc
            .lines
            .iter()
            .map(|(k, v)| (k.clone(), v.last_attempt_ms))
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        let keep: BTreeSet<String> = rows.into_iter().take(SWARM_SEEN_MAX).map(|r| r.0).collect();
        doc.lines.retain(|k, _| keep.contains(k));
    }
    save_swarm_doc(layout, &mut doc);
    json!({
        "ok": true,
        "path": plain_path(&path),
        "lines": lines.len(),
        "new": new_lines,
        "verified": verified,
        "pending": pending,
        "unmatched": unmatched,
        "skipped": skipped,
        "submitted": submitted,
        "errors": errors,
    })
}

/// 自动值守用：扫描各已同步赛事的蜂群已解文件并更新平台状态/账本/归档回执。
pub(super) fn swarm_sync_tick(
    host: &tools::Host,
    ws: &tools::Workspace<'_>,
) -> ccb_archive::Result<Value> {
    let cfg = load_config(host.layout);
    let mut contests: Vec<String> = Vec::new();
    if let Ok(entries) = fs::read_dir(platform_dir(host.layout)) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(rest) = name
                .strip_prefix("state-")
                .and_then(|n| n.strip_suffix(".json"))
                && valid_id(rest)
                && !contests.iter().any(|c| c == rest)
            {
                contests.push(rest.to_string());
            }
        }
    }
    if !cfg.contest.is_empty()
        && valid_id(&cfg.contest)
        && state_path(host.layout, &cfg.contest).is_file()
        && !contests.iter().any(|c| c == &cfg.contest)
    {
        contests.push(cfg.contest.clone());
    }
    contests.sort();
    let mut results: Vec<Value> = Vec::new();
    for contest in contests {
        let Ok(cred) = status::ctfd_cred(host, &contest) else {
            continue;
        };
        let mut state = load_state(host.layout, &contest);
        let now = store::now_ms();
        let summary = sync_swarm_solved_inner(
            host.root,
            host.layout,
            &contest,
            &mut state,
            &cred.base_url,
            &cred.token,
            Some(ws),
            now,
        );
        if summary.get("skipped").is_none() {
            if summary["new"].as_u64().unwrap_or(0) > 0
                || summary["verified"].as_u64().unwrap_or(0) > 0
            {
                save_state(host.layout, &state)?;
            }
            results.push(json!({"contest": contest, "summary": summary}));
        }
    }
    Ok(json!({"ok": true, "results": results, "at_ms": store::now_ms()}))
}

#[cfg(test)]
mod swarm_sync_tests {
    use super::*;
    use ccb_archive::Archive;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "ccb-swarm-{tag}-{}-{}-{}",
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

    fn setup(tag: &str) -> (TempDir, Layout, PathBuf) {
        let dir = TempDir::new(tag);
        let base = dir.0.clone();
        let layout = Layout::from_base(&base);
        let root = base.join("workspace");
        {
            let _archive = Archive::init(&root).unwrap();
        }
        (dir, layout, root)
    }

    fn state_two() -> SyncState {
        let mut state = SyncState {
            contest: "c20261225".into(),
            kind: "ctfd".into(),
            ..Default::default()
        };
        let a = TaskState {
            external_id: "101".into(),
            task: "ctfd-101".into(),
            title: "Web Sign".into(),
            category: "Web".into(),
            value: 100,
            checkpoint_id: "101".into(),
            ..Default::default()
        };
        let b = TaskState {
            external_id: "102".into(),
            task: "ctfd-102".into(),
            title: "Crypto AES".into(),
            category: "Crypto".into(),
            value: 200,
            checkpoint_id: "102".into(),
            ..Default::default()
        };
        state.tasks.insert("101".into(), a);
        state.tasks.insert("102".into(), b);
        state
    }

    fn write_lines(root: &Path, lines: &[Value]) {
        let mut text = String::new();
        for line in lines {
            text.push_str(&line.to_string());
            text.push('\n');
        }
        fs::write(root.join("solved-flags.jsonl"), text).unwrap();
    }

    fn append_line(root: &Path, line: &Value) {
        let path = root.join("solved-flags.jsonl");
        let mut text = fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&line.to_string());
        text.push('\n');
        fs::write(&path, text).unwrap();
    }

    struct MockPlatform {
        addr: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
        requests: Arc<AtomicUsize>,
    }

    impl MockPlatform {
        fn start(pass: bool) -> MockPlatform {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = format!("http://{}", listener.local_addr().unwrap());
            let stop = Arc::new(AtomicBool::new(false));
            let requests = Arc::new(AtomicUsize::new(0));
            let stop_thread = stop.clone();
            let req_thread = requests.clone();
            let handle = thread::spawn(move || {
                while !stop_thread.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let mut buf = [0u8; 8192];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]).to_string();
                            let first = req.lines().next().unwrap_or("").to_string();
                            req_thread.fetch_add(1, Ordering::SeqCst);
                            let body = if first.starts_with("GET /api/bridge/status") {
                                json!({
                                    "ok": true,
                                    "config": {"race_url": "https://ccb.xctf.org.cn/api/ct/web/jeopardy_race/race/rid123"}
                                })
                                .to_string()
                            } else if first.starts_with("POST /api/v1/challenges/attempt") {
                                if pass {
                                    json!({
                                        "success": true,
                                        "data": {
                                            "status": "correct",
                                            "message": "ok",
                                            "data": {"is_pass": true, "is_duplicate": false, "score": 150}
                                        }
                                    })
                                    .to_string()
                                } else {
                                    json!({
                                        "success": true,
                                        "data": {
                                            "status": "incorrect",
                                            "message": "nope",
                                            "data": {"is_pass": false, "is_duplicate": false}
                                        }
                                    })
                                    .to_string()
                                }
                            } else {
                                json!({"success": false}).to_string()
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            MockPlatform {
                addr,
                stop,
                handle: Some(handle),
                requests,
            }
        }

        fn url(&self) -> String {
            self.addr.clone()
        }

        fn request_count(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }
    }

    impl Drop for MockPlatform {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn confirmed_swarm_line_records_ledger_flag_state_and_dedupes() {
        let (_dir, layout, root) = setup("confirmed");
        let mut state = state_two();
        let line = json!({
            "ts": "2020-01-01T00:00:00Z",
            "title": "Web Sign",
            "challenge_id": 101,
            "challenge_name": "Web Sign",
            "category": "Web",
            "flag": "flag{swarm_ok}",
            "submit_ok": true,
            "score": 120,
            "source": "swarm",
            "submit_response": {"is_pass": true, "is_duplicate": false, "status": "correct"}
        });
        write_lines(&root, &[line]);
        let now = store::now_ms();
        let summary =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(summary["ok"], true, "{summary}");
        assert_eq!(summary["new"], 1, "{summary}");
        assert_eq!(summary["verified"], 1, "{summary}");
        assert_eq!(summary["pending"], 0, "{summary}");
        assert_eq!(summary["submitted"], 0, "{summary}");

        let task = state.tasks.get("101").unwrap();
        assert!(task.solved);
        assert!(task.solved_by_me);
        assert_eq!(task.flag.as_deref(), Some("flag{swarm_ok}"));
        assert_eq!(task.solved_by.as_deref(), Some("swarm"));
        assert_eq!(task.verified_at, Some(1_577_836_800_000));
        assert_eq!(task.is_duplicate, Some(false));
        assert!(state.tasks.get("102").map(|t| !t.solved).unwrap_or(false));

        let ledger = ccb_archive::solved::list(&root).unwrap();
        assert_eq!(ledger["count"], 1, "{ledger}");
        let row = &ledger["entries"][0];
        assert_eq!(row["task_id"], "ctfd-101");
        assert_eq!(row["checkpoint_id"], "101");
        assert_eq!(row["title"], "Web Sign");
        assert_eq!(row["category"], "Web");
        assert_eq!(row["flag"], "flag{swarm_ok}");
        assert_eq!(row["solver"], "swarm");
        assert_eq!(row["source"], "swarm");
        assert_eq!(row["verified"], true);
        assert_eq!(row["is_duplicate"], false);
        assert_eq!(row["score"], 120);
        assert_eq!(row["verified_at"], 1_577_836_800_000u64);
        assert_eq!(row["submit_response"]["is_pass"], true);
        assert_eq!(row["submit_response"]["source"], "swarm-jsonl");
        assert_eq!(row["evidence"], "swarm-jsonl");

        // 再次同步：同一行不重复处理，不重复写账本。
        let again =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(again["new"], 0, "{again}");
        assert_eq!(again["verified"], 0, "{again}");
        assert_eq!(again["skipped"], 1, "{again}");
        assert_eq!(ccb_archive::solved::list(&root).unwrap()["count"], 1);
    }

    #[test]
    fn unconfirmed_swarm_line_is_pending_without_credentials_and_does_not_fake_solved() {
        let (_dir, layout, root) = setup("pending");
        let mut state = state_two();
        let pending_line = json!({
            "ts": "2020-01-01T00:00:00Z",
            "title": "crypto  aes",
            "challenge_id": null,
            "category": "Crypto",
            "flag": "flag{pending}",
            "submit_ok": false,
            "source": "swarm"
        });
        write_lines(&root, &[pending_line]);
        let now = store::now_ms();
        let summary =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(summary["verified"], 0, "{summary}");
        assert_eq!(summary["pending"], 1, "{summary}");
        assert_eq!(summary["submitted"], 0, "{summary}");
        let task = state.tasks.get("102").unwrap();
        assert!(!task.solved, "未确认不得标已解出");
        assert!(!task.solved_by_me);
        assert_eq!(task.flag, None);
        let ledger = ccb_archive::solved::list(&root).unwrap();
        assert_eq!(ledger["count"], 1, "{ledger}");
        let row = &ledger["entries"][0];
        assert_eq!(row["verified"], false);
        assert_eq!(row["pending"], true);
        assert_eq!(row["solver"], "swarm");
        assert_eq!(row["flag"], "flag{pending}");
        assert_eq!(row["task_id"], "ctfd-102");
        let reason = row["last_error"].as_str().unwrap_or("");
        assert!(reason.contains("缺少平台登录态"), "{reason}");

        // 随后出现平台确认行：升级为 verified，flag 落账并写入任务状态。
        let confirmed = json!({
            "ts": "2020-01-01T00:05:00Z",
            "title": "Crypto AES",
            "challenge_id": 102,
            "category": "Crypto",
            "flag": "flag{pending}",
            "submit_ok": true,
            "score": 200,
            "source": "swarm",
            "submit_response": {"status": "correct"}
        });
        append_line(&root, &confirmed);
        let later =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(later["verified"], 1, "{later}");
        let task = state.tasks.get("102").unwrap();
        assert!(task.solved);
        assert_eq!(task.flag.as_deref(), Some("flag{pending}"));
        assert_eq!(task.solved_by.as_deref(), Some("swarm"));
        let ledger = ccb_archive::solved::list(&root).unwrap();
        assert_eq!(ledger["count"], 1, "同题去重后仍是一条：{ledger}");
        assert_eq!(ledger["entries"][0]["verified"], true);
        assert_eq!(ledger["entries"][0]["pending"], false);
    }

    #[test]
    fn swarm_bad_unmatched_and_empty_flag_lines_are_reported() {
        let (_dir, layout, root) = setup("badlines");
        let mut state = state_two();
        let text = format!(
            "{}\n{}\n{}\n",
            "not json at all",
            json!({"title": "不存在的题", "flag": "flag{x}", "submit_ok": true}),
            json!({"title": "Web Sign", "flag": "   ", "submit_ok": true})
        );
        fs::write(root.join("solved-flags.jsonl"), text).unwrap();
        let now = store::now_ms();
        let summary =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(summary["ok"], true, "{summary}");
        assert_eq!(summary["verified"], 0, "{summary}");
        assert_eq!(summary["pending"], 0, "{summary}");
        assert_eq!(summary["unmatched"], 1, "{summary}");
        assert_eq!(
            summary["errors"].as_array().map(|e| e.len()).unwrap_or(0),
            3,
            "{summary}"
        );
        assert!(state.tasks.values().all(|t| !t.solved));
        assert!(
            ccb_archive::solved::list(&root).is_err()
                || ccb_archive::solved::list(&root).unwrap()["count"] == 0
        );
        // 同一轮（60s 内）再次同步：坏行/未匹配均跳过，不重复报错，不滋扰平台。
        let again =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(again["new"], 0, "{again}");
        assert_eq!(again["skipped"], 3, "{again}");
    }

    #[test]
    fn pending_line_is_verified_through_platform_attempt_and_not_resubmitted() {
        let (_dir, layout, root) = setup("attempt");
        let mut state = state_two();
        let mock = MockPlatform::start(true);
        let line = json!({
            "ts": "2020-01-01T00:00:00Z",
            "title": "Web Sign",
            "challenge_id": 101,
            "flag": "flag{verified_via_platform}",
            "submit_ok": false,
            "source": "swarm"
        });
        write_lines(&root, &[line]);
        let now = store::now_ms();
        let summary = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            &mock.url(),
            "tok-test-123",
            None,
            now,
        );
        assert_eq!(summary["submitted"], 1, "{summary}");
        assert_eq!(summary["verified"], 1, "{summary}");
        assert_eq!(summary["pending"], 0, "{summary}");
        assert_eq!(mock.request_count(), 2, "一次状态查询 + 一次提交");
        let task = state.tasks.get("101").unwrap();
        assert!(task.solved);
        assert_eq!(task.flag.as_deref(), Some("flag{verified_via_platform}"));
        assert_eq!(task.solved_by.as_deref(), Some("swarm"));
        assert_eq!(
            task.submit_url.as_deref(),
            Some("https://ccb.xctf.org.cn/saas/contest/web/contest/flag/rid123/ContestPage")
        );
        let ledger = ccb_archive::solved::list(&root).unwrap();
        assert_eq!(ledger["count"], 1, "{ledger}");
        let row = &ledger["entries"][0];
        assert_eq!(row["verified"], true);
        assert_eq!(row["solver"], "swarm");
        assert_eq!(row["submit_response"]["verdict"], "correct");
        assert_eq!(
            row["submit_url"],
            "https://ccb.xctf.org.cn/saas/contest/web/contest/flag/rid123/ContestPage"
        );
        assert_eq!(row["score"], 150);
        // 再同步：已确认行直接跳过，不再向平台提交。
        let again = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            &mock.url(),
            "tok-test-123",
            None,
            now,
        );
        assert_eq!(again["new"], 0, "{again}");
        assert_eq!(again["submitted"], 0, "{again}");
        assert_eq!(mock.request_count(), 2, "不得重复提交同一行");
    }

    #[test]
    fn pending_line_rejected_by_platform_stays_pending_and_visible() {
        let (_dir, layout, root) = setup("rejected");
        let mut state = state_two();
        let mock = MockPlatform::start(false);
        let line = json!({
            "title": "Web Sign",
            "flag": "flag{wrong_guess}",
            "submit_ok": false,
            "source": "swarm"
        });
        write_lines(&root, &[line]);
        let now = store::now_ms();
        let summary = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            &mock.url(),
            "tok-test-123",
            None,
            now,
        );
        assert_eq!(summary["submitted"], 1, "{summary}");
        assert_eq!(summary["verified"], 0, "{summary}");
        assert_eq!(summary["pending"], 1, "{summary}");
        assert!(!state.tasks.get("101").unwrap().solved);
        let ledger = ccb_archive::solved::list(&root).unwrap();
        let row = &ledger["entries"][0];
        assert_eq!(row["verified"], false);
        assert_eq!(row["pending"], true);
        let reason = row["last_error"].as_str().unwrap_or("");
        assert!(reason.contains("flag 错误"), "{reason}");
    }

    #[test]
    fn pending_line_retries_within_window_only_after_retry_interval() {
        let (_dir, layout, root) = setup("retry");
        let mut state = state_two();
        let mock = MockPlatform::start(true);
        write_lines(
            &root,
            &[
                json!({"title": "Web Sign", "flag": "flag{r}", "submit_ok": false, "source": "swarm"}),
            ],
        );
        let now = store::now_ms();
        // 先以无令牌归档为 pending；下一轮（限频窗口内）不重复处理。
        let first =
            sync_swarm_solved_inner(&root, &layout, "c20261225", &mut state, "", "", None, now);
        assert_eq!(first["pending"], 1, "{first}");
        let wait = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            &mock.url(),
            "tok",
            None,
            now + 1_000,
        );
        assert_eq!(wait["skipped"], 1, "{wait}");
        assert_eq!(wait["submitted"], 0, "{wait}");
        assert_eq!(mock.request_count(), 0);
        // 超过重试间隔后拿到令牌：通过平台校验转为 verified。
        let later = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            &mock.url(),
            "tok",
            None,
            now + SWARM_RETRY_MS + 1_000,
        );
        assert_eq!(later["verified"], 1, "{later}");
        assert!(state.tasks.get("101").unwrap().solved);
    }

    #[test]
    fn title_normalization_and_challenge_id_matching() {
        assert_eq!(
            normalize_match_text("  ＡＥＳ  密钥 "),
            normalize_match_text("aes密钥")
        );
        assert_eq!(normalize_match_text("Web\u{3000}Sign"), "websign");
        let state = state_two();
        let mut line = SwarmFlagLine {
            title: " Crypto\u{3000}AES ".into(),
            flag: "flag{x}".into(),
            ..Default::default()
        };
        let hit = match_swarm_task(&state, &line).unwrap();
        assert_eq!(hit.external_id, "102");

        line.title = String::new();
        line.challenge_name = String::new();
        line.challenge_id = "101".into();
        assert_eq!(match_swarm_task(&state, &line).unwrap().external_id, "101");

        line.challenge_id = "ctfd-102".into();
        assert_eq!(match_swarm_task(&state, &line).unwrap().external_id, "102");

        line.challenge_id = "999".into();
        assert!(match_swarm_task(&state, &line).is_none());
    }

    #[test]
    fn parse_swarm_line_reads_iso_and_epoch_timestamps() {
        assert_eq!(
            parse_iso_ms("2026-12-27T02:00:00Z"),
            Some(1_798_336_800_000)
        );
        assert_eq!(
            parse_iso_ms("2026-12-27T10:00:00+08:00"),
            Some(1_798_336_800_000)
        );
        assert_eq!(
            parse_iso_ms("2026-12-27T02:00:00.250Z"),
            Some(1_798_336_800_250)
        );
        assert_eq!(parse_iso_ms("not-a-date"), None);
        assert_eq!(
            parse_ts_ms(Some(&json!(1_798_336_800u64))),
            Some(1_798_336_800_000)
        );
        assert_eq!(
            parse_ts_ms(Some(&json!(1_798_336_800_000u64))),
            Some(1_798_336_800_000)
        );
        let parsed = parse_swarm_line(
            &json!({
                "ts": "2026-12-27T02:00:00Z",
                "challenge_id": "101",
                "flag": "  flag{x}  ",
                "submit_ok": true,
                "submit_response": "{\"is_pass\": true}"
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(parsed.flag, "flag{x}");
        assert_eq!(parsed.challenge_id, "101");
        assert!(parsed.submit_ok);
        assert_eq!(parsed.submit_response.as_ref().unwrap()["is_pass"], true);
        assert_eq!(parsed.ts_ms, Some(1_798_336_800_000));
        assert!(parse_swarm_line("   ").is_err());
        assert!(parse_swarm_line("[]").is_err());
    }

    #[test]
    fn apply_ledger_enrichment_uses_only_verified_entries() {
        let (_dir, _layout, root) = setup("enrich");
        let mut state = state_two();
        let mut pending = ccb_archive::solved::SolvedEntry {
            contest: "c20261225".into(),
            task_id: "ctfd-101".into(),
            checkpoint_id: "101".into(),
            title: "Web Sign".into(),
            flag: "flag{p}".into(),
            solver: "swarm".into(),
            verified: false,
            pending: true,
            ..Default::default()
        };
        pending.updated_ms = 10;
        ccb_archive::solved::record_solved(&root, pending).unwrap();
        let ledger = ccb_archive::solved::read_entries(&root).unwrap();
        let task = state.tasks.get_mut("101").unwrap();
        apply_ledger_enrichment(task, &ledger, "c20261225");
        assert!(!task.solved);
        assert_eq!(task.flag, None);

        let verified = ccb_archive::solved::SolvedEntry {
            contest: "c20261225".into(),
            task_id: "ctfd-101".into(),
            checkpoint_id: "101".into(),
            title: "Web Sign".into(),
            flag: "flag{v}".into(),
            solver: "btfly".into(),
            verified: true,
            is_duplicate: Some(false),
            verified_at: Some(500),
            solved_at: Some(500),
            submit_url: Some(
                "https://ccb.xctf.org.cn/saas/contest/web/contest/flag/rid/ContestPage".into(),
            ),
            ..Default::default()
        };
        ccb_archive::solved::record_solved(&root, verified).unwrap();
        let ledger = ccb_archive::solved::read_entries(&root).unwrap();
        let task = state.tasks.get_mut("101").unwrap();
        apply_ledger_enrichment(task, &ledger, "c20261225");
        assert!(task.solved);
        assert!(task.solved_by_me);
        assert_eq!(task.flag.as_deref(), Some("flag{v}"));
        assert_eq!(task.solved_by.as_deref(), Some("btfly"));
        assert_eq!(task.verified_at, Some(500));
        assert_eq!(task.solved_ms, Some(500));
        assert_eq!(task.is_duplicate, Some(false));
        assert!(
            task.submit_url
                .as_deref()
                .unwrap()
                .ends_with("/ContestPage")
        );
    }

    #[test]
    fn swarm_file_resolution_prefers_workspace_then_install_path() {
        let (_dir, layout, root) = setup("filepath");
        let cfg = Config::default();
        let fallback = swarm_solved_file(&layout, &root, &cfg);
        assert!(
            fallback.ends_with(Path::new("01-Swarm/extension/solved-flags.jsonl")),
            "{fallback:?}"
        );
        assert!(fallback.starts_with(layout.install_root()), "{fallback:?}");

        fs::write(root.join("solved-flags.jsonl"), "").unwrap();
        assert_eq!(
            swarm_solved_file(&layout, &root, &cfg),
            root.join("solved-flags.jsonl")
        );

        let mut custom = Config::default();
        let custom_path = root.join("custom-swarm.jsonl");
        custom.swarm_solved_path = custom_path.to_string_lossy().to_string();
        assert_eq!(swarm_solved_file(&layout, &root, &custom), custom_path);
        custom.swarm_solved_path = "01-Swarm/extension/other.jsonl".into();
        assert_eq!(
            swarm_solved_file(&layout, &root, &custom),
            layout.install_root().join("01-Swarm/extension/other.jsonl")
        );
    }

    #[test]
    fn swarm_verified_writes_archive_receipt_proof_when_workspace_available() {
        let dir = TempDir::new("receipt");
        let base = dir.0.clone();
        let layout = Layout::from_base(&base);
        let root = base.join("workspace");
        let workspace_id = {
            let archive = Archive::init(&root).unwrap();
            archive.contest("c1", "模拟赛").unwrap();
            archive.task("c1", "ctfd-101", "Web", "Web Sign").unwrap();
            archive.workspace_id().unwrap().to_string()
        };
        let ws = tools::Workspace::open(&root, &workspace_id).unwrap();
        let mut state = state_two();
        let target = SwarmTarget {
            ext: "101".into(),
            task_id: "ctfd-101".into(),
            title: "Web Sign".into(),
            category: "Web".into(),
            value: 100,
            checkpoint: "101".into(),
            blood: None,
        };
        let now = store::now_ms();
        let entry = swarm_verified(
            &root,
            &layout,
            "c1",
            Some(&ws),
            &mut state,
            &target,
            "flag{swarm_receipt}",
            None,
            now,
            false,
            Some(json!({"verdict": "correct", "is_pass": true, "is_duplicate": false})),
            None,
            "abcdef0123456789abcdef01",
            now,
        )
        .unwrap();
        assert!(entry.verified);
        assert!(state.tasks.get("101").unwrap().solved);
        let verified = ws
            .call("verify", &["c1".into(), "ctfd-101".into()])
            .unwrap();
        let records = verified["records"].as_array().unwrap();
        let last = records.last().unwrap();
        assert_eq!(last["annotation"]["outcome"], "correct", "{last}");
        assert_eq!(last["annotation"]["origin"], "platform-api", "{last}");
        assert!(
            last["annotation"]["stage"]
                .as_str()
                .unwrap_or("")
                .starts_with("swarm-"),
            "{last}"
        );
        let proof = platform_dir(&layout)
            .join("tmp")
            .join("swarm-abcdef0123456789abcdef01.json");
        assert!(proof.is_file(), "回执凭据文件应存在：{proof:?}");
        let proof_json: Value = serde_json::from_slice(&fs::read(&proof).unwrap()).unwrap();
        assert_eq!(proof_json["flag"], "flag{swarm_receipt}");
        drop(ws);
    }

    #[test]
    fn missing_swarm_file_is_silent() {
        let (_dir, layout, root) = setup("missing");
        let mut state = state_two();
        let summary = sync_swarm_solved_inner(
            &root,
            &layout,
            "c20261225",
            &mut state,
            "",
            "",
            None,
            store::now_ms(),
        );
        assert_eq!(summary["ok"], true, "{summary}");
        assert_eq!(summary["skipped"], "missing", "{summary}");
        assert!(state.tasks.values().all(|t| !t.solved));
    }
}

#[cfg(test)]
#[path = "platform_tests.rs"]
mod platform_tests;

#[cfg(test)]
mod b2_tests {
    use super::*;
    use ccb_archive::Archive;
    use ccb_domain::layout::Layout;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    const TOKEN: &str = "ctfd-local-test-token-123456";

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "ccb-b2-{tag}-{}-{}-{}",
                std::process::id(),
                store::now_ms(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Env {
        _dir: TempDir,
        layout: Layout,
        root: PathBuf,
        secret: PathBuf,
        workspace_id: String,
    }

    fn env(tag: &str) -> Env {
        let dir = TempDir::new(tag);
        let base = dir.0.clone();
        let layout = Layout::from_base(&base);
        let root = base.join("workspace");
        let workspace_id = {
            let archive = Archive::init(&root).unwrap();
            archive.workspace_id().unwrap().to_string()
        };
        let secret = base.join("secret");
        fs::create_dir_all(&secret).unwrap();
        Env {
            _dir: dir,
            layout,
            root,
            secret,
            workspace_id,
        }
    }

    fn call(e: &Env, op: &str, payload: Value) -> ccb_archive::Result<Value> {
        crate::request_at(&e.layout, &e.secret, &e.root, &e.workspace_id, op, &payload)
    }

    /// 让蜂群 `.env` 的最终写入必然失败：`.env` 被目录占位，配置保存仍应成功并结构化报告该失败。
    fn block_swarm_env(e: &Env) {
        let ext = e.layout.install_root().join("01-Swarm").join("extension");
        fs::create_dir_all(&ext).unwrap();
        fs::write(ext.join(".env.example"), "CTFD_URL=http://old\n").unwrap();
        fs::create_dir_all(ext.join(".env")).unwrap();
    }

    fn patch_binding(e: &Env, contest: &str, fields: Value) {
        let path = platform_dir(&e.layout).join("bindings.json");
        let mut doc = store::read_json(&path).unwrap();
        let target = doc["bindings"][contest].as_object_mut().unwrap();
        for (k, v) in fields.as_object().unwrap() {
            target.insert(k.clone(), v.clone());
        }
        store::write_json(&path, &doc).unwrap();
        status::clear_bindings_cache();
    }

    #[test]
    fn legacy_config_auto_migrates_to_binding_and_keeps_old_success_as_stale() {
        let e = env("legacy-migrate");
        let now = store::now_ms();
        let old = now.saturating_sub(600_000);
        let legacy = json!({
            "schema": CONFIG_SCHEMA,
            "kind": "ctfd",
            "base_url": "http://127.0.0.1:9",
            "contest": "c1",
            "auto_sync": true,
            "swarm_direct": false,
            "last_sync_ms": old,
            "last_error": null,
            "updated_ms": old,
        });
        store::write_json(&config_path(&e.layout), &legacy).unwrap();
        save_token(&e.secret, TOKEN).unwrap();
        let info = call(&e, "platform-info", json!({"contest": "c1"})).unwrap();
        assert_eq!(
            info["config"]["has_token"], true,
            "旧版 token 应继续可用: {info}"
        );
        assert_eq!(info["config"]["base_url"], "http://127.0.0.1:9");
        assert_eq!(info["config"]["last_success_ms"], old);
        assert_eq!(info["config"]["stale"], true);
        assert!(
            platform_dir(&e.layout).join("bindings.json").is_file(),
            "旧配置应自动迁移为按赛事绑定"
        );
        let st = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st["status"], "unchecked");
        assert_eq!(st["status_label"], "数据已过期 · 需重新验证");
        assert_eq!(st["token_state"], "saved");
        assert!(!st.to_string().contains(TOKEN));
        let info2 = call(&e, "platform-info", json!({"contest": "c1"})).unwrap();
        assert_eq!(info2["config"]["gate"]["status"], "unchecked");
        assert_eq!(info2["config"]["gate"]["migrated_from_legacy"], true);
    }

    #[test]
    fn save_binding_reports_saved_and_swarm_env_failure_separately() {
        let e = env("save-swarm");
        block_swarm_env(&e);
        let saved = call(
            &e,
            "platform-save",
            json!({
                "contest": "c1",
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:9",
                "token": TOKEN,
                "auto_sync": true,
                "apply_swarm": true
            }),
        )
        .unwrap();
        assert_eq!(saved["ok"], true, "saved={saved}");
        assert_eq!(saved["saved"], true);
        assert_eq!(
            saved["config_saved"], true,
            "配置写入成功必须与后续步骤分开"
        );
        assert_eq!(saved["swarm_env_updated"], false);
        assert!(
            saved["swarm_env_error"].as_str().is_some(),
            "蜂群写入失败需结构化返回: {saved}"
        );
        assert!(
            saved["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("蜂群")),
            "warnings={saved}"
        );
        assert_eq!(saved["config"]["contest"], "c1");
        assert_eq!(saved["config"]["base_url"], "http://127.0.0.1:9");
        assert_eq!(saved["config"]["last_sync_ms"], 0);
        assert_eq!(saved["config"]["last_success_ms"], 0);
        assert_eq!(saved["config"]["last_sync_ok"], Value::Null);
        assert_eq!(saved["config"]["stale"], true);
        assert_eq!(saved["config"]["freshness"], "never");
        assert!(!saved.to_string().contains(TOKEN));
        let persisted = store::read_json(&platform_dir(&e.layout).join("bindings.json")).unwrap();
        assert_eq!(
            persisted["bindings"]["c1"]["base_url"],
            "http://127.0.0.1:9"
        );
    }

    #[test]
    fn legacy_save_reports_config_saved_when_swarm_env_fails() {
        let e = env("legacy-swarm");
        block_swarm_env(&e);
        let saved = call(
            &e,
            "platform-save",
            json!({
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:9",
                "token": TOKEN,
                "apply_swarm": true
            }),
        )
        .unwrap();
        assert_eq!(saved["ok"], true, "legacy saved={saved}");
        assert_eq!(saved["saved"], true);
        assert_eq!(saved["config_saved"], true);
        assert_eq!(saved["swarm_env_updated"], false);
        assert!(saved["swarm_env_error"].as_str().is_some(), "saved={saved}");
        assert_eq!(saved["config"]["base_url"], "http://127.0.0.1:9");
        let info = call(&e, "platform-info", json!({})).unwrap();
        assert_eq!(info["config"]["base_url"], "http://127.0.0.1:9");
        assert_eq!(info["config"]["last_sync_ok"], Value::Null);
        assert_eq!(info["config"]["last_success_ms"], 0);
        assert_eq!(info["config"]["stale"], true);
        assert_eq!(info["config"]["freshness"], "never");

        // 旧全局配置切换平台地址时，旧同步成功时间不得沿用。
        let cfg_path = config_path(&e.layout);
        let mut cfg = store::read_json(&cfg_path).unwrap();
        cfg["last_sync_ms"] = json!(store::now_ms());
        cfg["last_error"] = Value::Null;
        store::write_json(&cfg_path, &cfg).unwrap();
        let info = call(&e, "platform-info", json!({})).unwrap();
        assert_eq!(info["config"]["stale"], false, "近期同步应新鲜: {info}");
        assert_eq!(info["config"]["freshness"], "fresh");
        let saved2 = call(
            &e,
            "platform-save",
            json!({
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:10",
                "apply_swarm": false
            }),
        )
        .unwrap();
        assert_eq!(saved2["config"]["last_sync_ms"], 0);
        assert_eq!(saved2["config"]["last_success_ms"], 0);
        assert_eq!(saved2["config"]["last_sync_ok"], Value::Null);
        assert_eq!(saved2["config"]["stale"], true);
        assert_eq!(saved2["config"]["freshness"], "never");
    }

    #[test]
    fn status_exposes_stale_last_success_and_failure_without_fake_green() {
        let e = env("status-facts");
        let saved = call(
            &e,
            "platform-save",
            json!({
                "contest": "c1",
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:9",
                "token": TOKEN,
                "auto_sync": true,
                "apply_swarm": false
            }),
        )
        .unwrap();
        assert_eq!(saved["config_saved"], true);
        assert!(saved["swarm_env_error"].is_null());

        let st0 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st0["status"], "unchecked");
        assert_eq!(st0["last_sync_ok"], Value::Null);
        assert_eq!(st0["last_success_ms"], 0);
        assert_eq!(st0["stale"], true);
        assert_eq!(st0["freshness"], "never");
        assert_eq!(st0["data_stale"], true);
        assert_eq!(st0["data_freshness"], "never");
        assert_eq!(st0["verified_recently"], false);
        assert_eq!(st0["connected"], false);
        assert_eq!(st0["sync_facts"]["last_sync_ok"], Value::Null);
        assert_eq!(st0["task_count"], 0);
        assert_eq!(st0["has_task_data"], false);
        assert_eq!(st0["config"]["last_sync_ok"], Value::Null);

        // 旧同步成功（10 分钟前）不得把状态亮绿。
        let now = store::now_ms();
        let old = now.saturating_sub(600_000);
        patch_binding(
            &e,
            "c1",
            json!({
                "last_sync_ms": old,
                "paused": false,
                "gate": {"status": "ok", "ok": true, "checked_ms": old, "elapsed_ms": 1, "checks": [], "missing": [], "error_kind": null, "message": ""},
                "health": {"last_ok_ms": old, "last_success_ms": old, "last_attempt_ms": old, "last_attempt_ok": true, "last_sync_ok": true, "last_failure_ms": 0, "last_error": null, "error_kind": null, "retry_after_ms": 0, "next_attempt_ms": 0, "consecutive_failures": 0}
            }),
        );
        let st1 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st1["status"], "unchecked", "旧同步不得显示 ok: {st1}");
        assert!(
            st1["status_label"].as_str().unwrap().contains("过期"),
            "st1={st1}"
        );
        assert_eq!(st1["connected"], false);
        assert_eq!(st1["sync_available"], false);
        assert_eq!(st1["stale"], true);
        assert_eq!(st1["freshness"], "stale");
        assert_eq!(st1["data_stale"], true);
        assert_eq!(st1["data_freshness"], "stale");
        assert_eq!(st1["verified_recently"], false);
        assert_eq!(st1["last_sync_ok"], true, "成功事实仍如实保留");
        assert_eq!(st1["last_success_ms"], old);
        assert!(st1["data_age_ms"].as_u64().unwrap() >= 600_000);

        // 近期同步成功：新鲜且可用。
        let fresh = store::now_ms();
        patch_binding(
            &e,
            "c1",
            json!({
                "last_sync_ms": fresh,
                "gate": {"status": "ok", "ok": true, "checked_ms": fresh, "elapsed_ms": 1, "checks": [], "missing": [], "error_kind": null, "message": ""},
                "health": {"last_ok_ms": fresh, "last_success_ms": fresh, "last_attempt_ms": fresh, "last_attempt_ok": true, "last_sync_ok": true, "last_failure_ms": 0, "last_error": null, "error_kind": null, "retry_after_ms": 0, "next_attempt_ms": 0, "consecutive_failures": 0}
            }),
        );
        let st2 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st2["status"], "ok");
        assert_eq!(st2["connected"], true);
        assert_eq!(st2["sync_available"], true);
        assert_eq!(st2["stale"], false);
        assert_eq!(st2["freshness"], "fresh");
        assert_eq!(st2["data_stale"], false);
        assert_eq!(st2["data_freshness"], "fresh");
        assert_eq!(st2["verified_recently"], true);
        assert_eq!(st2["last_sync_ok"], true);
        assert_eq!(st2["last_success_ms"], fresh);

        // 最近一次同步失败：保留上次成功时间，但不得亮绿。
        let fail_at = store::now_ms();
        patch_binding(
            &e,
            "c1",
            json!({
                "last_sync_ms": fresh,
                "last_error": "平台返回 502",
                "gate": {"status": "ok", "ok": true, "checked_ms": fresh, "elapsed_ms": 1, "checks": [], "missing": [], "error_kind": null, "message": ""},
                "health": {"last_ok_ms": fresh, "last_success_ms": fresh, "last_attempt_ms": fail_at, "last_attempt_ok": false, "last_sync_ok": false, "last_failure_ms": fail_at, "last_error": "平台返回 502", "error_kind": "server", "retry_after_ms": 0, "next_attempt_ms": 0, "consecutive_failures": 1}
            }),
        );
        let st3 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st3["status"], "failed", "st3={st3}");
        assert_eq!(st3["connected"], false);
        assert_eq!(st3["sync_available"], false);
        assert_eq!(st3["last_sync_ok"], false);
        assert_eq!(st3["last_success_ms"], fresh, "上次成功时间不得被抹掉");
        assert_eq!(st3["last_failure_ms"], fail_at);
        assert_eq!(st3["verified_recently"], false);
        assert_eq!(st3["data_stale"], false, "数据仍算新鲜但最近同步失败");
    }

    #[test]
    fn save_resets_old_sync_history_on_target_change() {
        let e = env("target-change");
        call(
            &e,
            "platform-save",
            json!({
                "contest": "c1",
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:9",
                "token": TOKEN,
                "auto_sync": true,
                "apply_swarm": false
            }),
        )
        .unwrap();
        let now = store::now_ms();
        patch_binding(
            &e,
            "c1",
            json!({
                "last_sync_ms": now,
                "paused": false,
                "gate": {"status": "ok", "ok": true, "checked_ms": now, "elapsed_ms": 1, "checks": [], "missing": [], "error_kind": null, "message": ""},
                "health": {"last_ok_ms": now, "last_success_ms": now, "last_attempt_ms": now, "last_attempt_ok": true, "last_sync_ok": true, "last_failure_ms": 0, "last_error": null, "error_kind": null, "retry_after_ms": 0, "next_attempt_ms": 0, "consecutive_failures": 0}
            }),
        );
        let st0 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st0["status"], "ok");

        let saved = call(
            &e,
            "platform-save",
            json!({
                "contest": "c1",
                "kind": "ctfd",
                "base_url": "http://127.0.0.1:10",
                "auto_sync": true,
                "apply_swarm": false
            }),
        )
        .unwrap();
        assert_eq!(saved["config_saved"], true);
        assert_eq!(
            saved["config"]["last_sync_ms"], 0,
            "更换地址后不得沿用旧同步时间"
        );
        assert_eq!(saved["config"]["last_success_ms"], 0);
        assert_eq!(saved["config"]["last_sync_ok"], Value::Null);
        assert_eq!(saved["config"]["stale"], true);
        assert_eq!(saved["config"]["freshness"], "never");
        let st1 = call(&e, "platform-status", json!({"contest": "c1"})).unwrap();
        assert_eq!(st1["status"], "unchecked");
        assert_eq!(st1["last_success_ms"], 0);
        assert_eq!(st1["last_sync_ok"], Value::Null);
        assert_eq!(st1["stale"], true);
        assert_eq!(st1["connected"], false);
    }
}
