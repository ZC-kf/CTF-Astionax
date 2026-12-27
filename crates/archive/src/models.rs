//! 模型设置中心：接口档案、DPAPI 凭据、`.env` 保留式写入、状态推导与撤销。
//!
//! 入口为 [`request`]（由 `archive-host local-request models-*` 转发）与便于测试注入
//! 布局/凭据目录的 [`request_at`]。凭据只以 DPAPI 密文落盘，日志与返回值不回显明文。
use crate::{
    Result,
    files::{atomic, now},
};
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const MODELS_SCHEMA: &str = "ccb-models/1";
const APPS: [&str; 3] = ["swarm", "btfly", "console"];
const VENDORS: [&str; 12] = [
    "anthropic",
    "openai",
    "deepseek",
    "minimax",
    "glm",
    "openrouter",
    "google",
    "azure",
    "bedrock",
    "zen",
    "self-hosted",
    "custom",
];
const PROTOCOLS: [&str; 7] = [
    "openai-chat",
    "responses",
    "anthropic-messages",
    "google",
    "native",
    "custom",
    "unknown",
];
const MAX_BACKUPS: usize = 3;
const MAX_BASE_URL: usize = 700;
const MAX_SECRET: usize = 4096;
const CHECK_TIMEOUT_MS: u32 = 8000;
const DETAIL_MAX_CHARS: usize = 200;
const MAX_LISTED_MODELS: usize = 200;
const MAX_MODEL_ID_CHARS: usize = 300;
const WINHTTP_TIMEOUT_CODE: i32 = 12002;
const CHANGED_LABEL: &str = "配置已在外部修改，待重新读取/保存";
const CONSOLE_AI_TIMEOUT_MS: u32 = 30_000;
const CONSOLE_AI_MAX_QUESTION_CHARS: usize = 2000;
const CONSOLE_AI_MAX_SYSTEM_CHARS: usize = 8000;
const CONSOLE_AI_MAX_CONTEXT_BYTES: usize = 32 * 1024;
const CONSOLE_AI_MAX_BODY_BYTES: usize = 512 * 1024;
const CONSOLE_AI_MAX_TEXT_CHARS: usize = 8000;
const CONSOLE_SYSTEM_PROMPT: &str = "你是中控台的本地调度助手，只依据提供的本地赛况摘要给出可执行的本地调度建议（优先级、先做什么、风险）；不编造摘要之外的信息，不输出密钥或令牌，不提供攻击步骤，也不向任何平台自动写入。";
const CONSOLE_DEFAULT_QUESTION: &str = "请根据以上赛况给出当前最优先的 3–5 条调度建议。";
const SWARM_SECRET_KEYS: [&str; 6] = [
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "OPENCODE_ZEN_API_KEY",
    "AWS_BEARER_TOKEN",
];
const BTFLY_MODEL_KEYS: [&str; 2] = ["CTF_UPSTREAM_MODEL_BASE_URL", "CTF_MODEL_ID"];
const CONSOLE_ROLES: [&str; 3] = ["agent", "assistant", "autopilot"];
const CONSOLE_REASONING: [&str; 4] = ["off", "low", "medium", "high"];
const SWARM_REASONING: [&str; 4] = ["low", "medium", "high", "max"];
const SWARM_BACKENDS: [&str; 3] = ["api", "claude-sdk", "codex"];
const SWARM_API_PROTOCOLS: [&str; 5] = [
    "openai-chat",
    "responses",
    "openai-responses",
    "custom",
    "unknown",
];
const MAX_SWARM_MODELS: usize = 12;
const MAX_BTFLY_PROFILES: usize = 8;
const BTFLY_REASONING_NOTE: &str = "BTFLy 1.3.1 无思考深度参数，不支持设置思考深度";
const SWARM_RESTART_NOTE: &str = "已写入蜂群配置；需要重启正在运行的蜂群后生效";
const BTFLY_RESTART_NOTE: &str = "已写入 BTFLy 配置；需要完全退出并重启 CTF-BTFly 后生效";
/// 余额自动查询（V-P1-15）：缓存 10 分钟、单次 5 秒超时，只请求白名单官方地址。
const BALANCE_TTL_MS: u64 = 10 * 60 * 1000;
const BALANCE_TIMEOUT_MS: u32 = 5000;
const BALANCE_CACHE_SCHEMA: &str = "ccb-models-balance-cache/1";
const BALANCE_CACHE_FILE: &str = "models-balance-cache.json";
const DEEPSEEK_BALANCE_URL: &str = "https://api.deepseek.com/user/balance";
const MOONSHOT_BALANCE_URL: &str = "https://api.moonshot.cn/v1/users/me/balance";
const SILICONFLOW_BALANCE_URL: &str = "https://api.siliconflow.cn/v1/user/info";
const OPENROUTER_BALANCE_URL: &str = "https://openrouter.ai/api/v1/credits";
const BALANCE_LOW_CNY: f64 = 5.0;
const BALANCE_MAX_ITEMS: usize = 8;
/// 能力批量探测（V-P1-17）：单次最多探测的接口数，避免一次点击发出过多付费请求。
const PROBE_BATCH_LIMIT: usize = 20;

// ---------------------------------------------------------------------------
// 入口与凭据目录
// ---------------------------------------------------------------------------

/// 本机凭据目录：`%LOCALAPPDATA%\CCB-ZC\models`（可用 `CCB_MODELS_SECRET_DIR` 覆盖，便于测试与冒烟）。
pub fn default_secret_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("CCB_MODELS_SECRET_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .ok_or("缺少本机凭据目录")?;
    Ok(PathBuf::from(base).join("CCB-ZC").join("models"))
}

fn current_layout() -> Layout {
    let exe = std::env::current_exe().unwrap_or_default();
    Layout::resolve(&exe)
}

/// `local-request` 的 models-* 入口（生产路径：自解析布局与默认凭据目录）。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let layout = current_layout();
    let secret_dir = default_secret_dir()?;
    request_at(&layout, &secret_dir, op, args)
}

/// 按 op 分发；`secret_dir` 由调用方注入，测试绝不触碰真实用户目录。
pub fn request_at(layout: &Layout, secret_dir: &Path, op: &str, args: &[String]) -> Result<Value> {
    match op {
        "models-info" => {
            expect(args, op, 0)?;
            models_info_at(layout, secret_dir)
        }
        "models-save-interface" => {
            expect(args, op, 1)?;
            models_save_interface_at(layout, secret_dir, &args[0])
        }
        "models-delete-interface" => {
            expect(args, op, 1)?;
            models_delete_interface_at(layout, secret_dir, &args[0])
        }
        "models-set-secret" => {
            expect(args, op, 2)?;
            models_set_secret_at(layout, secret_dir, &args[0], &args[1])
        }
        "models-clear-secret" => {
            expect(args, op, 1)?;
            models_clear_secret_at(layout, secret_dir, &args[0])
        }
        "models-preview-apply" => {
            expect(args, op, 3)?;
            models_preview_apply_at(layout, secret_dir, &args[0], &args[1], &args[2])
        }
        "models-apply" => {
            expect(args, op, 3)?;
            models_apply_at(layout, secret_dir, &args[0], &args[1], &args[2])
        }
        "models-undo" => {
            expect(args, op, 1)?;
            models_undo_at(layout, secret_dir, &args[0])
        }
        "models-status" => {
            expect(args, op, 1)?;
            models_status_at(layout, secret_dir, &args[0])
        }
        "models-check" => {
            expect(args, op, 1)?;
            models_check_at(layout, secret_dir, &args[0])
        }
        "models-clear-app" => {
            expect(args, op, 1)?;
            models_clear_app_at(layout, secret_dir, &args[0])
        }
        "console-ai" => {
            expect(args, op, 1)?;
            console_ai_at(layout, secret_dir, &args[0])
        }
        "models-binding-set" => {
            expect(args, op, 1)?;
            models_binding_set_at(layout, secret_dir, &args[0])
        }
        "models-binding-apply" => {
            if args.len() > 1 {
                return Err("models-binding-apply 参数数量错误".into());
            }
            let raw = args.first().map(String::as_str).unwrap_or("{}");
            models_binding_apply_at(layout, secret_dir, raw)
        }
        "models-duplicates" => {
            expect(args, op, 0)?;
            models_duplicates_at(layout, secret_dir)
        }
        "models-merge" => {
            expect(args, op, 1)?;
            models_merge_at(layout, secret_dir, &args[0])
        }
        "models-check-draft" => {
            expect(args, op, 1)?;
            models_check_draft_at(layout, secret_dir, &args[0])
        }
        "models-balance" => {
            if args.len() > 1 {
                return Err("models-balance 参数数量错误".into());
            }
            let raw = args.first().map(String::as_str).unwrap_or("{}");
            models_balance_at(layout, secret_dir, raw)
        }
        "models-probe-batch" => {
            if args.len() > 1 {
                return Err("models-probe-batch 参数数量错误".into());
            }
            let raw = args.first().map(String::as_str).unwrap_or("{}");
            models_probe_batch_at(layout, secret_dir, raw)
        }
        "billing-overview" => {
            if args.len() > 1 {
                return Err("billing-overview 参数数量错误".into());
            }
            let raw = args.first().map(String::as_str).unwrap_or("{}");
            billing_overview_at(layout, secret_dir, raw)
        }
        _ => Err("无此模型设置命令".into()),
    }
}

fn expect(args: &[String], op: &str, n: usize) -> Result<()> {
    if args.len() != n {
        return Err(format!("{op} 参数数量错误").into());
    }
    Ok(())
}

fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

fn app_label(app: &str) -> &str {
    match app {
        "swarm" => "蜂群",
        "btfly" => "BTFly 1.3.1",
        "console" => "中控台",
        other => other,
    }
}

fn env_path(layout: &Layout, app: &str) -> Result<PathBuf> {
    let root = layout.install_root();
    Ok(match app {
        "swarm" => root.join("01-Swarm").join("extension").join(".env"),
        "btfly" => root.join("03-BTFly").join("config").join(".env"),
        _ => return Err("不支持的应用".into()),
    })
}

fn sibling_name(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn example_path(env: &Path) -> PathBuf {
    sibling_name(env, ".example")
}

fn tmp_path(env: &Path) -> PathBuf {
    sibling_name(env, &format!(".ccb-tmp-{}", std::process::id()))
}

fn load_env_text(env: &Path) -> Result<Option<String>> {
    match fs::read(env) {
        Ok(bytes) => {
            let text = String::from_utf8(bytes)
                .map_err(|_| "环境文件不是有效的 UTF-8 文本".to_string())?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("无法读取环境文件 {}：{e}", plain(env)).into()),
    }
}

// ---------------------------------------------------------------------------
// .env 文档：保留注释、空行、未知键与行尾风格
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

/// 解析 `KEY=VALUE` 行；注释、空行、无 `=` 的行返回 `None`。
fn parse_pair(line: &str) -> Option<(String, String)> {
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

    fn get(&self, key: &str) -> Option<String> {
        self.lines
            .iter()
            .find_map(|line| match parse_pair(&line.text) {
                Some((k, v)) if k == key => Some(v),
                _ => None,
            })
    }

    fn has_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// 设置/替换键值；返回是否真的改动了行内容。
    fn set(&mut self, key: &str, value: &str) -> bool {
        let new_text = format!("{key}={value}");
        let mut changed = false;
        let mut found = false;
        for line in &mut self.lines {
            if let Some((k, _)) = parse_pair(&line.text)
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

    /// 删除所有同名键值行；返回是否真的删掉了内容。
    fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines
            .retain(|line| !matches!(parse_pair(&line.text), Some((k, _)) if k == key));
        self.lines.len() != before
    }
}

/// `.env.example` 的占位值判定（`replace-with`、`sk-...`、`sk-ant-...`、`your-`、`ctfd_your`）。
fn is_placeholder(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("replace-with")
        || lower.contains("sk-...")
        || lower.contains("sk-ant-...")
        || lower.contains("your-")
        || lower.contains("your_")
        || lower.contains("ctfd_your")
}

fn live_value(doc: &EnvDoc, key: &str) -> bool {
    doc.get(key)
        .is_some_and(|v| !v.trim().is_empty() && !is_placeholder(&v))
}

// ---------------------------------------------------------------------------
// models.json
// ---------------------------------------------------------------------------

fn models_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("models.json")
}

fn default_app() -> Value {
    json!({"interface": null, "model": null, "saved_ms": null, "last_check": null})
}

fn default_models() -> Value {
    json!({
        "schema": MODELS_SCHEMA,
        "interfaces": [],
        "apps": {
            "swarm": default_app(),
            "btfly": default_app(),
            "console": default_app(),
        },
        "checks": {},
    })
}

fn normalize_models_map(map: &mut Map<String, Value>) {
    map.insert("schema".to_string(), json!(MODELS_SCHEMA));
    let interfaces_ok = map.get("interfaces").is_some_and(Value::is_array);
    if !interfaces_ok {
        map.insert("interfaces".to_string(), json!([]));
    }
    let checks_ok = map.get("checks").is_some_and(Value::is_object);
    if !checks_ok {
        map.insert("checks".to_string(), json!({}));
    }
    let apps_ok = map.get("apps").is_some_and(Value::is_object);
    if !apps_ok {
        map.insert("apps".to_string(), json!({}));
    }
    if let Some(apps) = map.get_mut("apps").and_then(Value::as_object_mut) {
        for app in APPS {
            let entry = apps.entry(app.to_string()).or_insert_with(default_app);
            if !entry.is_object() {
                *entry = default_app();
            }
            if let Some(obj) = entry.as_object_mut() {
                for key in ["interface", "model", "saved_ms", "last_check"] {
                    obj.entry(key.to_string()).or_insert(Value::Null);
                }
            }
        }
    }
}

fn read_models(layout: &Layout) -> Value {
    if let Ok(text) = fs::read_to_string(models_path(layout))
        && let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&text)
        && map.get("schema").and_then(Value::as_str) == Some(MODELS_SCHEMA)
    {
        normalize_models_map(&mut map);
        return Value::Object(map);
    }
    default_models()
}

fn write_models(layout: &Layout, models: &Value) -> Result<()> {
    let dir = layout.settings_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建配置目录 {}：{e}", plain(&dir)))?;
    let bytes = serde_json::to_vec_pretty(models)?;
    atomic(&models_path(layout), &bytes)?;
    Ok(())
}

fn find_interface<'a>(models: &'a Value, id: &str) -> Option<&'a Value> {
    models["interfaces"]
        .as_array()?
        .iter()
        .find(|i| i["id"].as_str() == Some(id))
}

/// 凭据相关字段（base_url/protocol/vendor 与密钥）最近变更时间。
/// 新记录写 `cred_updated_ms`；旧记录没有该字段时回退 `updated_ms`，保持兼容。
fn iface_cred_updated_ms(iface: &Value) -> u64 {
    iface
        .get("cred_updated_ms")
        .and_then(Value::as_u64)
        .or_else(|| iface.get("updated_ms").and_then(Value::as_u64))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// DPAPI 凭据
// ---------------------------------------------------------------------------

fn secret_file(secret_dir: &Path, id: &str) -> PathBuf {
    secret_dir.join(format!("{id}.bin"))
}

fn secret_exists(secret_dir: &Path, id: &str) -> bool {
    !id.is_empty() && secret_file(secret_dir, id).is_file()
}

fn write_secret(secret_dir: &Path, id: &str, secret: &str) -> Result<()> {
    let blob =
        ccb_win_platform::protect(secret.as_bytes()).map_err(|e| format!("密钥加密失败：{e}"))?;
    fs::create_dir_all(secret_dir).map_err(|e| format!("无法创建凭据目录：{e}"))?;
    let path = secret_file(secret_dir, id);
    let tmp = secret_dir.join(format!("{id}.bin.ccb-tmp-{}", std::process::id()));
    fs::write(&tmp, &blob).map_err(|e| format!("无法写入密钥临时文件：{e}"))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法保存密钥：{e}").into());
    }
    Ok(())
}

fn read_secret(secret_dir: &Path, id: &str) -> Result<String> {
    let blob = fs::read(secret_file(secret_dir, id)).map_err(|_| "尚未保存密钥".to_string())?;
    let plain = ccb_win_platform::unprotect(&blob).map_err(|e| format!("密钥无法解密：{e}"))?;
    String::from_utf8(plain).map_err(|_| "密钥编码无效".into())
}

fn remove_secret(secret_dir: &Path, id: &str) -> Result<()> {
    match fs::remove_file(secret_file(secret_dir, id)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("无法删除密钥文件：{e}").into()),
    }
}

// ---------------------------------------------------------------------------
// 接口校验
// ---------------------------------------------------------------------------

fn clean_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn gen_id(interfaces: &[Value]) -> Result<String> {
    for _ in 0..32 {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes)?;
        let id = format!("int-{}", hex(&bytes));
        let taken = interfaces
            .iter()
            .any(|i| i["id"].as_str() == Some(id.as_str()));
        if !taken {
            return Ok(id);
        }
    }
    Err("无法生成接口编号".into())
}

/// `^[a-z0-9][a-z0-9_-]{1,31}$`
fn valid_alias(alias: &str) -> bool {
    let bytes = alias.as_bytes();
    (2..=32).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

fn valid_base_url(url: &str) -> Result<()> {
    if url.is_empty() || url.chars().count() > MAX_BASE_URL {
        return Err("接口地址不能为空且不得超过 700 字符".into());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("接口地址不能包含空白或控制字符".into());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("接口地址必须以 http:// 或 https:// 开头".into());
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err("接口地址必须以 http:// 或 https:// 开头".into());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        match inner.split_once(']') {
            Some((h, _)) => format!("[{h}]"),
            None => return Err("接口地址主机名无效".into()),
        }
    } else {
        host_port.split(':').next().unwrap_or("").to_string()
    };
    if host.is_empty() || host == "[]" {
        return Err("接口地址缺少主机名".into());
    }
    if scheme == "http"
        && !matches!(
            host.to_ascii_lowercase().as_str(),
            "127.0.0.1" | "localhost" | "[::1]"
        )
    {
        return Err("仅本机地址（127.0.0.1/localhost）允许使用 http，其它地址请使用 https".into());
    }
    Ok(())
}

fn opt_text(obj: &Map<String, Value>, key: &str) -> Result<String> {
    let text = match obj.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        _ => return Err(format!("{key} 字段格式错误").into()),
    };
    if text.chars().any(char::is_control) {
        return Err(format!("{key} 不能包含控制字符").into());
    }
    if text.chars().count() > 500 {
        return Err(format!("{key} 过长").into());
    }
    Ok(text)
}

fn normalize_model_list(input: Option<&Value>) -> Result<Vec<Value>> {
    let Some(value) = input else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(arr) = value.as_array() else {
        return Err("模型列表格式错误".into());
    };
    if arr.len() > 500 {
        return Err("模型列表过长".into());
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(model) = item.as_object() else {
            return Err("模型项格式错误".into());
        };
        if let Some(flag) = model.get("supports_images")
            && !flag.is_boolean()
            && !flag.is_null()
        {
            return Err("supports_images 字段格式错误".into());
        }
        let id = model
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if id.is_empty()
            || id.len() > 200
            || id.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("模型编号无效".into());
        }
        if !seen.insert(id.to_string()) {
            return Err("模型编号重复".into());
        }
        out.push(Value::Object(model.clone()));
    }
    Ok(out)
}

/// `enabled_models` 输入：缺省/`null` 表示沿用旧结构；数组元素为非空模型 ID（≤300 字符、无空白控制字符），去重保序。
fn normalize_enabled_models(input: Option<&Value>) -> Result<Option<Vec<String>>> {
    let Some(value) = input else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(arr) = value.as_array() else {
        return Err("enabled_models 必须是模型 ID 数组".into());
    };
    if arr.len() > 500 {
        return Err("enabled_models 列表过长".into());
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(text) = item.as_str() else {
            return Err("enabled_models 数组元素必须是字符串".into());
        };
        let id = text.trim();
        if id.is_empty()
            || id.chars().count() > MAX_MODEL_ID_CHARS
            || id.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("enabled_models 中的模型 ID 无效".into());
        }
        if seen.insert(id.to_string()) {
            out.push(id.to_string());
        }
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------------------
// 厂商 → 环境变量映射
// ---------------------------------------------------------------------------

fn swarm_vendor_keys(vendor: &str) -> Option<&'static [&'static str]> {
    const ANTHROPIC: &[&str] = &["ANTHROPIC_API_KEY"];
    const OPENAI: &[&str] = &["OPENAI_API_KEY"];
    const GOOGLE: &[&str] = &["GEMINI_API_KEY"];
    const AZURE: &[&str] = &["AZURE_OPENAI_ENDPOINT", "AZURE_OPENAI_API_KEY"];
    const ZEN: &[&str] = &["OPENCODE_ZEN_API_KEY"];
    const BEDROCK: &[&str] = &["AWS_BEARER_TOKEN"];
    Some(match vendor {
        "anthropic" => ANTHROPIC,
        "openai" | "deepseek" | "openrouter" | "minimax" | "glm" | "self-hosted" | "custom" => {
            OPENAI
        }
        "google" => GOOGLE,
        "azure" => AZURE,
        "zen" => ZEN,
        "bedrock" => BEDROCK,
        _ => return None,
    })
}

struct Desired {
    key: &'static str,
    value: String,
    secret: bool,
}

fn swarm_desired(iface: &Value, secret: &str) -> Result<Vec<Desired>> {
    let vendor = iface["vendor"].as_str().unwrap_or("");
    let base_url = iface["base_url"].as_str().unwrap_or("");
    let mut out = Vec::new();
    match vendor {
        "anthropic" => out.push(Desired {
            key: "ANTHROPIC_API_KEY",
            value: secret.to_string(),
            secret: true,
        }),
        "openai" | "deepseek" | "openrouter" | "minimax" | "glm" | "self-hosted" | "custom" => out
            .push(Desired {
                key: "OPENAI_API_KEY",
                value: secret.to_string(),
                secret: true,
            }),
        "google" => out.push(Desired {
            key: "GEMINI_API_KEY",
            value: secret.to_string(),
            secret: true,
        }),
        "azure" => {
            out.push(Desired {
                key: "AZURE_OPENAI_ENDPOINT",
                value: base_url.to_string(),
                secret: false,
            });
            out.push(Desired {
                key: "AZURE_OPENAI_API_KEY",
                value: secret.to_string(),
                secret: true,
            });
        }
        "zen" => out.push(Desired {
            key: "OPENCODE_ZEN_API_KEY",
            value: secret.to_string(),
            secret: true,
        }),
        "bedrock" => out.push(Desired {
            key: "AWS_BEARER_TOKEN",
            value: secret.to_string(),
            secret: true,
        }),
        _ => return Err("不支持的服务商".into()),
    }
    Ok(out)
}

fn model_supports_images(iface: &Value, model: &str) -> bool {
    iface["models"]
        .as_array()
        .and_then(|arr| arr.iter().find(|m| m["id"].as_str() == Some(model)))
        .and_then(|m| m.get("supports_images"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn btfly_desired(iface: &Value, model: &str, secret: &str, doc: &EnvDoc) -> Vec<Desired> {
    let base_url = iface["base_url"].as_str().unwrap_or("");
    let mut out = vec![
        Desired {
            key: "CTF_UPSTREAM_MODEL_BASE_URL",
            value: base_url.to_string(),
            secret: false,
        },
        Desired {
            key: "CTF_UPSTREAM_MODEL_API_KEY",
            value: secret.to_string(),
            secret: true,
        },
        Desired {
            key: "CTF_MODEL_ID",
            value: model.to_string(),
            secret: false,
        },
    ];
    if !doc.has_key("CTF_MODEL_INCLUDE_STREAM_USAGE") {
        out.push(Desired {
            key: "CTF_MODEL_INCLUDE_STREAM_USAGE",
            value: "true".to_string(),
            secret: false,
        });
    }
    let images = model_supports_images(iface, model);
    out.push(Desired {
        key: "CTF_MODEL_SUPPORTS_IMAGES",
        value: if images { "true" } else { "false" }.to_string(),
        secret: false,
    });
    out
}

// ---------------------------------------------------------------------------
// 状态推导
// ---------------------------------------------------------------------------

fn status_value(state: &str, label: &str, detail: &str, checked_ms: Option<u64>) -> Value {
    json!({
        "state": state,
        "label": label,
        "detail": detail,
        "checked_ms": checked_ms.map(Value::from).unwrap_or(Value::Null),
    })
}

fn env_has_live_config(app: &str, doc: &EnvDoc) -> bool {
    match app {
        "swarm" => SWARM_SECRET_KEYS.iter().any(|k| live_value(doc, k)),
        "btfly" => BTFLY_MODEL_KEYS.iter().any(|k| live_value(doc, k)),
        _ => false,
    }
}

/// 将 `.env` 与接口档案/已保存记录对照；返回不一致原因（已含中文说明）或空。
fn env_mismatch(app: &str, iface: &Value, model: &str, doc: &EnvDoc) -> Option<String> {
    match app {
        "swarm" => {
            let vendor = iface["vendor"].as_str().unwrap_or("");
            let Some(keys) = swarm_vendor_keys(vendor) else {
                return Some("接口档案的服务商无效".to_string());
            };
            for key in keys {
                match doc.get(key) {
                    Some(v) if !v.trim().is_empty() && !is_placeholder(&v) => {}
                    Some(_) => {
                        return Some(format!("{key} 为占位或空值，配置已在外部修改"));
                    }
                    None => return Some(format!("缺少 {key}，配置已在外部修改")),
                }
            }
            if vendor == "azure" {
                let base_url = iface["base_url"].as_str().unwrap_or("");
                let endpoint = doc.get("AZURE_OPENAI_ENDPOINT").unwrap_or_default();
                if endpoint.trim_end_matches('/') != base_url.trim_end_matches('/') {
                    return Some("AZURE_OPENAI_ENDPOINT 与接口档案不一致，配置已在外部修改".into());
                }
            }
            None
        }
        "btfly" => {
            let base_url = iface["base_url"].as_str().unwrap_or("");
            let current = doc.get("CTF_UPSTREAM_MODEL_BASE_URL").unwrap_or_default();
            if !live_value(doc, "CTF_UPSTREAM_MODEL_BASE_URL") {
                return Some("CTF_UPSTREAM_MODEL_BASE_URL 缺失或为占位".to_string());
            }
            if current.trim_end_matches('/') != base_url.trim_end_matches('/') {
                return Some(
                    "CTF_UPSTREAM_MODEL_BASE_URL 与接口档案不一致，配置已在外部修改".into(),
                );
            }
            if !live_value(doc, "CTF_UPSTREAM_MODEL_API_KEY") {
                return Some("CTF_UPSTREAM_MODEL_API_KEY 缺失或为占位".to_string());
            }
            let current_model = doc.get("CTF_MODEL_ID").unwrap_or_default();
            if current_model.trim().is_empty()
                || is_placeholder(&current_model)
                || current_model.trim() != model
            {
                return Some("CTF_MODEL_ID 与已保存的模型不一致，配置已在外部修改".into());
            }
            None
        }
        _ => Some("不支持的应用".to_string()),
    }
}

fn status_console(secret_dir: &Path, models: &Value) -> Value {
    let rec = &models["apps"]["console"];
    let iface_id = rec
        .get("interface")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let model = rec
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let saved_ms = rec.get("saved_ms").and_then(Value::as_u64);
    let Some(iface_id) = iface_id else {
        return status_value("unconfigured", "未配置", "尚未为中控台连接模型", None);
    };
    let Some(iface) = find_interface(models, iface_id) else {
        return status_value(
            "failed",
            "上次检查失败：interface_missing",
            "apps 中记录的接口档案已不存在",
            None,
        );
    };
    if model.is_empty() || saved_ms.is_none() {
        return status_value(
            "unconfigured",
            "未配置",
            "已选择接口，但尚未选择模型并保存",
            None,
        );
    }
    let saved_ms = saved_ms.unwrap_or(0);
    if !secret_exists(secret_dir, iface_id) {
        return status_value(
            "saved",
            "已保存待验证",
            "已保存到中控台设置，但接口缺少密钥，请重新保存密钥",
            None,
        );
    }
    let last_check = rec.get("last_check").filter(|v| v.is_object());
    let checked_ms = last_check
        .and_then(|c| c.get("checked_ms"))
        .and_then(Value::as_u64);
    let cred_updated_ms = iface_cred_updated_ms(iface);
    let fresh_check = checked_ms.is_some_and(|at| at >= saved_ms && at >= cred_updated_ms);
    match last_check {
        Some(check)
            if check.get("ok").and_then(Value::as_bool) == Some(true)
                && fresh_check
                && check.get("interface").and_then(Value::as_str) == Some(iface_id)
                && check.get("model").and_then(Value::as_str).unwrap_or("") == model =>
        {
            status_value("verified", "已验证", "最近一次连接检查通过", checked_ms)
        }
        Some(check) if check.get("ok").and_then(Value::as_bool) == Some(false) && fresh_check => {
            let class = check
                .get("class")
                .or_else(|| check.get("error_class"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let class_cn = check_class_label(class);
            let detail = match check
                .get("detail")
                .or_else(|| check.get("message"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                Some(text) => format!("{text}（{class_cn}）"),
                None => format!("上次检查失败：{class_cn}"),
            };
            status_value(
                "failed",
                &format!("上次检查失败：{class}"),
                &detail,
                checked_ms,
            )
        }
        _ => status_value("saved", "已保存待验证", "已保存到中控台设置", None),
    }
}

fn status_at(layout: &Layout, secret_dir: &Path, models: &Value, app: &str) -> Value {
    if app == "console" {
        return status_console(secret_dir, models);
    }
    let Ok(env) = env_path(layout, app) else {
        return status_value("unsupported", "不支持", "未知的应用类型", None);
    };
    let env_text = load_env_text(&env).ok().flatten();
    let doc = env_text.as_deref().map(EnvDoc::parse);
    let rec = &models["apps"][app];
    let iface_id = rec
        .get("interface")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let model = rec.get("model").and_then(Value::as_str).unwrap_or("");
    let saved_ms = rec.get("saved_ms").and_then(Value::as_u64);

    let Some(iface_id) = iface_id else {
        return match &doc {
            Some(d) if env_has_live_config(app, d) => status_value(
                "changed",
                CHANGED_LABEL,
                "检测到 .env 中已有手动配置，尚未在模型中心关联接口",
                None,
            ),
            _ => status_value(
                "unconfigured",
                "未配置",
                if env_text.is_none() {
                    "尚未生成 .env 文件"
                } else {
                    "尚未填写服务商凭据"
                },
                None,
            ),
        };
    };
    let Some(iface) = find_interface(models, iface_id) else {
        return status_value(
            "failed",
            "上次检查失败：interface_missing",
            "apps 中记录的接口档案已不存在",
            None,
        );
    };
    if saved_ms.is_none() {
        return status_value(
            "unconfigured",
            "未配置",
            "已选择接口，但尚未写入 .env",
            None,
        );
    }
    let Some(doc) = doc else {
        return status_value(
            "changed",
            CHANGED_LABEL,
            ".env 文件不存在，配置已在外部修改",
            None,
        );
    };
    if let Some(problem) = env_mismatch(app, iface, model, &doc) {
        return status_value("changed", CHANGED_LABEL, &problem, None);
    }
    let last_check = rec.get("last_check").filter(|v| v.is_object());
    let checked_ms = last_check
        .and_then(|c| c.get("checked_ms"))
        .and_then(Value::as_u64);
    let cred_updated_ms = iface_cred_updated_ms(iface);
    let fresh_check =
        checked_ms.is_some_and(|at| at >= saved_ms.unwrap_or(0) && at >= cred_updated_ms);
    match last_check {
        Some(check)
            if check.get("ok").and_then(Value::as_bool) == Some(true)
                && fresh_check
                && check.get("interface").and_then(Value::as_str) == Some(iface_id)
                && check.get("model").and_then(Value::as_str).unwrap_or("") == model =>
        {
            status_value("verified", "已验证", "最近一次连接检查通过", checked_ms)
        }
        Some(check) if check.get("ok").and_then(Value::as_bool) == Some(false) && fresh_check => {
            let class = check
                .get("class")
                .or_else(|| check.get("error_class"))
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let class_cn = check_class_label(class);
            let detail = match check
                .get("detail")
                .or_else(|| check.get("message"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                Some(text) => format!("{text}（{class_cn}）"),
                None => format!("上次检查失败：{class_cn}"),
            };
            status_value(
                "failed",
                &format!("上次检查失败：{class}"),
                &detail,
                checked_ms,
            )
        }
        _ => status_value(
            "saved",
            "已保存待验证",
            &format!("已写入 {}", plain(&env)),
            None,
        ),
    }
}

// ---------------------------------------------------------------------------
// ops 实现
// ---------------------------------------------------------------------------

fn env_file_info(layout: &Layout, app: &str) -> Result<Value> {
    let env = env_path(layout, app)?;
    let exists = env.is_file();
    let text = load_env_text(&env)?;
    let example = fs::read_to_string(example_path(&env)).ok();
    let source = text.as_deref().or(example.as_deref());
    let placeholder = source.is_some_and(|t| {
        EnvDoc::parse(t).lines.iter().any(|line| {
            parse_pair(&line.text).is_some_and(|(_, v)| !v.trim().is_empty() && is_placeholder(&v))
        })
    });
    let has_model_config = text
        .as_deref()
        .is_some_and(|t| env_has_live_config(app, &EnvDoc::parse(t)));
    Ok(json!({
        "path": plain(&env),
        "exists": exists,
        "has_model_config": has_model_config,
        "placeholder": placeholder,
    }))
}

fn models_info_at(layout: &Layout, secret_dir: &Path) -> Result<Value> {
    let models = read_models(layout);
    let mut interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    for iface in &mut interfaces {
        let id = iface["id"].as_str().unwrap_or("").to_string();
        let last_check = models
            .get("checks")
            .and_then(|checks| checks.get(&id))
            .cloned()
            .unwrap_or(Value::Null);
        // 旧数据没有 enabled_models：回填显示现有 models[].id 与旧已用模型（只读，不落盘）。
        let enabled = interface_display_enabled_models(iface, &models);
        if let Some(obj) = iface.as_object_mut() {
            obj.insert(
                "has_secret".to_string(),
                json!(secret_exists(secret_dir, &id)),
            );
            obj.insert("last_check".to_string(), last_check);
            obj.insert("enabled_models".to_string(), json!(enabled));
        }
    }
    let mut apps = models["apps"].as_object().cloned().unwrap_or_default();
    for app in APPS {
        let entry = apps.entry(app.to_string()).or_insert_with(default_app);
        if let Some(obj) = entry.as_object_mut() {
            obj.insert(
                "status".to_string(),
                status_at(layout, secret_dir, &models, app),
            );
        }
    }
    let assignments = resolve_assignments(&models);
    let bindings = bindings_status_at(layout, secret_dir, &models, &assignments);
    Ok(json!({
        "schema": MODELS_SCHEMA,
        "interfaces": interfaces,
        "apps": Value::Object(apps),
        "assignments": assignments,
        "bindings": bindings,
        "files": {
            "swarm_env": env_file_info(layout, "swarm")?,
            "btfly_env": env_file_info(layout, "btfly")?,
        },
    }))
}

fn models_save_interface_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "接口参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("接口参数必须是 JSON 对象".into());
    };
    let mut models = read_models(layout);
    let mut interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();

    let raw_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let existing_idx = if raw_id.is_empty() {
        None
    } else {
        if !clean_id(raw_id) {
            return Err("接口编号无效".into());
        }
        match interfaces
            .iter()
            .position(|i| i["id"].as_str() == Some(raw_id))
        {
            Some(idx) => Some(idx),
            None => return Err("未找到接口".into()),
        }
    };
    let id = match existing_idx {
        Some(_) => raw_id.to_string(),
        None => gen_id(&interfaces)?,
    };
    let existing = existing_idx.map(|i| interfaces[i].clone());

    let alias = obj
        .get("alias")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !valid_alias(alias) {
        return Err(
            "接口别名需为 2-32 位小写字母、数字、短横线或下划线，且以字母或数字开头".into(),
        );
    }
    if interfaces.iter().enumerate().any(|(i, it)| {
        Some(i) != existing_idx
            && it["alias"]
                .as_str()
                .is_some_and(|a| a.eq_ignore_ascii_case(alias))
    }) {
        return Err("接口别名已存在".into());
    }
    let vendor = obj
        .get("vendor")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !VENDORS.contains(&vendor) {
        return Err("不支持的服务商".into());
    }
    let protocol = match obj.get("protocol") {
        None | Some(Value::Null) => "unknown".to_string(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                "unknown".to_string()
            } else {
                trimmed.to_string()
            }
        }
        Some(_) => return Err("protocol 字段格式错误".into()),
    };
    if !PROTOCOLS.contains(&protocol.as_str()) {
        return Err("不支持的协议".into());
    }
    let base_url = obj
        .get("base_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    valid_base_url(base_url)?;
    let account = opt_text(obj, "account")?;
    let group = match opt_text(obj, "group")? {
        value if value.is_empty() => "默认".to_string(),
        value => value,
    };
    let notes = opt_text(obj, "notes")?;
    let enabled = match obj.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("enabled 字段格式错误".into()),
    };
    let mut models_list = normalize_model_list(obj.get("models"))?;
    let enabled_models = normalize_enabled_models(obj.get("enabled_models"))?;

    let stamp = now();
    let creds_changed = existing.as_ref().is_some_and(|prev| {
        prev.get("base_url").and_then(Value::as_str).unwrap_or("") != base_url
            || prev
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                != protocol.as_str()
            || prev.get("vendor").and_then(Value::as_str).unwrap_or("") != vendor
    });
    // 验证有效性只与凭据相关字段绑定：地址/协议/供应商未变时保留原凭据变更时间，
    // 旧记录缺少 cred_updated_ms 时沿用旧 updated_ms（未知不当作已验证）。
    let cred_updated_ms = match existing.as_ref() {
        None => stamp,
        Some(prev) => {
            if creds_changed {
                stamp
            } else {
                iface_cred_updated_ms(prev)
            }
        }
    };
    // 凭证/地址变更后旧能力探测结果失效：移除可选能力字段，界面与批量探测会重新标为未测。
    if creds_changed {
        for model in &mut models_list {
            if let Some(map) = model.as_object_mut() {
                for key in ["chat_ok", "tools_ok", "reasoning_effort", "cap_checked_ms"] {
                    map.remove(key);
                }
            }
        }
    }

    // 未知字段保留：先取存储中的旧记录，再叠加客户端传入字段，最后写入规范化字段。
    let mut out = Map::new();
    if let Some(Value::Object(prev)) = existing.as_ref() {
        for (k, v) in prev {
            out.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in obj {
        out.insert(k.clone(), v.clone());
    }
    out.insert("id".to_string(), json!(id));
    out.insert("alias".to_string(), json!(alias));
    out.insert("vendor".to_string(), json!(vendor));
    out.insert("protocol".to_string(), json!(protocol));
    out.insert("base_url".to_string(), json!(base_url));
    out.insert("account".to_string(), json!(account));
    out.insert("group".to_string(), json!(group));
    out.insert("enabled".to_string(), json!(enabled));
    out.insert("models".to_string(), Value::Array(models_list));
    match enabled_models {
        Some(list) => {
            out.insert("enabled_models".to_string(), json!(list));
        }
        None => {
            // 未携带 enabled_models：保留旧记录里的列表（若有）；显式传 null 等同于清除该字段。
            if obj.contains_key("enabled_models") {
                out.remove("enabled_models");
            }
        }
    }
    out.insert("notes".to_string(), json!(notes));
    out.insert("updated_ms".to_string(), json!(stamp));
    out.insert("cred_updated_ms".to_string(), json!(cred_updated_ms));
    // has_secret 始终由密文文件存在性推导，忽略客户端传入值。
    out.insert(
        "has_secret".to_string(),
        json!(secret_exists(secret_dir, &id)),
    );
    let value = Value::Object(out);
    match existing_idx {
        Some(idx) => interfaces[idx] = value.clone(),
        None => interfaces.push(value.clone()),
    }
    models["interfaces"] = Value::Array(interfaces);
    write_models(layout, &models)?;
    let sync = if assignment_refs(&models, &id).is_empty() {
        json!({
            "attempted": false,
            "ok": true,
            "synced": false,
            "skipped": true,
            "state": "unreferenced",
            "reason": "接口未被任何应用分配引用，无需同步",
            "warnings": [],
        })
    } else {
        auto_sync_bindings(
            layout,
            secret_dir,
            &mut models,
            "接口配置已保存，自动同步应用分配",
        )
    };
    Ok(json!({"ok": true, "interface": value, "sync": sync}))
}

fn models_delete_interface_at(layout: &Layout, secret_dir: &Path, id: &str) -> Result<Value> {
    let id = id.trim();
    if !clean_id(id) {
        return Err("接口编号无效".into());
    }
    let mut models = read_models(layout);
    let mut interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let Some(idx) = interfaces.iter().position(|i| i["id"].as_str() == Some(id)) else {
        return Err("未找到接口".into());
    };
    let mut used_by: Vec<String> = Vec::new();
    if let Some(apps) = models["apps"].as_object() {
        for app in APPS {
            if apps
                .get(app)
                .and_then(|a| a.get("interface"))
                .and_then(Value::as_str)
                == Some(id)
            {
                used_by.push(app_label(app).to_string());
            }
        }
        for (key, value) in apps {
            if !APPS.contains(&key.as_str())
                && value.get("interface").and_then(Value::as_str) == Some(id)
            {
                used_by.push(key.clone());
            }
        }
    }
    for label in assignment_refs(&models, id) {
        if !used_by.contains(&label) {
            used_by.push(label);
        }
    }
    if !used_by.is_empty() {
        let alias = interfaces[idx]["alias"].as_str().unwrap_or(id);
        return Err(format!(
            "接口 {alias} 正被以下端引用：{}，请先在对应端改选其它接口",
            used_by.join("、")
        )
        .into());
    }
    interfaces.remove(idx);
    if let Some(checks) = models.get_mut("checks").and_then(Value::as_object_mut) {
        checks.remove(id);
    }
    remove_secret(secret_dir, id)?;
    models["interfaces"] = Value::Array(interfaces);
    write_models(layout, &models)?;
    Ok(json!({"ok": true}))
}

fn models_set_secret_at(
    layout: &Layout,
    secret_dir: &Path,
    id: &str,
    secret: &str,
) -> Result<Value> {
    let id = id.trim();
    if !clean_id(id) {
        return Err("接口编号无效".into());
    }
    let mut models = read_models(layout);
    let mut interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let Some(idx) = interfaces.iter().position(|i| i["id"].as_str() == Some(id)) else {
        return Err("未找到接口".into());
    };
    if secret.is_empty() {
        return Err("密钥不能为空".into());
    }
    if secret.chars().count() > MAX_SECRET {
        return Err("密钥过长（最多 4096 字符）".into());
    }
    if secret.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("密钥不能包含空白或控制字符".into());
    }
    write_secret(secret_dir, id, secret)?;
    let stamp = now();
    interfaces[idx]["has_secret"] = json!(true);
    // 密钥变更视为凭据变更：此前的连接检查不再代表当前配置。
    interfaces[idx]["updated_ms"] = json!(stamp);
    interfaces[idx]["cred_updated_ms"] = json!(stamp);
    models["interfaces"] = Value::Array(interfaces);
    write_models(layout, &models)?;
    let sync = if assignment_refs(&models, id).is_empty() {
        json!({
            "attempted": false,
            "ok": true,
            "synced": false,
            "skipped": true,
            "state": "unreferenced",
            "reason": "接口未被任何应用分配引用，无需同步",
            "warnings": [],
        })
    } else {
        auto_sync_bindings(
            layout,
            secret_dir,
            &mut models,
            "密钥已更新，自动同步应用分配",
        )
    };
    let mut out = json!({"ok": true, "has_secret": true});
    if sync["attempted"] == true {
        out["sync"] = sync;
    }
    Ok(out)
}

fn models_clear_secret_at(layout: &Layout, secret_dir: &Path, id: &str) -> Result<Value> {
    let id = id.trim();
    if !clean_id(id) {
        return Err("接口编号无效".into());
    }
    let mut models = read_models(layout);
    let mut interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let Some(idx) = interfaces.iter().position(|i| i["id"].as_str() == Some(id)) else {
        return Err("未找到接口".into());
    };
    remove_secret(secret_dir, id)?;
    let stamp = now();
    interfaces[idx]["has_secret"] = json!(false);
    interfaces[idx]["updated_ms"] = json!(stamp);
    interfaces[idx]["cred_updated_ms"] = json!(stamp);
    models["interfaces"] = Value::Array(interfaces);
    write_models(layout, &models)?;
    let sync = if assignment_refs(&models, id).is_empty() {
        json!({
            "attempted": false,
            "ok": true,
            "synced": false,
            "skipped": true,
            "state": "unreferenced",
            "reason": "接口未被任何应用分配引用，无需同步",
            "warnings": [],
        })
    } else {
        auto_sync_bindings(
            layout,
            secret_dir,
            &mut models,
            "密钥已清除，自动同步应用分配",
        )
    };
    let mut out = json!({"ok": true, "has_secret": false});
    if sync["attempted"] == true {
        out["sync"] = sync;
    }
    Ok(out)
}

struct ApplyPlan {
    app: String,
    env_path: PathBuf,
    exists: bool,
    before_text: Option<String>,
    new_text: String,
    changes: Vec<Value>,
    changed_keys: Vec<String>,
    warnings: Vec<String>,
    model: String,
    interface_id: String,
}

fn build_plan(
    layout: &Layout,
    secret_dir: &Path,
    app: &str,
    interface_id: &str,
    model_arg: &str,
) -> Result<ApplyPlan> {
    if !APPS.contains(&app) {
        return Err("不支持的应用".into());
    }
    let models = read_models(layout);
    let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let iface = interfaces
        .iter()
        .find(|i| i["id"].as_str() == Some(interface_id))
        .cloned()
        .ok_or("未找到接口")?;
    let alias = iface["alias"].as_str().unwrap_or("").to_string();
    if !secret_exists(secret_dir, interface_id) {
        return Err(format!("接口 {alias} 尚未保存密钥").into());
    }
    let secret = read_secret(secret_dir, interface_id)
        .map_err(|e| format!("接口 {alias} 的密钥无法读取：{e}"))?;
    let model = model_arg.trim();
    if model.chars().any(char::is_control) || model.chars().count() > 300 {
        return Err("模型规格不合法".into());
    }
    if app == "btfly" {
        if model.is_empty() {
            return Err("请先选择模型".into());
        }
        if model.chars().any(char::is_whitespace) {
            return Err("模型编号不能包含空白字符".into());
        }
    }
    let env = env_path(layout, app)?;
    let before_text = load_env_text(&env)?;
    let exists = before_text.is_some();
    let mut warnings: Vec<String> = Vec::new();
    let base_text = match &before_text {
        Some(text) => text.clone(),
        None => match fs::read_to_string(example_path(&env)) {
            Ok(text) => {
                warnings.push("当前没有 .env，将在首次保存时从 .env.example 生成".to_string());
                text
            }
            Err(_) => String::new(),
        },
    };
    let mut doc = EnvDoc::parse(&base_text);
    let desired = if app == "swarm" {
        warnings.push("蜂群模型清单由 --models 传入，此处仅保存建议规格".to_string());
        if model.is_empty() {
            warnings
                .push("建议填写 --models 规格，例如 claude-sdk/claude-opus-4-6/medium".to_string());
        }
        swarm_desired(&iface, &secret)?
    } else {
        if doc.has_key("CTF_MODELS") {
            warnings.push(
                "检测到多模型配置（CTF_MODELS 等），本工具保留原样；运行时多模型块会覆盖单模型设置"
                    .to_string(),
            );
        }
        btfly_desired(&iface, model, &secret, &doc)
    };
    let mut changes = Vec::new();
    let mut changed_keys = Vec::new();
    for item in &desired {
        let before = match doc.get(item.key) {
            None => "占位/空".to_string(),
            Some(v) if v.trim().is_empty() || is_placeholder(&v) => "占位/空".to_string(),
            Some(_) if item.secret => "已配置(***)".to_string(),
            Some(v) => v,
        };
        let after = if item.secret {
            format!("来自接口 {alias} 的密钥(***)")
        } else {
            item.value.clone()
        };
        changes.push(json!({"key": item.key, "before": before, "after": after}));
        if doc.set(item.key, &item.value) {
            changed_keys.push(item.key.to_string());
        }
    }
    let new_text = doc.render();
    Ok(ApplyPlan {
        app: app.to_string(),
        env_path: env,
        exists,
        before_text,
        new_text,
        changes,
        changed_keys,
        warnings,
        model: model.to_string(),
        interface_id: interface_id.to_string(),
    })
}

struct ConsolePlan {
    interface_id: String,
    model: String,
}

/// 中控台没有 `.env`：仅校验接口/密钥/模型，供 preview/apply 记录到 `apps.console`。
fn console_plan(
    models: &Value,
    secret_dir: &Path,
    interface_id: &str,
    model_arg: &str,
) -> Result<ConsolePlan> {
    let id = interface_id.trim();
    let iface = find_interface(models, id).ok_or("未找到接口")?;
    let alias = iface["alias"].as_str().unwrap_or("").to_string();
    if !secret_exists(secret_dir, id) {
        return Err(format!("接口 {alias} 尚未保存密钥").into());
    }
    read_secret(secret_dir, id).map_err(|e| format!("接口 {alias} 的密钥无法读取：{e}"))?;
    let model = model_arg.trim();
    if model.chars().any(char::is_control) || model.chars().count() > MAX_MODEL_ID_CHARS {
        return Err("模型规格不合法".into());
    }
    if model.is_empty() {
        return Err("请先选择模型".into());
    }
    if model.chars().any(char::is_whitespace) {
        return Err("模型编号不能包含空白字符".into());
    }
    Ok(ConsolePlan {
        interface_id: id.to_string(),
        model: model.to_string(),
    })
}

fn models_preview_apply_at(
    layout: &Layout,
    secret_dir: &Path,
    app: &str,
    interface_id: &str,
    model: &str,
) -> Result<Value> {
    if app == "console" {
        let models = read_models(layout);
        let plan = console_plan(&models, secret_dir, interface_id, model)?;
        return Ok(json!({
            "app": "console",
            "env_path": Value::Null,
            "exists": false,
            "changes": [],
            "unknown_lines_kept": false,
            "model": plan.model,
            "warnings": ["中控台不读写 .env：保存仅记录接口与模型选择到 models.json，不生成备份或撤销"],
        }));
    }
    let plan = build_plan(layout, secret_dir, app, interface_id, model)?;
    Ok(json!({
        "app": plan.app,
        "env_path": plain(&plan.env_path),
        "exists": plan.exists,
        "changes": plan.changes,
        "unknown_lines_kept": true,
        "model": plan.model,
        "warnings": plan.warnings,
    }))
}

fn backup_path(env: &Path, stamp_ms: u64) -> PathBuf {
    let stamp = chrono::DateTime::from_timestamp_millis(stamp_ms as i64)
        .map(|v| v.format("%Y%m%d-%H%M%S").to_string())
        .unwrap_or_else(|| format!("{stamp_ms}"));
    let base_name = env
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| ".env".to_string());
    let prefix = format!("{base_name}.ccb-backup-{stamp}");
    // 同秒内已有备份时沿用递增序号，避免轮转删除后复用旧名导致排序错位。
    let mut taken = false;
    let mut max_suffix: u32 = 0;
    if let Some(dir) = env.parent()
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == prefix {
                taken = true;
            } else if let Some(rest) = name.strip_prefix(&prefix)
                && let Some(n) = rest.strip_prefix('-').and_then(|s| s.parse::<u32>().ok())
            {
                taken = true;
                max_suffix = max_suffix.max(n);
            }
        }
    }
    if !taken {
        return env.with_file_name(prefix);
    }
    env.with_file_name(format!("{prefix}-{}", max_suffix + 1))
}

fn rotate_backups(env: &Path, keep: usize) -> Result<()> {
    let Some(dir) = env.parent() else {
        return Ok(());
    };
    let base_name = env
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let prefix = format!("{base_name}.ccb-backup-");
    let mut names: Vec<String> = fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    names.sort();
    if names.len() > keep {
        for name in &names[..names.len() - keep] {
            let _ = fs::remove_file(dir.join(name));
        }
    }
    Ok(())
}

fn replace_file(target: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = tmp_path(target);
    fs::write(&tmp, bytes).map_err(|e| format!("无法写入临时文件 {}：{e}", plain(&tmp)))?;
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("无法替换文件 {}：{e}", plain(target)).into());
    }
    Ok(())
}

/// 若接口最近一次检查通过，且检查发生在接口凭据相关字段（地址/协议/供应商/密钥）
/// 最近变更之后，则返回可直接判定为 `verified` 的 `last_check`（时间与本端保存时间对齐）。
fn carried_last_check(
    models: &Value,
    interface_id: &str,
    model: &str,
    saved_ms: u64,
) -> Option<Value> {
    let check = models.get("checks")?.get(interface_id)?;
    if check.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let checked_ms = check.get("checked_ms").and_then(Value::as_u64)?;
    let iface_cred_ms = find_interface(models, interface_id)
        .map(iface_cred_updated_ms)
        .unwrap_or(0);
    if checked_ms < iface_cred_ms {
        return None;
    }
    let class = check
        .get("class")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("ok");
    Some(json!({
        "ok": true,
        "class": class,
        "checked_ms": saved_ms,
        "interface": interface_id,
        "model": model,
    }))
}

fn models_apply_at(
    layout: &Layout,
    secret_dir: &Path,
    app: &str,
    interface_id: &str,
    model: &str,
) -> Result<Value> {
    if app == "console" {
        let mut models = read_models(layout);
        let plan = console_plan(&models, secret_dir, interface_id, model)?;
        let mut next = models["apps"]["console"].clone();
        let saved_ms = now();
        let carried_check = carried_last_check(&models, &plan.interface_id, &plan.model, saved_ms);
        {
            let Some(obj) = next.as_object_mut() else {
                return Err("模型配置数据损坏".into());
            };
            // 中控台保存不触碰 .env，也不生成备份或撤销快照。
            obj.remove("undo");
            obj.remove("last_backup");
            obj.insert("interface".to_string(), json!(plan.interface_id));
            obj.insert("model".to_string(), json!(plan.model));
            obj.insert("saved_ms".to_string(), json!(saved_ms));
            obj.insert(
                "last_check".to_string(),
                carried_check.unwrap_or(Value::Null),
            );
        }
        models["apps"]["console"] = next;
        write_models(layout, &models)?;
        let status = status_at(layout, secret_dir, &models, "console");
        let sync = legacy_apply_sync(
            layout,
            secret_dir,
            &models,
            "console",
            &plan.interface_id,
            &plan.model,
            &status,
        );
        return Ok(json!({
            "ok": true,
            "changed": [],
            "backup": Value::Null,
            "status": status,
            "sync": sync,
        }));
    }
    let plan = build_plan(layout, secret_dir, app, interface_id, model)?;
    let env = &plan.env_path;
    if let Some(parent) = env.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建环境目录 {}：{e}", plain(parent)))?;
    }
    // 写前备份原 .env；原本不存在则无备份，撤销时移除本次生成的 .env。
    let backup: Option<PathBuf> = match &plan.before_text {
        Some(text) => {
            let path = backup_path(env, now());
            fs::write(&path, text.as_bytes())
                .map_err(|e| format!("无法写入备份 {}：{e}", plain(&path)))?;
            rotate_backups(env, MAX_BACKUPS)?;
            Some(path)
        }
        None => None,
    };
    replace_file(env, plan.new_text.as_bytes())?;

    let mut models = read_models(layout);
    let prev = models["apps"][app].clone();
    let mut next = prev.clone();
    let saved_ms = now();
    let carried_check = carried_last_check(&models, &plan.interface_id, &plan.model, saved_ms);
    {
        let Some(obj) = next.as_object_mut() else {
            return Err("模型配置数据损坏".into());
        };
        obj.insert("undo".to_string(), prev);
        obj.insert("interface".to_string(), json!(plan.interface_id));
        obj.insert("model".to_string(), json!(plan.model));
        obj.insert("saved_ms".to_string(), json!(saved_ms));
        obj.insert(
            "last_check".to_string(),
            carried_check.unwrap_or(Value::Null),
        );
        obj.insert(
            "last_backup".to_string(),
            backup
                .as_ref()
                .map(|p| json!(plain(p)))
                .unwrap_or(Value::Null),
        );
    }
    models["apps"][app] = next;
    write_models(layout, &models)?;
    let status = status_at(layout, secret_dir, &models, app);
    let sync = legacy_apply_sync(
        layout,
        secret_dir,
        &models,
        app,
        &plan.interface_id,
        &plan.model,
        &status,
    );
    Ok(json!({
        "ok": true,
        "changed": plan.changed_keys,
        "backup": backup.as_ref().map(|p| json!(plain(p))).unwrap_or(Value::Null),
        "status": status,
        "sync": sync,
    }))
}

fn models_undo_at(layout: &Layout, _secret_dir: &Path, app: &str) -> Result<Value> {
    if !APPS.contains(&app) {
        return Err("不支持的应用".into());
    }
    if app == "console" {
        return Err("没有可撤销的保存".into());
    }
    let mut models = read_models(layout);
    let rec = models["apps"][app].clone();
    let Some(snapshot) = rec.get("undo").filter(|v| v.is_object()).cloned() else {
        return Err("没有可撤销的保存".into());
    };
    let env = env_path(layout, app)?;
    let backup = rec
        .get("last_backup")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    match backup {
        Some(path) => {
            let bytes = fs::read(&path).map_err(|_| "没有可撤销的保存".to_string())?;
            if let Some(parent) = env.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("无法创建环境目录 {}：{e}", plain(parent)))?;
            }
            replace_file(&env, &bytes)?;
        }
        None => match fs::remove_file(&env) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("无法移除环境文件 {}：{e}", plain(&env)).into()),
        },
    }
    models["apps"][app] = snapshot;
    write_models(layout, &models)?;
    Ok(json!({"ok": true}))
}

fn models_status_at(layout: &Layout, secret_dir: &Path, app: &str) -> Result<Value> {
    if !APPS.contains(&app) {
        return Err("不支持的应用".into());
    }
    let models = read_models(layout);
    Ok(status_at(layout, secret_dir, &models, app))
}

/// 清空某端的接口/模型/保存时间/last_check；不动 `.env`，也不删除接口档案与密钥。
fn models_clear_app_at(layout: &Layout, secret_dir: &Path, app: &str) -> Result<Value> {
    if !APPS.contains(&app) {
        return Err("不支持的应用".into());
    }
    let mut models = read_models(layout);
    let mut entry = models["apps"][app].clone();
    if let Some(obj) = entry.as_object_mut() {
        for key in ["interface", "model", "saved_ms", "last_check"] {
            obj.insert(key.to_string(), Value::Null);
        }
        obj.remove("undo");
        obj.remove("last_backup");
    } else {
        entry = default_app();
    }
    models["apps"][app] = entry;
    write_models(layout, &models)?;
    models_info_at(layout, secret_dir)
}

// ---------------------------------------------------------------------------
// 连接诊断 models-check
// ---------------------------------------------------------------------------

fn check_class_label(class: &str) -> &'static str {
    match class {
        "ok" => "连接正常",
        "auth" => "认证失败",
        "quota" => "额度不足",
        "rate_limit" => "请求限流",
        "not_supported" => "服务不支持模型列表接口",
        "server" => "服务端错误",
        "bad_response" => "响应格式异常",
        "timeout" => "连接超时",
        "network" => "网络错误",
        _ => "未知错误",
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}

fn compact_text(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() || ch.is_control() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if count >= max {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if count >= max {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

/// 脱敏：密钥全文与密钥前 8 位一律替换为 `***`。
fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    let mut out = text.replace(secret, "***");
    let head: String = secret.chars().take(8).collect();
    if head.chars().count() >= 8 {
        out = out.replace(&head, "***");
    }
    out
}

fn finalize_detail(text: &str, secret: &str) -> String {
    let compact = compact_text(text, 400);
    truncate_chars(&redact_secret(&compact, secret), DETAIL_MAX_CHARS)
}

fn detail_with_body(prefix: &str, body: &[u8], secret: &str) -> String {
    let raw = String::from_utf8_lossy(body);
    let compact = compact_text(&raw, 400);
    let combined = if compact.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}：{compact}")
    };
    truncate_chars(&redact_secret(&combined, secret), DETAIL_MAX_CHARS)
}

/// 自动计费入账：只对官方 host 且模型可匹配的 usage 折算；非官方/无 usage 直接忽略。
/// 入账失败不阻断连接测试/探测主流程，但台账不会伪造记录。
fn record_auto_usage(
    layout: &Layout,
    billing_base: &str,
    interface_id: &str,
    alias: &str,
    model: &str,
    usage: &Value,
) {
    let _ = crate::billing::record_usage(layout, billing_base, interface_id, alias, model, usage);
}

fn record_probe_usages(
    layout: &Layout,
    billing_base: &str,
    interface_id: &str,
    alias: &str,
    model: &str,
    usages: &[Value],
) {
    for usage in usages {
        record_auto_usage(layout, billing_base, interface_id, alias, model, usage);
    }
}

/// 2xx 响应主体必须是 `{"data":[...]}` 或 `{"models":[...]}`。
fn parse_models_count(body: &[u8]) -> Option<u64> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let obj = value.as_object()?;
    let list = obj
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| obj.get("models").and_then(Value::as_array))?;
    Some(u64::try_from(list.len()).unwrap_or(u64::MAX))
}

/// 从 `/models` 响应提取模型清单：兼容 OpenAI `data[].id` 与 Google `models[].name`
///（去 `models/` 前缀，`name = displayName | id`），去重保序并截断到 200 条；
/// 解析失败或数组字段缺失/非数组时返回空列表，不报错。
fn parse_models_list(body: &[u8]) -> Vec<Value> {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let Some(obj) = value.as_object() else {
        return Vec::new();
    };
    let Some(list) = obj
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| obj.get("models").and_then(Value::as_array))
    else {
        return Vec::new();
    };
    let mut out: Vec<Value> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for item in list {
        if out.len() >= MAX_LISTED_MODELS {
            break;
        }
        let (raw_id, display) = match item {
            Value::String(text) => (text.as_str(), None),
            Value::Object(map) => {
                let id = map.get("id").and_then(Value::as_str);
                let name = map.get("name").and_then(Value::as_str);
                let display = map
                    .get("displayName")
                    .and_then(Value::as_str)
                    .or_else(|| map.get("display_name").and_then(Value::as_str));
                match id.map(str::trim).filter(|s| !s.is_empty()) {
                    Some(_) => (id.unwrap_or(""), display),
                    None => (name.unwrap_or(""), display),
                }
            }
            _ => continue,
        };
        let raw = raw_id.trim();
        let id = raw.strip_prefix("models/").unwrap_or(raw).trim();
        if id.is_empty()
            || id.chars().any(char::is_control)
            || id.chars().count() > MAX_MODEL_ID_CHARS
            || !seen.insert(id.to_string())
        {
            continue;
        }
        let name = display
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(|s| truncate_chars(s, MAX_MODEL_ID_CHARS))
            .unwrap_or_else(|| id.to_string());
        out.push(json!({"id": id, "name": name}));
    }
    out
}

/// 模型清单同样不泄露密钥：若响应内容意外包含密钥则替换为 `***`。
fn redact_model_items(items: &mut [Value], secret: &str) {
    if secret.is_empty() {
        return;
    }
    for item in items.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        for key in ["id", "name"] {
            if let Some(text) = obj.get(key).and_then(Value::as_str) {
                let redacted = redact_secret(text, secret);
                if redacted != text {
                    obj.insert(key.to_string(), json!(redacted));
                }
            }
        }
    }
}

fn classify_http_status(status: u16, body: &[u8]) -> &'static str {
    match status {
        401 | 403 => "auth",
        402 => "quota",
        429 => {
            let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
            if ["quota", "insufficient", "balance", "credit"]
                .iter()
                .any(|word| lower.contains(word))
            {
                "quota"
            } else {
                "rate_limit"
            }
        }
        404 | 405 => "not_supported",
        500..=599 => "server",
        _ => "bad_response",
    }
}

/// WinHTTP 的接收超时以原始错误码 12002 返回；同时兼容标准 io 超时类型。
fn is_timeout_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) || err.raw_os_error() == Some(WINHTTP_TIMEOUT_CODE)
}

fn models_check_at(layout: &Layout, secret_dir: &Path, id: &str) -> Result<Value> {
    models_check_with_timeout(layout, secret_dir, id, CHECK_TIMEOUT_MS)
}

/// 手动连接诊断：仅向该接口 `base_url/models` 发 GET，不发送题目/日志/工作区内容。
fn models_check_with_timeout(
    layout: &Layout,
    secret_dir: &Path,
    id: &str,
    timeout_ms: u32,
) -> Result<Value> {
    let id = id.trim();
    if !clean_id(id) {
        return Err("接口编号无效".into());
    }
    let mut models = read_models(layout);
    let iface = find_interface(&models, id).cloned().ok_or("未找到接口")?;
    let alias = iface["alias"].as_str().unwrap_or("").to_string();
    if !secret_exists(secret_dir, id) {
        return Err(format!("接口 {alias} 尚未保存密钥").into());
    }
    let secret =
        read_secret(secret_dir, id).map_err(|e| format!("接口 {alias} 的密钥无法读取：{e}"))?;
    let vendor = iface["vendor"].as_str().unwrap_or("");
    let base_url = iface["base_url"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/');
    let url = format!("{base_url}/models");
    let mut owned_headers: Vec<(String, String)> = Vec::new();
    match vendor {
        "anthropic" => {
            owned_headers.push(("x-api-key".to_string(), secret.clone()));
            owned_headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
        }
        "google" => owned_headers.push(("x-goog-api-key".to_string(), secret.clone())),
        _ => owned_headers.push(("Authorization".to_string(), format!("Bearer {secret}"))),
    }
    let headers: Vec<(&str, &str)> = owned_headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();

    let started = std::time::Instant::now();
    let reply = ccb_win_platform::http("GET", &url, &headers, None, timeout_ms);
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let checked_ms = now();
    let mut http_status: Option<u16> = None;
    let mut models_found: Option<u64> = None;
    let mut listed_models: Vec<Value> = Vec::new();
    let (class, detail): (&'static str, String) = match reply {
        Ok(reply) => {
            http_status = Some(reply.status);
            if (200..=299).contains(&reply.status) {
                listed_models = parse_models_list(&reply.body);
                redact_model_items(&mut listed_models, &secret);
                match parse_models_count(&reply.body) {
                    Some(count) => {
                        models_found = Some(count);
                        let prefix = if count == 0 {
                            "连接正常，但服务未返回模型".to_string()
                        } else {
                            format!("返回 {count} 个模型")
                        };
                        ("ok", detail_with_body(&prefix, &reply.body, &secret))
                    }
                    None => (
                        "bad_response",
                        detail_with_body(
                            &format!("HTTP {} 响应不是预期的 JSON", reply.status),
                            &reply.body,
                            &secret,
                        ),
                    ),
                }
            } else {
                let class = classify_http_status(reply.status, &reply.body);
                let prefix = format!("HTTP {}（{}）", reply.status, check_class_label(class));
                (class, detail_with_body(&prefix, &reply.body, &secret))
            }
        }
        Err(err) => {
            let class = if is_timeout_error(&err) {
                "timeout"
            } else {
                "network"
            };
            let prefix = if class == "timeout" {
                "请求超时"
            } else {
                "网络请求失败"
            };
            (class, finalize_detail(&format!("{prefix}：{err}"), &secret))
        }
    };
    let ok = class == "ok";
    let label = check_class_label(class);

    {
        let Some(map) = models.as_object_mut() else {
            return Err("模型配置数据损坏".into());
        };
        let checks = map.entry("checks".to_string()).or_insert_with(|| json!({}));
        if !checks.is_object() {
            *checks = json!({});
        }
        if let Some(obj) = checks.as_object_mut() {
            obj.insert(
                id.to_string(),
                json!({
                    "ok": ok,
                    "class": class,
                    "http_status": http_status,
                    "checked_ms": checked_ms,
                    "models_found": models_found,
                    "detail": detail.clone(),
                }),
            );
        }
    }
    if let Some(apps) = models.get_mut("apps").and_then(Value::as_object_mut) {
        for (_app, entry) in apps.iter_mut() {
            let Some(obj) = entry.as_object_mut() else {
                continue;
            };
            if obj.get("interface").and_then(Value::as_str) == Some(id) {
                let model = obj.get("model").cloned().unwrap_or(Value::Null);
                obj.insert(
                    "last_check".to_string(),
                    json!({
                        "ok": ok,
                        "class": class,
                        "checked_ms": checked_ms,
                        "interface": id,
                        "model": model,
                    }),
                );
            }
        }
    }
    write_models(layout, &models)?;
    Ok(json!({
        "ok": ok,
        "class": class,
        "label": label,
        "http_status": http_status,
        "latency_ms": latency_ms,
        "checked_ms": checked_ms,
        "models_found": models_found,
        "models": listed_models,
        "detail": detail,
    }))
}

// ---------------------------------------------------------------------------
// 余额自动查询 models-balance（V-P1-15：首批 DeepSeek，白名单官方地址、只读、缓存）
// ---------------------------------------------------------------------------

/// 提取 http(s) URL 的小写 host（去端口、去 userinfo、去尾部点）；解析失败返回 None。
fn url_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return None;
    }
    let host_port = match authority.rsplit_once('@') {
        Some((_, h)) => h,
        None => authority,
    };
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        inner.split_once(']').map(|(h, _)| h.to_string())?
    } else {
        match host_port.rsplit_once(':') {
            Some((h, _)) => h.to_string(),
            None => host_port.to_string(),
        }
    };
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() { None } else { Some(host) }
}

/// 按 host 识别支持的官方余额查询供应商；未命中返回 None（不做任何网络探测）。
fn identify_balance_provider(base_url: &str) -> Option<&'static str> {
    match url_host(base_url)?.as_str() {
        "api.deepseek.com" => Some("deepseek"),
        "api.moonshot.cn" => Some("moonshot"),
        "api.siliconflow.cn" => Some("siliconflow"),
        "openrouter.ai" => Some("openrouter"),
        _ => None,
    }
}

fn balance_provider_label(provider: &str) -> &'static str {
    match provider {
        "deepseek" => "DeepSeek",
        "moonshot" => "Moonshot Kimi",
        "siliconflow" => "SiliconFlow",
        "openrouter" => "OpenRouter",
        _ => "未识别平台",
    }
}

/// 每个官方余额查询供应商的固定白名单地址（只读 GET）；未识别返回 None。
fn balance_endpoint(provider: &str) -> Option<&'static str> {
    match provider {
        "deepseek" => Some(DEEPSEEK_BALANCE_URL),
        "moonshot" => Some(MOONSHOT_BALANCE_URL),
        "siliconflow" => Some(SILICONFLOW_BALANCE_URL),
        "openrouter" => Some(OPENROUTER_BALANCE_URL),
        _ => None,
    }
}

fn balance_platform_label(vendor: &str, base_url: &str) -> String {
    let vendor = vendor.trim();
    let host = url_host(base_url).unwrap_or_default();
    match (vendor.is_empty(), host.is_empty()) {
        (false, false) => format!("{vendor} · {host}"),
        (false, true) => vendor.to_string(),
        (true, false) => host,
        (true, true) => "未知平台".to_string(),
    }
}

fn balance_status_label(status: &str) -> &'static str {
    match status {
        "ok" => "余额已更新",
        "no_key" => "未保存密钥",
        "key_error" => "密钥无法读取",
        "unsupported" => "暂不支持自动查询",
        "auth" => "认证失败（API Key 无效或已过期）",
        "quota" => "额度不足",
        "rate_limit" => "请求限流",
        "server" => "服务端错误",
        "bad_response" => "响应格式异常",
        "not_supported" => "接口不支持",
        "timeout" => "查询超时",
        "network" => "网络错误",
        _ => "未知错误",
    }
}

#[derive(Clone)]
struct BalanceGroup {
    group_id: String,
    provider: String,
    provider_label: String,
    key_fp: String,
    cache_key: Option<String>,
    aliases: Vec<String>,
    interface_ids: Vec<String>,
    /// 逐接口引用（id, alias），用于响应里的接口级余额列表 interfaces。
    interface_entries: Vec<(String, String)>,
    secret: Option<String>,
    preset_status: Option<&'static str>,
    detail: String,
    is_official: bool,
    pricing_vendor: Option<String>,
}

/// 密钥指纹：SHA-256 十六进制前 16 位；只存指纹，不落原始 Key。
fn secret_fingerprint(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hex(&hasher.finalize()).chars().take(16).collect()
}

fn balance_cache_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join(BALANCE_CACHE_FILE)
}

fn read_balance_cache(layout: &Layout) -> Map<String, Value> {
    let Ok(text) = fs::read_to_string(balance_cache_path(layout)) else {
        return Map::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Map::new();
    };
    if value.get("schema").and_then(Value::as_str) != Some(BALANCE_CACHE_SCHEMA) {
        return Map::new();
    }
    value
        .get("entries")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn write_balance_cache(layout: &Layout, entries: &Map<String, Value>) -> Result<()> {
    let dir = layout.settings_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建配置目录 {}：{e}", plain(&dir)))?;
    let payload = json!({
        "schema": BALANCE_CACHE_SCHEMA,
        "entries": Value::Object(entries.clone()),
    });
    let bytes = serde_json::to_vec_pretty(&payload)?;
    atomic(&balance_cache_path(layout), &bytes)?;
    Ok(())
}

fn balance_cache_fresh(entry: &Value, provider: &str, key_fp: &str, now_ms: u64) -> bool {
    entry.get("provider").and_then(Value::as_str) == Some(provider)
        && entry.get("key_fp").and_then(Value::as_str) == Some(key_fp)
        && entry.get("status").and_then(Value::as_str).is_some()
        && entry
            .get("checked_ms")
            .and_then(Value::as_u64)
            .is_some_and(|t| t <= now_ms.saturating_add(60_000))
        && entry
            .get("expires_ms")
            .and_then(Value::as_u64)
            .is_some_and(|e| e > now_ms)
}

fn balance_amount_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    if text.is_empty()
        || text.chars().count() > 32
        || text.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(text)
}

/// 解析 DeepSeek `/user/balance` 响应（官方字段：is_available、balance_infos[]）。
/// 只校验结构并如实提取，不猜测、不伪造余额。
fn parse_deepseek_balance(
    body: &[u8],
) -> std::result::Result<(Option<bool>, Vec<Value>, bool), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "响应不是有效的 JSON".to_string())?;
    let obj = value
        .as_object()
        .ok_or_else(|| "响应不是 JSON 对象".to_string())?;
    let is_available = match obj.get("is_available") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("is_available 字段格式异常".to_string()),
    };
    let infos = obj
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| "缺少 balance_infos 数组".to_string())?;
    if infos.is_empty() {
        return Err("balance_infos 为空".to_string());
    }
    let mut balances: Vec<Value> = Vec::new();
    let mut low_balance = false;
    for (idx, item) in infos.iter().take(BALANCE_MAX_ITEMS).enumerate() {
        let item = item
            .as_object()
            .ok_or_else(|| format!("balance_infos[{idx}] 不是对象"))?;
        let currency = item
            .get("currency")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| {
                !c.is_empty()
                    && c.chars().count() <= 8
                    && c.chars().all(|ch| ch.is_ascii_alphabetic())
            })
            .ok_or_else(|| format!("balance_infos[{idx}].currency 无效"))?;
        let total = item
            .get("total_balance")
            .and_then(balance_amount_text)
            .ok_or_else(|| format!("balance_infos[{idx}] 缺少或无效的 total_balance"))?;
        let amount: f64 = total
            .parse()
            .map_err(|_| format!("balance_infos[{idx}].total_balance 不是有效数值"))?;
        if !amount.is_finite() || amount < 0.0 {
            return Err(format!("balance_infos[{idx}].total_balance 不是有效数值"));
        }
        let optional_amount = |key: &str| -> std::result::Result<String, String> {
            match item.get(key) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(v) => {
                    balance_amount_text(v).ok_or_else(|| format!("balance_infos[{idx}].{key} 无效"))
                }
            }
        };
        let granted = optional_amount("granted_balance")?;
        let topped_up = optional_amount("topped_up_balance")?;
        if currency.eq_ignore_ascii_case("CNY") && amount < BALANCE_LOW_CNY {
            low_balance = true;
        }
        balances.push(json!({
            "currency": currency.to_ascii_uppercase(),
            "total": total,
            "granted": granted,
            "topped_up": topped_up,
        }));
    }
    Ok((is_available, balances, low_balance))
}

/// 校验金额字段：非负、有限、长度受限的十进制字符串；失败如实报错，不伪造余额。
fn balance_amount_checked(
    value: Option<&Value>,
    field: &str,
) -> std::result::Result<String, String> {
    let text = value
        .and_then(balance_amount_text)
        .ok_or_else(|| format!("缺少或无效的 {field}"))?;
    let amount: f64 = text.parse().map_err(|_| format!("{field} 不是有效数值"))?;
    if !amount.is_finite() || amount < 0.0 {
        return Err(format!("{field} 不是有效数值"));
    }
    Ok(text)
}

fn balance_optional_amount(
    item: &Map<String, Value>,
    key: &str,
    context: &str,
) -> std::result::Result<String, String> {
    match item.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(v) => balance_amount_text(v).ok_or_else(|| format!("{context}.{key} 无效")),
    }
}

/// 解析 Moonshot `/v1/users/me/balance` 响应：data.available_balance（CNY 可用余额）、
/// voucher_balance（赠送）、cash_balance（现金）。结构不符或状态失败时如实报错。
fn parse_moonshot_balance(
    body: &[u8],
) -> std::result::Result<(Option<bool>, Vec<Value>, bool), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "响应不是有效的 JSON".to_string())?;
    let obj = value
        .as_object()
        .ok_or_else(|| "响应不是 JSON 对象".to_string())?;
    let status_flag = match obj.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("status 字段格式异常".to_string()),
    };
    if status_flag == Some(false) {
        return Err("status 为 false（余额查询失败）".to_string());
    }
    match obj.get("code") {
        None | Some(Value::Null) => {}
        Some(v) if v.as_i64() == Some(0) => {}
        Some(_) => return Err("code 表示查询失败".to_string()),
    }
    let data = obj
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "缺少 data 对象".to_string())?;
    let total = balance_amount_checked(data.get("available_balance"), "data.available_balance")?;
    let granted = balance_optional_amount(data, "voucher_balance", "data")?;
    let topped_up = balance_optional_amount(data, "cash_balance", "data")?;
    let amount: f64 = total.parse().unwrap_or(-1.0);
    let low_balance = (0.0..BALANCE_LOW_CNY).contains(&amount);
    Ok((
        status_flag,
        vec![json!({
            "currency": "CNY",
            "total": total,
            "granted": granted,
            "topped_up": topped_up,
        })],
        low_balance,
    ))
}

/// 解析 SiliconFlow `/v1/user/info` 响应：data.balance（可用余额）、chargeBalance（充值余额）。
fn parse_siliconflow_balance(
    body: &[u8],
) -> std::result::Result<(Option<bool>, Vec<Value>, bool), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "响应不是有效的 JSON".to_string())?;
    let obj = value
        .as_object()
        .ok_or_else(|| "响应不是 JSON 对象".to_string())?;
    let status_flag = match obj.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("status 字段格式异常".to_string()),
    };
    if status_flag == Some(false) {
        return Err("status 为 false（余额查询失败）".to_string());
    }
    match obj.get("code") {
        None | Some(Value::Null) => {}
        Some(v) if matches!(v.as_i64(), Some(0) | Some(20_000)) => {}
        Some(_) => return Err("code 表示查询失败".to_string()),
    }
    let data = obj
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "缺少 data 对象".to_string())?;
    let total = balance_amount_checked(data.get("balance"), "data.balance")?;
    let topped_up = balance_optional_amount(data, "chargeBalance", "data")?;
    let amount: f64 = total.parse().unwrap_or(-1.0);
    let low_balance = (0.0..BALANCE_LOW_CNY).contains(&amount);
    Ok((
        status_flag,
        vec![json!({
            "currency": "CNY",
            "total": total,
            "granted": "",
            "topped_up": topped_up,
        })],
        low_balance,
    ))
}

/// 解析 OpenRouter `/api/v1/credits` 响应：data.total_credits - data.total_usage（USD 余额），
/// 用十进制字符串精确相减，保留总额与已用便于核对。
fn parse_openrouter_balance(
    body: &[u8],
) -> std::result::Result<(Option<bool>, Vec<Value>, bool), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "响应不是有效的 JSON".to_string())?;
    let obj = value
        .as_object()
        .ok_or_else(|| "响应不是 JSON 对象".to_string())?;
    let data = obj
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "缺少 data 对象".to_string())?;
    let credits = balance_amount_checked(data.get("total_credits"), "data.total_credits")?;
    let usage = match data.get("total_usage") {
        None | Some(Value::Null) => "0.00".to_string(),
        Some(v) => balance_amount_checked(Some(v), "data.total_usage")?,
    };
    let remaining = crate::billing::sub_decimal(&credits, &usage)
        .ok_or_else(|| "额度字段无法精确计算".to_string())?;
    Ok((
        None,
        vec![json!({
            "currency": "USD",
            "total": remaining,
            "granted": "",
            "topped_up": "",
            "total_credits": credits,
            "total_usage": usage,
        })],
        false,
    ))
}

fn parse_balance_body(
    provider: &str,
    body: &[u8],
) -> std::result::Result<(Option<bool>, Vec<Value>, bool), String> {
    match provider {
        "deepseek" => parse_deepseek_balance(body),
        "moonshot" => parse_moonshot_balance(body),
        "siliconflow" => parse_siliconflow_balance(body),
        "openrouter" => parse_openrouter_balance(body),
        _ => Err("不支持的余额查询供应商".to_string()),
    }
}

fn collect_balance_groups(models: &Value, secret_dir: &Path) -> Vec<BalanceGroup> {
    let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let mut groups: Vec<BalanceGroup> = Vec::new();
    for iface in &interfaces {
        let id = iface["id"].as_str().unwrap_or("").trim().to_string();
        if id.is_empty() {
            continue;
        }
        let alias = iface["alias"].as_str().unwrap_or("").trim().to_string();
        let vendor = iface["vendor"].as_str().unwrap_or("").trim().to_string();
        let base_url = iface["base_url"].as_str().unwrap_or("");
        let pricing_vendor = crate::billing::identify_vendor_by_base_url(base_url)
            .map(|entry| entry.vendor.to_string());
        let (provider, provider_label, group_id, key_fp, secret, preset_status, detail) =
            match identify_balance_provider(base_url) {
                Some(provider) => {
                    let label = balance_provider_label(provider).to_string();
                    if !secret_exists(secret_dir, &id) {
                        (
                            provider.to_string(),
                            label,
                            format!("{provider}:no_key"),
                            String::new(),
                            None,
                            Some("no_key"),
                            format!("接口 {alias} 尚未保存密钥"),
                        )
                    } else {
                        match read_secret(secret_dir, &id) {
                            Ok(secret) if !secret.trim().is_empty() => {
                                let fp = secret_fingerprint(&secret);
                                (
                                    provider.to_string(),
                                    label,
                                    format!("{provider}:key:{fp}"),
                                    fp,
                                    Some(secret),
                                    None,
                                    String::new(),
                                )
                            }
                            Ok(_) => (
                                provider.to_string(),
                                label,
                                format!("{provider}:no_key"),
                                String::new(),
                                None,
                                Some("no_key"),
                                format!("接口 {alias} 的密钥为空"),
                            ),
                            Err(err) => (
                                provider.to_string(),
                                label,
                                format!("{provider}:key_error"),
                                String::new(),
                                None,
                                Some("key_error"),
                                format!("接口 {alias} 的密钥无法读取：{err}"),
                            ),
                        }
                    }
                }
                None => {
                    let platform = balance_platform_label(&vendor, base_url);
                    let host = url_host(base_url).unwrap_or_default();
                    let provider = if vendor.is_empty() {
                        "unknown".to_string()
                    } else {
                        vendor.clone()
                    };
                    let label = if vendor.is_empty() {
                        "未识别平台".to_string()
                    } else {
                        vendor.clone()
                    };
                    (
                        provider,
                        label,
                        format!("unsupported:{vendor}:{host}"),
                        String::new(),
                        None,
                        Some("unsupported"),
                        format!("暂不支持自动查询（平台：{platform}）"),
                    )
                }
            };
        let cache_key = if preset_status.is_none() {
            Some(format!("{provider}:{key_fp}"))
        } else {
            None
        };
        let is_official = identify_balance_provider(base_url).is_some();
        if let Some(existing) = groups.iter_mut().find(|g| g.group_id == group_id) {
            push_unique(&mut existing.aliases, alias.clone());
            push_unique(&mut existing.interface_ids, id.clone());
            existing.interface_entries.push((id, alias));
            if existing.secret.is_none() {
                existing.secret = secret;
            }
            if !detail.is_empty() && !existing.detail.contains(&detail) {
                if !existing.detail.is_empty() {
                    existing.detail.push('；');
                }
                existing.detail.push_str(&detail);
            }
        } else {
            let mut aliases = Vec::new();
            push_unique(&mut aliases, alias.clone());
            let mut interface_ids = Vec::new();
            push_unique(&mut interface_ids, id.clone());
            let interface_entries = vec![(id, alias)];
            groups.push(BalanceGroup {
                group_id,
                provider,
                provider_label,
                key_fp,
                cache_key,
                aliases,
                interface_ids,
                interface_entries,
                secret,
                preset_status,
                detail,
                is_official,
                pricing_vendor,
            });
        }
    }
    groups
}

fn query_balance(provider: &str, endpoint: &str, secret: &str, timeout_ms: u32) -> Value {
    let auth = format!("Bearer {secret}");
    let headers = [
        ("Authorization", auth.as_str()),
        ("Accept", "application/json"),
    ];
    let started = std::time::Instant::now();
    let reply = ccb_win_platform::http("GET", endpoint, &headers, None, timeout_ms);
    let checked_ms = now();
    let expires_ms = checked_ms.saturating_add(BALANCE_TTL_MS);
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let entry = |status: &str,
                 http_status: Option<u16>,
                 is_available: Value,
                 balances: Value,
                 low_balance: Value,
                 detail: String|
     -> Value {
        json!({
            "provider": provider,
            "status": status,
            "status_label": balance_status_label(status),
            "http_status": http_status,
            "is_available": is_available,
            "balances": balances,
            "low_balance": low_balance,
            "detail": detail,
            "checked_ms": checked_ms,
            "expires_ms": expires_ms,
            "latency_ms": latency_ms,
        })
    };
    match reply {
        Ok(reply) => {
            let http_status = Some(reply.status);
            if (200..=299).contains(&reply.status) {
                match parse_balance_body(provider, &reply.body) {
                    Ok((is_available, balances, low_balance)) => {
                        let summary = balances
                            .iter()
                            .filter_map(|b| {
                                b.get("currency")
                                    .and_then(Value::as_str)
                                    .zip(b.get("total").and_then(Value::as_str))
                                    .map(|(currency, total)| format!("{currency} {total}"))
                            })
                            .collect::<Vec<_>>()
                            .join(" / ");
                        entry(
                            "ok",
                            http_status,
                            json!(is_available),
                            json!(balances),
                            json!(low_balance),
                            format!("查询成功：{summary}"),
                        )
                    }
                    Err(reason) => entry(
                        "bad_response",
                        http_status,
                        Value::Null,
                        json!([]),
                        Value::Null,
                        detail_with_body(
                            &format!("HTTP {} 余额响应异常（{reason}）", reply.status),
                            &reply.body,
                            secret,
                        ),
                    ),
                }
            } else {
                let class = classify_http_status(reply.status, &reply.body);
                let prefix = format!("HTTP {}（{}）", reply.status, check_class_label(class));
                entry(
                    class,
                    http_status,
                    Value::Null,
                    json!([]),
                    Value::Null,
                    detail_with_body(&prefix, &reply.body, secret),
                )
            }
        }
        Err(err) => {
            let (status, prefix) = if is_timeout_error(&err) {
                (
                    "timeout",
                    format!("余额查询超时（{timeout_ms} 毫秒内未响应）"),
                )
            } else {
                ("network", "余额查询网络请求失败".to_string())
            };
            entry(
                status,
                None,
                Value::Null,
                json!([]),
                Value::Null,
                finalize_detail(&format!("{prefix}：{err}"), secret),
            )
        }
    }
}

fn models_balance_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    models_balance_at_with(layout, secret_dir, raw, None, BALANCE_TIMEOUT_MS)
}

/// 仅供单元测试注入官方地址的 mock endpoint；生产入口全部固定为官方白名单地址。
#[derive(Default)]
struct BalanceEndpoints<'a> {
    deepseek: Option<&'a str>,
    moonshot: Option<&'a str>,
    siliconflow: Option<&'a str>,
    openrouter: Option<&'a str>,
}

impl BalanceEndpoints<'_> {
    fn for_provider(&self, provider: &str) -> Option<&str> {
        match provider {
            "deepseek" => self.deepseek,
            "moonshot" => self.moonshot,
            "siliconflow" => self.siliconflow,
            "openrouter" => self.openrouter,
            _ => None,
        }
    }
}

fn models_balance_at_with(
    layout: &Layout,
    secret_dir: &Path,
    raw: &str,
    endpoint_override: Option<&str>,
    timeout_ms: u32,
) -> Result<Value> {
    let overrides = BalanceEndpoints {
        deepseek: endpoint_override,
        ..BalanceEndpoints::default()
    };
    models_balance_at_with_endpoints(layout, secret_dir, raw, &overrides, timeout_ms)
}

/// 核心实现：`overrides` 仅供单元测试指向本地 mock；生产入口固定用官方白名单地址。
fn models_balance_at_with_endpoints(
    layout: &Layout,
    secret_dir: &Path,
    raw: &str,
    overrides: &BalanceEndpoints<'_>,
    timeout_ms: u32,
) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "余额查询参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("余额查询参数必须是 JSON 对象".into());
    };
    let force = match obj.get("force") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("force 字段格式错误".into()),
    };
    let models = read_models(layout);
    let groups = collect_balance_groups(&models, secret_dir);
    let mut cache = read_balance_cache(layout);
    let mut cache_changed = false;
    let lookup_now = now();
    let mut wallets: Vec<Value> = Vec::new();
    for group in &groups {
        let Some(preset_status) = group.preset_status else {
            let Some(secret) = group.secret.as_deref() else {
                continue;
            };
            let cache_key = group.cache_key.clone().unwrap_or_default();
            let cached_entry = cache.get(&cache_key).cloned();
            let use_cache = !force
                && cached_entry.as_ref().is_some_and(|e| {
                    balance_cache_fresh(e, &group.provider, &group.key_fp, lookup_now)
                });
            let (entry, cached_flag) = if use_cache {
                (cached_entry.unwrap_or(Value::Null), true)
            } else {
                let endpoint = overrides
                    .for_provider(&group.provider)
                    .or_else(|| balance_endpoint(&group.provider))
                    .unwrap_or(DEEPSEEK_BALANCE_URL);
                let mut fresh = query_balance(&group.provider, endpoint, secret, timeout_ms);
                if let Some(map) = fresh.as_object_mut() {
                    map.insert("provider".to_string(), json!(group.provider));
                    map.insert("key_fp".to_string(), json!(group.key_fp));
                }
                cache.insert(cache_key, fresh.clone());
                cache_changed = true;
                (fresh, false)
            };
            let output_now = now();
            let status = entry["status"]
                .as_str()
                .unwrap_or("bad_response")
                .to_string();
            let checked_ms = entry["checked_ms"].as_u64();
            let expires_ms = entry["expires_ms"].as_u64();
            let stale = expires_ms.is_some_and(|at| at <= output_now);
            let official_endpoint =
                balance_endpoint(&group.provider).unwrap_or(DEEPSEEK_BALANCE_URL);
            wallets.push(json!({
                "provider": group.provider,
                "provider_label": group.provider_label,
                "source": format!("自动 · {}", group.provider_label),
                "key_fp": group.key_fp,
                "is_official": group.is_official,
                "pricing_vendor": group.pricing_vendor,
                "aliases": group.aliases,
                "interface_ids": group.interface_ids,
                "interface_count": group.interface_entries.len(),
                "wallet_group_id": format!("wallet:{}", group.provider),
                "status": status,
                "status_label": balance_status_label(&status),
                "detail": entry.get("detail").cloned().unwrap_or(json!("")),
                "http_status": entry.get("http_status").cloned().unwrap_or(Value::Null),
                "is_available": entry.get("is_available").cloned().unwrap_or(Value::Null),
                "balances": entry.get("balances").cloned().unwrap_or(json!([])),
                "low_balance": entry.get("low_balance").cloned().unwrap_or(Value::Null),
                "checked_ms": checked_ms,
                "expires_ms": expires_ms,
                "age_ms": checked_ms.map(|at| output_now.saturating_sub(at)),
                "cached": cached_flag,
                "stale": stale,
                "endpoint": official_endpoint,
            }));
            continue;
        };
        let detail = match preset_status {
            "no_key" => format!("{}（请在「API 接入」中填写或检查密钥后刷新）", group.detail),
            _ => group.detail.clone(),
        };
        wallets.push(json!({
            "provider": group.provider,
            "provider_label": group.provider_label,
            "source": if preset_status == "unsupported" { Value::Null } else { json!(format!("自动 · {}", group.provider_label)) },
            "key_fp": group.key_fp,
            "is_official": group.is_official,
            "pricing_vendor": group.pricing_vendor,
            "aliases": group.aliases,
            "interface_ids": group.interface_ids,
            "interface_count": group.interface_entries.len(),
            "wallet_group_id": format!("wallet:{}", group.provider),
            "status": preset_status,
            "status_label": balance_status_label(preset_status),
            "detail": detail,
            "http_status": Value::Null,
            "is_available": Value::Null,
            "balances": json!([]),
            "low_balance": Value::Null,
            "checked_ms": Value::Null,
            "expires_ms": Value::Null,
            "age_ms": Value::Null,
            "cached": false,
            "stale": false,
            "endpoint": Value::Null,
        }));
    }
    if cache_changed {
        write_balance_cache(layout, &cache)?;
    }
    let wallet_groups = collect_balance_wallet_groups(&wallets);
    let interfaces = collect_balance_interfaces(&wallets, &groups);
    let aggregates = collect_balance_aggregates(&wallets, &wallet_groups);
    let (total, total_cny, total_cny_text, has_cny, low) = collect_balance_totals(&wallet_groups);
    let deduped = collect_balance_deduped(&wallets, &wallet_groups, &groups);
    Ok(json!({
        "ok": true,
        "now_ms": now(),
        "ttl_ms": BALANCE_TTL_MS,
        "low_threshold_cny": BALANCE_LOW_CNY,
        "total": total,
        "total_cny": total_cny,
        "total_cny_text": if has_cny { json!(total_cny_text) } else { Value::Null },
        "has_cny_balance": has_cny,
        "low": low,
        "wallets": wallets,
        "wallet_groups": wallet_groups,
        "interfaces": interfaces,
        "deduped": deduped,
        "aggregates": aggregates,
    }))
}

fn wallet_group_id(provider: &str) -> String {
    format!("wallet:{provider}")
}

/// 钱包去重分组：同厂商同 Key 指纹已在 `collect_balance_groups` 合并为一个钱包；
/// 同厂商不同 Key 无法区分钱包时，聚合层按厂商归为 1 个钱包只计一次（取首个非错误代表读数）。
/// 界面仍通过 `wallets`/`interfaces` 逐接口展示各自余额。
fn collect_balance_wallet_groups(wallets: &[Value]) -> Vec<Value> {
    use std::collections::BTreeMap;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for wallet in wallets {
        let provider = wallet["provider"].as_str().unwrap_or("").to_string();
        if !grouped.contains_key(&provider) {
            order.push(provider.clone());
        }
        grouped.entry(provider).or_default().push(wallet);
    }
    let mut out = Vec::new();
    for provider in order {
        let Some(list) = grouped.get(&provider) else {
            continue;
        };
        if list.is_empty() {
            continue;
        }
        let rep = list
            .iter()
            .find(|wallet| wallet["status"].as_str() == Some("ok"))
            .copied()
            .unwrap_or(list[0]);
        let mut key_fps: Vec<String> = Vec::new();
        let mut interface_ids: Vec<String> = Vec::new();
        let mut aliases: Vec<String> = Vec::new();
        for wallet in list {
            let fp = wallet["key_fp"].as_str().unwrap_or("").to_string();
            if !fp.is_empty() && !key_fps.contains(&fp) {
                key_fps.push(fp);
            }
            for item in wallet["interface_ids"].as_array().into_iter().flatten() {
                if let Some(id) = item.as_str() {
                    push_unique(&mut interface_ids, id.to_string());
                }
            }
            for item in wallet["aliases"].as_array().into_iter().flatten() {
                if let Some(alias) = item.as_str() {
                    push_unique(&mut aliases, alias.to_string());
                }
            }
        }
        let merged_wallets = list.len();
        let merged_interfaces = interface_ids.len();
        let dedupe = if merged_wallets > 1 {
            "vendor"
        } else {
            "key_fp"
        };
        let reason = if merged_wallets > 1 {
            format!(
                "同厂商 {} 个不同 Key 无法区分钱包，按 1 个钱包计（取代表读数 {}，不重复累加）",
                merged_wallets,
                rep["key_fp"].as_str().unwrap_or("—")
            )
        } else if merged_interfaces > 1 {
            format!(
                "同一凭证（Key）被 {} 个接口共用，只计 1 个钱包",
                merged_interfaces
            )
        } else {
            String::new()
        };
        let status = rep["status"].as_str().unwrap_or("").to_string();
        out.push(json!({
            "wallet_group_id": wallet_group_id(&provider),
            "provider": provider,
            "provider_label": rep["provider_label"].clone(),
            "dedupe": dedupe,
            "key_fps": key_fps,
            "representative_key_fp": rep["key_fp"].clone(),
            "interface_ids": interface_ids,
            "aliases": aliases,
            "merged_wallets": merged_wallets,
            "merged_interfaces": merged_interfaces,
            "merged_reason": reason,
            "status": status,
            "status_label": rep["status_label"].clone(),
            "detail": rep["detail"].clone(),
            "is_available": rep["is_available"].clone(),
            "balances": rep["balances"].clone(),
            "low_balance": rep["low_balance"].clone(),
            "checked_ms": rep["checked_ms"].clone(),
            "expires_ms": rep["expires_ms"].clone(),
            "stale": rep["stale"].clone(),
            "counted": status == "ok",
        }));
    }
    out
}

/// 接口级余额列表：每个接口一条（同一钱包被多个接口共用时也各自列示），
/// 字段口径与钱包一致，方便界面逐接口展示余额。
fn collect_balance_interfaces(wallets: &[Value], groups: &[BalanceGroup]) -> Vec<Value> {
    let mut rows = Vec::new();
    for (idx, wallet) in wallets.iter().enumerate() {
        let entries = groups
            .get(idx)
            .map(|group| group.interface_entries.clone())
            .unwrap_or_default();
        let shared_by = entries.len();
        for (interface_id, alias) in entries {
            rows.push(json!({
                "interface_id": interface_id,
                "alias": alias,
                "provider": wallet["provider"].clone(),
                "provider_label": wallet["provider_label"].clone(),
                "key_fp": wallet["key_fp"].clone(),
                "wallet_group_id": wallet["wallet_group_id"].clone(),
                "credential_wallet_id": groups.get(idx).map(|g| g.group_id.clone()).unwrap_or_default(),
                "is_official": wallet["is_official"].clone(),
                "pricing_vendor": wallet["pricing_vendor"].clone(),
                "status": wallet["status"].clone(),
                "status_label": wallet["status_label"].clone(),
                "detail": wallet["detail"].clone(),
                "http_status": wallet["http_status"].clone(),
                "is_available": wallet["is_available"].clone(),
                "balances": wallet["balances"].clone(),
                "low_balance": wallet["low_balance"].clone(),
                "checked_ms": wallet["checked_ms"].clone(),
                "expires_ms": wallet["expires_ms"].clone(),
                "age_ms": wallet["age_ms"].clone(),
                "cached": wallet["cached"].clone(),
                "stale": wallet["stale"].clone(),
                "endpoint": wallet["endpoint"].clone(),
                "shared_by": shared_by,
                "shared": shared_by > 1,
            }));
        }
    }
    rows
}

/// 按币种聚合（基于去重后的钱包分组：同一钱包只计一次），十进制字符串精确相加；
/// failed 统计未成功钱包数，complete = failed==0。
fn collect_balance_aggregates(wallets: &[Value], wallet_groups: &[Value]) -> Vec<Value> {
    use std::collections::BTreeMap;
    let failed = wallets
        .iter()
        .filter(|wallet| wallet["status"].as_str() != Some("ok"))
        .count();
    let groups_failed = wallet_groups
        .iter()
        .filter(|group| group["status"].as_str() != Some("ok"))
        .count();
    let mut groups: BTreeMap<String, (String, Vec<Value>)> = BTreeMap::new();
    for group in wallet_groups {
        if group["status"].as_str() != Some("ok") {
            continue;
        }
        let Some(balances) = group["balances"].as_array() else {
            continue;
        };
        let provider = group["provider"].as_str().unwrap_or("").to_string();
        let provider_label = group["provider_label"].as_str().unwrap_or("").to_string();
        let key_fp = group["representative_key_fp"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let aliases = group["aliases"].clone();
        let merged_wallets = group["merged_wallets"].as_u64().unwrap_or(1);
        let merged_interfaces = group["merged_interfaces"].as_u64().unwrap_or(0);
        for balance in balances {
            let Some(currency) = balance["currency"]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty())
            else {
                continue;
            };
            let Some(total_raw) = balance["total"].as_str() else {
                continue;
            };
            let Some(total) = crate::billing::normalize_decimal(total_raw) else {
                continue;
            };
            let total_display = total_raw.trim().to_string();
            let entry = groups
                .entry(currency.to_ascii_uppercase())
                .or_insert_with(|| (String::new(), Vec::new()));
            if entry.0.is_empty() {
                entry.0 = total.clone();
            } else if let Some(sum) = crate::billing::add_decimal(&entry.0, &total) {
                entry.0 = sum;
            }
            entry.1.push(json!({
                "provider": provider,
                "provider_label": provider_label,
                "key_fp": key_fp,
                "total": total_display,
                "aliases": aliases,
                "merged_wallets": merged_wallets,
                "merged_interfaces": merged_interfaces,
                "wallet_group_id": group["wallet_group_id"].clone(),
            }));
        }
    }
    groups
        .into_iter()
        .map(|(currency, (total, accounts))| {
            let mut providers: Vec<String> = Vec::new();
            let mut wallet_names: Vec<String> = Vec::new();
            for account in &accounts {
                let label = account["provider_label"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| account["provider"].as_str())
                    .unwrap_or("未知平台")
                    .to_string();
                push_unique(&mut providers, label.clone());
                let aliases = account["aliases"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("、")
                    })
                    .unwrap_or_default();
                let name = if aliases.is_empty() {
                    label
                } else {
                    format!("{label} / {aliases}")
                };
                push_unique(&mut wallet_names, name);
            }
            json!({
                "currency": currency,
                "total": if total.is_empty() { "0.00".to_string() } else { total },
                "accounts": accounts,
                "providers": providers,
                "wallets": wallet_names,
                "complete": failed == 0,
                "failed": failed,
                "groups_failed": groups_failed,
                "deduped": true,
            })
        })
        .collect()
}

/// 去重钱包汇总：`total` 为按币种映射（如 {"CNY":"12.34","USD":"38.25"}），
/// `total_cny` 数值口径（元，仅含 status=ok 的去重钱包可用余额；未知/全失败时为 null，
/// 不把未知余额当 0 假装完整），`low` 为 CNY 合计 < 5 元（未知时 false）。
fn collect_balance_totals(wallet_groups: &[Value]) -> (Value, Value, String, bool, bool) {
    use std::collections::BTreeMap;
    let mut totals: BTreeMap<String, String> = BTreeMap::new();
    for group in wallet_groups {
        if group["status"].as_str() != Some("ok") {
            continue;
        }
        let Some(balances) = group["balances"].as_array() else {
            continue;
        };
        for balance in balances {
            let Some(currency) = balance["currency"]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty())
            else {
                continue;
            };
            let Some(total_raw) = balance["total"].as_str() else {
                continue;
            };
            let Some(total) = crate::billing::normalize_decimal(total_raw) else {
                continue;
            };
            let key = currency.to_ascii_uppercase();
            let sum = match totals.get(&key) {
                Some(existing) => crate::billing::add_decimal(existing, &total)
                    .unwrap_or_else(|| existing.clone()),
                None => total.clone(),
            };
            totals.insert(key, sum);
        }
    }
    let has_cny = totals.contains_key("CNY");
    let cny_text = totals
        .get("CNY")
        .cloned()
        .unwrap_or_else(|| "0.00".to_string());
    let total_cny: f64 = cny_text.parse().unwrap_or(0.0);
    let low = has_cny && total_cny < BALANCE_LOW_CNY;
    let total_cny_value = if has_cny {
        json!(total_cny)
    } else {
        Value::Null
    };
    let map: Map<String, Value> = totals.into_iter().map(|(k, v)| (k, json!(v))).collect();
    (Value::Object(map), total_cny_value, cny_text, has_cny, low)
}

fn collect_balance_deduped(
    wallets: &[Value],
    wallet_groups: &[Value],
    groups: &[BalanceGroup],
) -> Value {
    let interfaces_total: usize = groups.iter().map(|g| g.interface_entries.len()).sum();
    let merged_wallets: usize = wallet_groups
        .iter()
        .map(|g| g["merged_wallets"].as_u64().unwrap_or(1).saturating_sub(1) as usize)
        .sum();
    let notes: Vec<String> = wallet_groups
        .iter()
        .filter_map(|group| {
            let reason = group["merged_reason"].as_str().unwrap_or("");
            if reason.is_empty() {
                None
            } else {
                Some(format!(
                    "{}：{}",
                    group["provider_label"].as_str().unwrap_or(""),
                    reason
                ))
            }
        })
        .collect();
    json!({
        "interfaces": interfaces_total,
        "wallets": wallets.len(),
        "wallet_groups": wallet_groups.len(),
        "merged_wallets": merged_wallets,
        "merged_keys": merged_wallets,
        "policy": "同一 Key 指纹（含多接口共用）只算 1 个钱包；同厂商不同 Key 无法区分钱包时按厂商聚合成 1 个钱包只计一次（取首个成功读数，不重复累加）；界面仍逐接口展示各自余额。",
        "notes": notes,
    })
}

// ---------------------------------------------------------------------------
// 计费总览 billing-overview（内置价格表 + 官方接口识别 + 自动计费台账）
// ---------------------------------------------------------------------------

fn billing_overview_at(layout: &Layout, _secret_dir: &Path, raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    let mut refresh = false;
    let mut auto_refresh = false;
    if !trimmed.is_empty() {
        let input: Value =
            serde_json::from_str(trimmed).map_err(|_| "计费总览参数不是有效的 JSON".to_string())?;
        if !input.is_object() && !input.is_null() {
            return Err("计费总览参数必须是 JSON 对象".into());
        }
        if let Some(obj) = input.as_object() {
            let flag = |key: &str| -> Result<bool> {
                match obj.get(key) {
                    None | Some(Value::Null) => Ok(false),
                    Some(Value::Bool(value)) => Ok(*value),
                    Some(_) => Err(format!("{key} 字段格式错误").into()),
                }
            };
            refresh = flag("refresh")?;
            auto_refresh = flag("auto_refresh")?;
        }
    }
    let settings_dir = layout.settings_dir();
    // refresh=true：显式同步刷新在线价目（6 秒超时/来源，失败保留旧缓存）；
    // auto_refresh=true：仅缓存过期/缺失时后台线程慢刷新，本请求立即返回、不阻塞。
    // 默认 {}：完全离线读基线+缓存，不发任何网络请求。
    let mut auto_refresh_started = false;
    if refresh {
        let _ = crate::billing::refresh_pricing_with_sources(
            &settings_dir,
            crate::billing::PRICING_SOURCES,
            crate::billing::PRICING_FETCH_TIMEOUT_MS,
        );
    } else if auto_refresh {
        auto_refresh_started = crate::billing::maybe_spawn_pricing_refresh(layout.clone());
    }
    let pricing = crate::billing::pricing_json_effective(&settings_dir);
    let mut pricing_refresh = crate::billing::pricing_refresh_info(&settings_dir);
    if let Some(obj) = pricing_refresh.as_object_mut() {
        obj.insert("auto_refresh_requested".to_string(), json!(auto_refresh));
        obj.insert(
            "auto_refresh_started".to_string(),
            json!(auto_refresh_started),
        );
        obj.insert("refreshed_sync".to_string(), json!(refresh));
    }
    let models = read_models(layout);
    let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let mut official_count = 0usize;
    let mut interface_items: Vec<Value> = Vec::new();
    for iface in &interfaces {
        let id = iface["id"].as_str().unwrap_or("").to_string();
        let alias = iface["alias"].as_str().unwrap_or("").to_string();
        let provider = iface["vendor"].as_str().unwrap_or("").to_string();
        let base_url = iface["base_url"].as_str().unwrap_or("");
        let host = url_host(base_url).unwrap_or_default();
        let vendor = crate::billing::identify_vendor_by_base_url(base_url);
        let pricing_vendor = vendor.map(|entry| entry.vendor);
        let is_official = crate::billing::is_official_base_url(base_url);
        if is_official {
            official_count += 1;
        }
        let mut matched_models: Vec<String> = Vec::new();
        if let Some(vendor) = vendor {
            for model in iface["models"].as_array().into_iter().flatten() {
                if let Some(mid) = model["id"].as_str().map(str::trim)
                    && !mid.is_empty()
                    && crate::billing::pricing_lookup(&settings_dir, vendor.vendor, mid).is_some()
                {
                    push_unique(&mut matched_models, mid.to_string());
                }
            }
            for model in iface["enabled_models"].as_array().into_iter().flatten() {
                if let Some(mid) = model.as_str().map(str::trim)
                    && !mid.is_empty()
                    && crate::billing::pricing_lookup(&settings_dir, vendor.vendor, mid).is_some()
                {
                    push_unique(&mut matched_models, mid.to_string());
                }
            }
        }
        interface_items.push(json!({
            "id": id,
            "alias": alias,
            "provider": provider,
            "host": host,
            "is_official": is_official,
            "pricing_vendor": pricing_vendor,
            "matched_models": matched_models,
        }));
    }
    Ok(json!({
        "ok": true,
        "now_ms": now(),
        "pricing_version": crate::billing::PRICING_VERSION,
        "pricing": pricing,
        "pricing_refresh": pricing_refresh,
        "official": {
            "total_interfaces": interfaces.len(),
            "official_interfaces": official_count,
            "interfaces": interface_items,
        },
        "auto_billing": crate::billing::auto_billing_overview(layout),
    }))
}

// ---------------------------------------------------------------------------
// 模型接入工具：重复检测 models-duplicates、合并 models-merge、草稿测试 models-check-draft
// ---------------------------------------------------------------------------

/// 归一化接口地址用于分组比较：scheme/host 小写、去尾部斜杠，保留端口与路径大小写。
fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.trim_end_matches('/').to_string();
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let tail = &rest[end..];
    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let host_lower = if let Some(inner) = host_port.strip_prefix('[') {
        match inner.split_once(']') {
            Some((h, port)) => format!("[{}]{}", h.to_ascii_lowercase(), port),
            None => host_port.to_ascii_lowercase(),
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((h, port)) => format!("{}:{}", h.to_ascii_lowercase(), port),
            None => host_port.to_ascii_lowercase(),
        }
    };
    let mut out = format!("{scheme_lower}://");
    if let Some(u) = userinfo {
        out.push_str(u);
        out.push('@');
    }
    out.push_str(&host_lower);
    out.push_str(tail);
    while out.ends_with('/') {
        out.pop();
    }
    out
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.iter().any(|x| x == &item) {
        list.push(item);
    }
}

/// 读取某接口在 assignments（含旧 apps 回填）与 legacy apps.*.interface 中的引用标签。
fn assignment_refs_detailed(models: &Value, id: &str) -> Vec<String> {
    let assignments = resolve_assignments(models);
    let mut out: Vec<String> = Vec::new();
    for role in CONSOLE_ROLES {
        if assignments["console"][role]["interface"].as_str() == Some(id) {
            let label = match role {
                "agent" => "中控台 · Agent",
                "assistant" => "中控台 · AI 调度建议",
                _ => "中控台 · AI 自动值守",
            };
            push_unique(&mut out, label.to_string());
        }
    }
    if let Some(rows) = assignments["swarm"]["models"].as_array() {
        for row in rows {
            if row["interface"].as_str() == Some(id) {
                if row["enabled"].as_bool() == Some(false) {
                    push_unique(&mut out, "蜂群 · 模型（已停用）".to_string());
                } else {
                    push_unique(&mut out, "蜂群 · 模型".to_string());
                }
            }
        }
    }
    if assignments["swarm"]["coordinator"]["backend"].as_str() == Some("api")
        && assignments["swarm"]["coordinator"]["interface"].as_str() == Some(id)
    {
        push_unique(&mut out, "蜂群 · 协调器".to_string());
    }
    if let Some(profiles) = assignments["btfly"]["profiles"].as_array() {
        for profile in profiles {
            if profile["interface"].as_str() == Some(id) {
                let name = profile["name"].as_str().unwrap_or("default");
                push_unique(&mut out, format!("BTFLy · {name}"));
            }
        }
    }
    if let Some(apps) = models.get("apps").and_then(Value::as_object) {
        for (key, value) in apps {
            if value.get("interface").and_then(Value::as_str) == Some(id) {
                push_unique(&mut out, format!("旧版应用 · {}", app_label(key)));
            }
        }
    }
    out
}

fn models_duplicates_at(layout: &Layout, secret_dir: &Path) -> Result<Value> {
    let models = read_models(layout);
    let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let mut buckets: Vec<(String, Vec<usize>)> = Vec::new();
    for (idx, iface) in interfaces.iter().enumerate() {
        let id = iface["id"].as_str().unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        let base = normalize_base_url(iface["base_url"].as_str().unwrap_or(""));
        if base.is_empty() {
            continue;
        }
        match buckets.iter_mut().find(|(b, _)| b == &base) {
            Some((_, list)) => list.push(idx),
            None => buckets.push((base, vec![idx])),
        }
    }
    let mut groups: Vec<Value> = Vec::new();
    for (base_url, idxs) in buckets {
        if idxs.len() < 2 {
            continue;
        }
        let mut ids: Vec<String> = Vec::new();
        let mut aliases: Vec<String> = Vec::new();
        let mut items: Vec<Value> = Vec::new();
        let mut group_refs: Vec<String> = Vec::new();
        let mut all_have = true;
        let mut all_read = true;
        let mut first_secret: Option<String> = None;
        let mut same = true;
        for idx in &idxs {
            let iface = &interfaces[*idx];
            let id = iface["id"].as_str().unwrap_or("").to_string();
            let alias = iface["alias"].as_str().unwrap_or("").to_string();
            let has_secret = secret_exists(secret_dir, &id);
            let refs = assignment_refs_detailed(&models, &id);
            for r in &refs {
                push_unique(&mut group_refs, r.clone());
            }
            ids.push(id.clone());
            aliases.push(alias.clone());
            items.push(json!({
                "id": id,
                "alias": alias,
                "has_secret": has_secret,
                "refs": refs,
            }));
            if has_secret {
                match read_secret(secret_dir, &id) {
                    Ok(secret) => match &first_secret {
                        Some(prev) if *prev != secret => same = false,
                        Some(_) => {}
                        None => first_secret = Some(secret),
                    },
                    Err(_) => all_read = false,
                }
            } else {
                all_have = false;
            }
        }
        let same_secret = if all_have && all_read {
            Some(same)
        } else {
            None
        };
        let count = ids.len();
        groups.push(json!({
            "base_url": base_url,
            "ids": ids,
            "aliases": aliases,
            "count": count,
            "interfaces": items,
            "refs": group_refs,
            "same_secret": same_secret,
        }));
    }
    let group_count = groups.len();
    Ok(json!({
        "ok": true,
        "groups": groups,
        "group_count": group_count,
    }))
}

fn matches_source(value: Option<&Value>, sources: &[String]) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| sources.iter().any(|x| x == s))
}

/// 原地把存储的 assignments 与 legacy apps.*.interface 中指向 sources 的引用改到 target_id。
fn remap_references(models: &mut Value, sources: &[String], target_id: &str) -> Vec<String> {
    let mut changed: Vec<String> = Vec::new();
    let record = |label: String, changed: &mut Vec<String>| {
        push_unique(changed, label);
    };
    if let Some(assignments) = models.get_mut("assignments").and_then(Value::as_object_mut) {
        if let Some(console) = assignments
            .get_mut("console")
            .and_then(Value::as_object_mut)
        {
            for role in CONSOLE_ROLES {
                if let Some(obj) = console.get_mut(role).and_then(Value::as_object_mut)
                    && matches_source(obj.get("interface"), sources)
                {
                    obj.insert("interface".to_string(), json!(target_id));
                    let label = match role {
                        "agent" => "中控台 · Agent",
                        "assistant" => "中控台 · AI 调度建议",
                        _ => "中控台 · AI 自动值守",
                    };
                    record(label.to_string(), &mut changed);
                }
            }
        }
        if let Some(swarm) = assignments.get_mut("swarm").and_then(Value::as_object_mut) {
            if let Some(rows) = swarm.get_mut("models").and_then(Value::as_array_mut) {
                for row in rows.iter_mut() {
                    if row.get("backend").and_then(Value::as_str) == Some("api")
                        && matches_source(row.get("interface"), sources)
                    {
                        row["interface"] = json!(target_id);
                        record("蜂群 · 模型".to_string(), &mut changed);
                    }
                }
            }
            if let Some(coord) = swarm.get_mut("coordinator").and_then(Value::as_object_mut)
                && coord.get("backend").and_then(Value::as_str) == Some("api")
                && matches_source(coord.get("interface"), sources)
            {
                coord.insert("interface".to_string(), json!(target_id));
                record("蜂群 · 协调器".to_string(), &mut changed);
            }
        }
        if let Some(btfly) = assignments.get_mut("btfly").and_then(Value::as_object_mut)
            && let Some(profiles) = btfly.get_mut("profiles").and_then(Value::as_array_mut)
        {
            for profile in profiles.iter_mut() {
                if matches_source(profile.get("interface"), sources) {
                    let name = profile
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("default")
                        .to_string();
                    profile["interface"] = json!(target_id);
                    record(format!("BTFLy · {name}"), &mut changed);
                }
            }
        }
    }
    if let Some(apps) = models.get_mut("apps").and_then(Value::as_object_mut) {
        for (key, value) in apps.iter_mut() {
            if let Some(obj) = value.as_object_mut()
                && matches_source(obj.get("interface"), sources)
            {
                obj.insert("interface".to_string(), json!(target_id));
                record(format!("旧版应用 · {}", app_label(key)), &mut changed);
            }
        }
    }
    changed
}

fn models_backup_path(layout: &Layout, stamp_ms: u64) -> PathBuf {
    let stem = models_path(layout);
    let stamp = chrono::DateTime::from_timestamp_millis(stamp_ms as i64)
        .map(|v| v.format("%Y%m%d-%H%M%S").to_string())
        .unwrap_or_else(|| format!("{stamp_ms}"));
    let prefix = format!("models.json.bak-{stamp}");
    let dir = stem.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut taken = false;
    let mut max_suffix: u32 = 0;
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == prefix {
                taken = true;
            } else if let Some(rest) = name.strip_prefix(&format!("{prefix}-"))
                && let Ok(n) = rest.parse::<u32>()
            {
                taken = true;
                max_suffix = max_suffix.max(n);
            }
        }
    }
    if !taken {
        return stem.with_file_name(prefix);
    }
    stem.with_file_name(format!("{prefix}-{}", max_suffix + 1))
}

struct MergePlan {
    target_preview: Value,
    sources: Vec<Value>,
    refs: Vec<String>,
    remapped_refs: Vec<String>,
    models_union: Vec<String>,
    alias_history: Vec<String>,
    same_secret: Option<bool>,
    requires_secret_choice: bool,
    warnings: Vec<String>,
    new_models: Value,
    source_ids: Vec<String>,
    secret_copy_from: Option<String>,
}

fn plan_merge(
    models: &Value,
    secret_dir: &Path,
    target_id: &str,
    source_ids_input: &[String],
    keep_alias: Option<&str>,
    keep_secret_from: Option<&str>,
) -> Result<MergePlan> {
    let target = find_interface(models, target_id).ok_or("未找到目标接口")?;
    let mut source_ids: Vec<String> = Vec::new();
    for id in source_ids_input {
        if id != target_id && !source_ids.iter().any(|x| x == id) {
            source_ids.push(id.clone());
        }
    }
    if source_ids.is_empty() {
        return Err("至少需要一个待合并接口".into());
    }
    let mut source_ifaces: Vec<&Value> = Vec::new();
    for id in &source_ids {
        let iface = find_interface(models, id).ok_or_else(|| format!("未找到待合并接口：{id}"))?;
        source_ifaces.push(iface);
    }
    let target_base = target["base_url"].as_str().unwrap_or("");
    let target_norm = normalize_base_url(target_base);
    for (id, iface) in source_ids.iter().zip(source_ifaces.iter()) {
        let norm = normalize_base_url(iface["base_url"].as_str().unwrap_or(""));
        if norm != target_norm {
            let alias = iface["alias"].as_str().unwrap_or(id);
            return Err(format!("待合并接口 {alias} 与目标接口的 base_url 不一致").into());
        }
    }
    if let Some(alias) = keep_alias
        && !valid_alias(alias)
    {
        return Err(
            "接口别名需为 2-32 位小写字母、数字、短横线或下划线，且以字母或数字开头".into(),
        );
    }
    if let Some(alias) = keep_alias {
        let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
        let merged_ids: Vec<&str> = std::iter::once(target_id)
            .chain(source_ids.iter().map(String::as_str))
            .collect();
        for iface in &interfaces {
            let id = iface["id"].as_str().unwrap_or("");
            if !merged_ids.contains(&id)
                && iface["alias"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(alias))
            {
                return Err("接口别名已存在".into());
            }
        }
    }
    if let Some(choice) = keep_secret_from
        && choice != target_id
        && !source_ids.iter().any(|x| x == choice)
    {
        return Err("keep_secret_from 必须指向目标接口或待合并接口之一".into());
    }

    let group_ids: Vec<&str> = std::iter::once(target_id)
        .chain(source_ids.iter().map(String::as_str))
        .collect();
    let mut all_have = true;
    let mut all_read = true;
    let mut first_secret: Option<String> = None;
    let mut same = true;
    for id in &group_ids {
        if !secret_exists(secret_dir, id) {
            all_have = false;
            continue;
        }
        match read_secret(secret_dir, id) {
            Ok(secret) => match &first_secret {
                Some(prev) if *prev != secret => same = false,
                Some(_) => {}
                None => first_secret = Some(secret),
            },
            Err(_) => all_read = false,
        }
    }
    let same_secret = if all_have && all_read {
        Some(same)
    } else {
        None
    };
    let requires_secret_choice = same_secret != Some(true);
    if requires_secret_choice && keep_secret_from.is_none() {
        return Err("合并接口会改变密钥：请明确选择保留哪一个密钥".into());
    }

    let target_has_secret = secret_exists(secret_dir, target_id);
    let mut warnings: Vec<String> = Vec::new();
    let mut secret_copy_from: Option<String> = None;
    if let Some(choice) = keep_secret_from
        && choice != target_id
    {
        if !secret_exists(secret_dir, choice) {
            warnings.push("所选密钥来源接口尚未保存密钥，将沿用目标接口密钥".to_string());
        } else {
            match read_secret(secret_dir, choice) {
                Ok(source_secret) => {
                    let target_secret = if target_has_secret {
                        read_secret(secret_dir, target_id).ok()
                    } else {
                        None
                    };
                    if target_secret.as_deref() != Some(source_secret.as_str()) {
                        secret_copy_from = Some(choice.to_string());
                        let alias = find_interface(models, choice)
                            .and_then(|i| i["alias"].as_str())
                            .unwrap_or(choice);
                        warnings.push(format!(
                            "将使用接口 {alias} 的密钥，目标接口原有验证记录将失效"
                        ));
                    }
                }
                Err(_) => {
                    warnings.push("所选密钥来源接口的密钥无法读取，将沿用目标接口密钥".to_string());
                }
            }
        }
    }
    let target_secret_changed = secret_copy_from.is_some();
    let stamp = now();
    let target_alias = target["alias"].as_str().unwrap_or("").to_string();
    let final_alias = keep_alias
        .map(str::to_string)
        .unwrap_or_else(|| target_alias.clone());

    let mut history: Vec<String> = target
        .get("alias_history")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    for iface in &source_ifaces {
        if let Some(alias) = iface["alias"].as_str() {
            push_unique(&mut history, alias.to_string());
        }
    }
    if final_alias != target_alias {
        push_unique(&mut history, target_alias.clone());
    }

    // 合并 models：target 原有条目与元数据保序保留，source 的新模型按 id 去重追加。
    let mut merged_models: Vec<Value> = target["models"].as_array().cloned().unwrap_or_default();
    let mut seen_models: BTreeSet<String> = merged_models
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    for iface in &source_ifaces {
        for item in iface["models"].as_array().into_iter().flatten() {
            if let Some(id) = item.get("id").and_then(Value::as_str)
                && seen_models.insert(id.to_string())
            {
                merged_models.push(item.clone());
            }
        }
    }
    let models_union: Vec<String> = merged_models
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    let mut enabled: Vec<String> = Vec::new();
    let mut seen_enabled: BTreeSet<String> = BTreeSet::new();
    for iface in std::iter::once(target).chain(source_ifaces.iter().copied()) {
        for id in interface_enabled_models(iface) {
            if seen_enabled.insert(id.clone()) {
                enabled.push(id);
            }
        }
    }

    let sources_json: Vec<Value> = source_ids
        .iter()
        .zip(source_ifaces.iter())
        .map(|(id, iface)| {
            json!({
                "id": id,
                "alias": iface["alias"].as_str().unwrap_or(""),
                "has_secret": secret_exists(secret_dir, id),
            })
        })
        .collect();

    let mut refs: Vec<String> = Vec::new();
    for id in &group_ids {
        for r in assignment_refs_detailed(models, id) {
            push_unique(&mut refs, r);
        }
    }

    let target_preview = json!({
        "id": target_id,
        "alias": final_alias,
        "base_url": target_base,
        "models": merged_models,
        "enabled_models": enabled,
    });

    let mut new_models = models.clone();
    {
        let Some(interfaces) = new_models
            .get_mut("interfaces")
            .and_then(Value::as_array_mut)
        else {
            return Err("模型配置数据损坏".into());
        };
        let old = std::mem::take(interfaces);
        let mut target_obj = target.as_object().cloned().unwrap_or_default();
        target_obj.insert("alias".to_string(), json!(final_alias));
        target_obj.insert("alias_history".to_string(), json!(history));
        target_obj.insert("models".to_string(), Value::Array(merged_models));
        target_obj.insert("enabled_models".to_string(), json!(enabled));
        target_obj.insert("updated_ms".to_string(), json!(stamp));
        if target_secret_changed {
            target_obj.insert("cred_updated_ms".to_string(), json!(stamp));
        }
        target_obj.insert(
            "has_secret".to_string(),
            json!(if target_secret_changed {
                true
            } else {
                target_has_secret
            }),
        );
        let mut kept: Vec<Value> = Vec::with_capacity(old.len());
        for iface in old {
            let id = iface["id"].as_str().unwrap_or("");
            if id == target_id {
                kept.push(Value::Object(target_obj.clone()));
            } else if !source_ids.iter().any(|s| s == id) {
                kept.push(iface);
            }
        }
        *interfaces = kept;
    }
    if let Some(checks) = new_models.get_mut("checks").and_then(Value::as_object_mut) {
        for id in &source_ids {
            checks.remove(id);
        }
        if target_secret_changed {
            checks.remove(target_id);
        }
    }
    let remapped_refs = remap_references(&mut new_models, &source_ids, target_id);

    Ok(MergePlan {
        target_preview,
        sources: sources_json,
        refs,
        remapped_refs,
        models_union,
        alias_history: history,
        same_secret,
        requires_secret_choice,
        warnings,
        new_models,
        source_ids,
        secret_copy_from,
    })
}

fn models_merge_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "合并参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("合并参数必须是 JSON 对象".into());
    };
    let parse_bool = |key: &str, default: bool| -> Result<bool> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => Err(format!("{key} 字段格式错误").into()),
        }
    };
    let apply_requested = parse_bool("apply", false)?;
    let dry_run = parse_bool("dry_run", true)?;
    let target_id = match obj.get("target_id") {
        Some(Value::String(text)) => text.trim().to_string(),
        _ => return Err("target_id 字段格式错误".into()),
    };
    if !clean_id(&target_id) {
        return Err("接口编号无效".into());
    }
    let Some(arr) = obj.get("source_ids").and_then(Value::as_array) else {
        return Err("source_ids 必须是接口编号数组".into());
    };
    if arr.is_empty() {
        return Err("source_ids 不能为空".into());
    }
    let mut source_ids: Vec<String> = Vec::new();
    for item in arr {
        let Some(text) = item.as_str() else {
            return Err("source_ids 数组元素必须是字符串".into());
        };
        let id = text.trim();
        if !clean_id(id) {
            return Err("接口编号无效".into());
        }
        if !source_ids.iter().any(|x| x == id) {
            source_ids.push(id.to_string());
        }
    }
    let keep_alias = match obj.get("keep_alias") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err("keep_alias 字段格式错误".into()),
    };
    let keep_secret_from = match obj.get("keep_secret_from") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err("keep_secret_from 字段格式错误".into()),
    };
    let models = read_models(layout);
    let plan = plan_merge(
        &models,
        secret_dir,
        &target_id,
        &source_ids,
        keep_alias.as_deref(),
        keep_secret_from.as_deref(),
    )?;
    let mut warnings = plan.warnings.clone();
    let execute = !dry_run;
    if apply_requested && dry_run {
        warnings.push(
            "apply 已设为 true，但 dry_run 仍为 true：仅返回预演，未写入任何文件".to_string(),
        );
    }
    if !execute {
        return Ok(json!({
            "ok": true,
            "dry_run": true,
            "target": plan.target_preview,
            "sources": plan.sources,
            "refs": plan.refs,
            "remapped_refs": plan.remapped_refs,
            "models_union": plan.models_union,
            "alias_history": plan.alias_history,
            "same_secret": plan.same_secret,
            "requires_secret_choice": plan.requires_secret_choice,
            "backup": Value::Null,
            "warnings": warnings,
        }));
    }

    let backup = models_backup_path(layout, now());
    let original =
        fs::read(models_path(layout)).map_err(|e| format!("无法读取模型配置以创建备份：{e}"))?;
    fs::write(&backup, &original).map_err(|e| format!("无法写入备份 {}：{e}", plain(&backup)))?;
    if let Some(src) = &plan.secret_copy_from {
        let secret =
            read_secret(secret_dir, src).map_err(|e| format!("无法读取待保留的密钥：{e}"))?;
        write_secret(secret_dir, &target_id, &secret)?;
    }
    let mut new_models = plan.new_models.clone();
    write_models(layout, &new_models)?;
    for id in &plan.source_ids {
        if let Err(e) = remove_secret(secret_dir, id) {
            warnings.push(format!("接口 {id} 的密钥文件无法删除：{e}"));
        }
    }

    let mut apply_value = Value::Null;
    let mut apply_applied = false;
    if apply_requested {
        let assignments = resolve_assignments(&new_models);
        match apply_bindings(layout, secret_dir, &mut new_models, &assignments) {
            Ok(outcome) => {
                apply_value = outcome.results;
                apply_applied = true;
                for w in outcome.warnings {
                    warnings.push(w);
                }
                write_models(layout, &new_models)?;
            }
            Err(e) => {
                let message = e.to_string();
                warnings.push(format!("合并已落盘，但同步绑定失败：{message}"));
                apply_value = json!({"ok": false, "error": message});
                apply_applied = false;
            }
        }
    }
    let final_target = find_interface(&new_models, &target_id)
        .cloned()
        .unwrap_or_else(|| plan.target_preview.clone());
    let target_out = json!({
        "id": target_id,
        "alias": final_target["alias"].as_str().unwrap_or(""),
        "base_url": final_target["base_url"].as_str().unwrap_or(""),
        "models": final_target["models"].clone(),
        "enabled_models": final_target["enabled_models"].clone(),
    });
    let mut out = Map::new();
    out.insert("ok".to_string(), json!(true));
    out.insert("dry_run".to_string(), json!(false));
    out.insert("target".to_string(), target_out);
    out.insert("removed_ids".to_string(), json!(plan.source_ids));
    out.insert("remapped".to_string(), json!(plan.remapped_refs));
    out.insert("models_union".to_string(), json!(plan.models_union));
    out.insert("backup".to_string(), json!(plain(&backup)));
    out.insert("alias_history".to_string(), json!(plan.alias_history));
    if apply_requested {
        out.insert("apply".to_string(), apply_value);
        out.insert("apply_applied".to_string(), json!(apply_applied));
    }
    out.insert("warnings".to_string(), json!(warnings));
    Ok(Value::Object(out))
}

/// 最小能力探测（仅 OpenAI Chat 兼容协议）：发一次带最小工具定义的请求，再发一次带
/// `reasoning_effort` 的极短对话，判断工具调用与思考参数接受情况。请求不含题目、日志或工作区内容；
/// 失败不阻塞连接测试，未知就返回 None/unknown，不伪造能力。
struct ProbeOutcome {
    tools_ok: Option<bool>,
    reasoning_effort: Option<&'static str>,
    usages: Vec<Value>,
}

/// 探测同时回收每次 2xx 响应中的 usage，供官方 API 自动计费入账（不额外发请求）。
fn probe_model_capabilities_capture(
    base_url: &str,
    protocol: &str,
    headers: &[(&str, &str)],
    model: &str,
    timeout_ms: u32,
) -> ProbeOutcome {
    if protocol != "openai-chat" || model.trim().is_empty() {
        return ProbeOutcome {
            tools_ok: None,
            reasoning_effort: None,
            usages: Vec::new(),
        };
    }
    let mut usages: Vec<Value> = Vec::new();
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let tools_body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Call the ccb_ping tool with value ping. Do not reply with text."}],
        "tools": [{
            "type": "function",
            "function": {
                "name": "ccb_ping",
                "description": "Return pong when called with a value.",
                "parameters": {
                    "type": "object",
                    "properties": {"value": {"type": "string"}},
                    "required": ["value"]
                }
            }
        }],
        "tool_choice": "auto",
        "max_tokens": 64,
        "stream": false
    });
    let tools_ok = match serde_json::to_vec(&tools_body) {
        Ok(bytes) => {
            match ccb_win_platform::http("POST", &url, headers, Some(bytes.as_slice()), timeout_ms)
            {
                Ok(reply) if (200..=299).contains(&reply.status) => {
                    let value: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
                    if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
                        usages.push(usage.clone());
                    }
                    let has_calls = value["choices"][0]["message"]["tool_calls"]
                        .as_array()
                        .is_some_and(|calls| !calls.is_empty());
                    let finish_tool = value["choices"][0]["finish_reason"]
                        .as_str()
                        .is_some_and(|reason| reason == "tool_calls");
                    Some(has_calls || finish_tool)
                }
                Ok(reply) if matches!(reply.status, 400 | 404 | 405 | 422 | 501) => Some(false),
                _ => None,
            }
        }
        Err(_) => None,
    };
    let reasoning_body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Reply with one word: pong"}],
        "max_tokens": 16,
        "stream": false,
        "reasoning_effort": "low"
    });
    let reasoning_effort = match serde_json::to_vec(&reasoning_body) {
        Ok(bytes) => {
            match ccb_win_platform::http("POST", &url, headers, Some(bytes.as_slice()), timeout_ms)
            {
                Ok(reply) if (200..=299).contains(&reply.status) => {
                    let value: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
                    if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
                        usages.push(usage.clone());
                    }
                    let reasoning_text = value["choices"][0]["message"]["reasoning_content"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty())
                        || value["choices"][0]["message"]["reasoning"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty())
                        || value["usage"]["completion_tokens_details"]["reasoning_tokens"]
                            .as_u64()
                            .is_some_and(|n| n > 0);
                    Some(if reasoning_text {
                        "accepted"
                    } else {
                        "ignored"
                    })
                }
                Ok(reply) if (400..=499).contains(&reply.status) => {
                    let lower = String::from_utf8_lossy(&reply.body).to_ascii_lowercase();
                    if [
                        "reasoning",
                        "thinking",
                        "unsupported",
                        "unknown field",
                        "invalid",
                    ]
                    .iter()
                    .any(|needle| lower.contains(needle))
                    {
                        Some("rejected")
                    } else {
                        Some("unknown")
                    }
                }
                _ => Some("unknown"),
            }
        }
        Err(_) => Some("unknown"),
    };
    ProbeOutcome {
        tools_ok,
        reasoning_effort,
        usages,
    }
}

fn models_check_draft_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    models_check_draft_with(layout, secret_dir, raw, None)
}

/// `billing_base_override` 仅供单元测试指向 mock HTTP 的同时模拟官方 host 计费；生产传 None。
fn models_check_draft_with(
    layout: &Layout,
    secret_dir: &Path,
    raw: &str,
    billing_base_override: Option<&str>,
) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "草稿测试参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("草稿测试参数必须是 JSON 对象".into());
    };
    let probe = obj.get("probe").and_then(Value::as_bool).unwrap_or(false);
    let opt_field = |key: &str| -> Result<Option<String>> {
        match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("{key} 字段格式错误").into()),
        }
    };
    let interface_id = match opt_field("interface_id")? {
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if !clean_id(trimmed) {
                return Err("接口编号无效".into());
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };
    let models = read_models(layout);
    let stored_iface: Option<Value> = match &interface_id {
        Some(id) => Some(find_interface(&models, id).cloned().ok_or("未找到接口")?),
        None => None,
    };
    let base_url = opt_field("base_url")?.ok_or("缺少 base_url")?;
    let base_url = base_url.trim();
    valid_base_url(base_url)?;
    let base = base_url.trim_end_matches('/');
    let billing_base = billing_base_override.unwrap_or(base);
    let protocol = match opt_field("protocol")? {
        Some(raw_protocol) => {
            let trimmed = raw_protocol.trim();
            if trimmed.is_empty() {
                "unknown".to_string()
            } else if !PROTOCOLS.contains(&trimmed) {
                return Err("不支持的协议".into());
            } else {
                trimmed.to_string()
            }
        }
        None => stored_iface
            .as_ref()
            .and_then(|i| i.get("protocol"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
            .to_string(),
    };
    let stored_vendor = stored_iface
        .as_ref()
        .and_then(|i| i.get("vendor"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let vendor = match opt_field("vendor")? {
        Some(raw_vendor) => {
            let trimmed = raw_vendor.trim();
            if trimmed.is_empty() {
                stored_vendor
            } else if !VENDORS.contains(&trimmed) {
                return Err("不支持的服务商".into());
            } else {
                trimmed.to_string()
            }
        }
        None => stored_vendor,
    };
    let alias = opt_field("alias")?.unwrap_or_default();
    let model = match opt_field("model")? {
        Some(raw_model) => {
            let trimmed = raw_model.trim();
            if trimmed.is_empty() {
                None
            } else if !valid_model_token(trimmed, true) {
                return Err("model 字段无效".into());
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };
    let provided_key = match opt_field("api_key")? {
        Some(key) => {
            if key.is_empty() {
                None
            } else if key.chars().count() > MAX_SECRET {
                return Err("密钥过长（最多 4096 字符）".into());
            } else if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err("密钥不能包含空白或控制字符".into());
            } else {
                Some(key)
            }
        }
        None => None,
    };
    // 安全：编辑已有接口时，只有接口地址未变才允许复用已保存密钥；
    // 否则可能把本机保存的密钥发送到用户刚改的新地址。
    if provided_key.is_none()
        && let Some(stored) = stored_iface.as_ref()
    {
        let stored_url = stored["base_url"]
            .as_str()
            .map(normalize_base_url)
            .unwrap_or_default();
        if !stored_url.is_empty() && stored_url != normalize_base_url(base_url) {
            return Err(
                "接口地址已修改：请重新填写 API Key 后再测试（不会把已保存密钥发送到新地址）"
                    .into(),
            );
        }
    }
    let secret = match provided_key {
        Some(key) => key,
        None => match &interface_id {
            Some(id) => {
                let alias = stored_iface
                    .as_ref()
                    .and_then(|i| i["alias"].as_str())
                    .unwrap_or(id)
                    .to_string();
                if !secret_exists(secret_dir, id) {
                    return Err(format!("接口 {alias} 尚未保存密钥").into());
                }
                read_secret(secret_dir, id)
                    .map_err(|e| format!("接口 {alias} 的密钥无法读取：{e}"))?
            }
            None => return Err("请填写 api_key 或选择已保存密钥的接口".into()),
        },
    };
    let mut owned_headers: Vec<(String, String)> = Vec::new();
    match vendor.as_str() {
        "anthropic" => {
            owned_headers.push(("x-api-key".to_string(), secret.clone()));
            owned_headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
        }
        "google" => owned_headers.push(("x-goog-api-key".to_string(), secret.clone())),
        _ => owned_headers.push(("Authorization".to_string(), format!("Bearer {secret}"))),
    }
    let get_headers: Vec<(&str, &str)> = owned_headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut post_owned = owned_headers.clone();
    post_owned.push(("Content-Type".to_string(), "application/json".to_string()));
    let post_headers: Vec<(&str, &str)> = post_owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();

    let started = std::time::Instant::now();
    let list_url = format!("{base}/models");
    let list_reply = ccb_win_platform::http("GET", &list_url, &get_headers, None, CHECK_TIMEOUT_MS);
    let mut listed_models: Vec<Value> = Vec::new();
    let mut http_status: Option<u16> = None;
    let mut models_found: Option<u64> = None;
    let (list_ok, list_class, list_detail, list_desc, fallback_eligible): (
        bool,
        &'static str,
        String,
        String,
        bool,
    ) = match list_reply {
        Ok(reply) => {
            http_status = Some(reply.status);
            if (200..=299).contains(&reply.status) {
                listed_models = parse_models_list(&reply.body);
                redact_model_items(&mut listed_models, &secret);
                match parse_models_count(&reply.body) {
                    Some(count) if count > 0 && !listed_models.is_empty() => {
                        models_found = Some(count);
                        (
                            true,
                            "ok",
                            detail_with_body(&format!("返回 {count} 个模型"), &reply.body, &secret),
                            format!("HTTP {} 返回 {count} 个模型", reply.status),
                            false,
                        )
                    }
                    Some(count) => {
                        models_found = Some(count);
                        (
                            false,
                            "not_supported",
                            detail_with_body(
                                &format!("HTTP {} 模型列表为空", reply.status),
                                &reply.body,
                                &secret,
                            ),
                            format!("HTTP {} 空列表", reply.status),
                            true,
                        )
                    }
                    None => (
                        false,
                        "bad_response",
                        detail_with_body(
                            &format!("HTTP {} 响应不是预期的模型列表 JSON", reply.status),
                            &reply.body,
                            &secret,
                        ),
                        format!("HTTP {} 响应异常", reply.status),
                        true,
                    ),
                }
            } else {
                let class = classify_http_status(reply.status, &reply.body);
                let prefix = format!("HTTP {}（{}）", reply.status, check_class_label(class));
                let detail = detail_with_body(&prefix, &reply.body, &secret);
                let eligible = matches!(reply.status, 400 | 404 | 405);
                (false, class, detail, prefix, eligible)
            }
        }
        Err(err) => {
            let class = if is_timeout_error(&err) {
                "timeout"
            } else {
                "network"
            };
            let prefix = if class == "timeout" {
                "请求超时"
            } else {
                "网络请求失败"
            };
            let detail = finalize_detail(&format!("{prefix}：{err}"), &secret);
            (false, class, detail, prefix.to_string(), false)
        }
    };
    if list_ok {
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let probe_model = if probe {
            model.clone().or_else(|| {
                listed_models
                    .first()
                    .and_then(|m| m.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        } else {
            None
        };
        let (tools_ok, reasoning_effort) = match probe_model.as_deref() {
            Some(m) => {
                let outcome = probe_model_capabilities_capture(
                    base,
                    &protocol,
                    &post_headers,
                    m,
                    CHECK_TIMEOUT_MS,
                );
                record_probe_usages(
                    layout,
                    billing_base,
                    interface_id.as_deref().unwrap_or(""),
                    &alias,
                    m,
                    &outcome.usages,
                );
                (outcome.tools_ok, outcome.reasoning_effort)
            }
            None => (None, None),
        };
        let probe_checked_ms = if probe_model.is_some() {
            json!(now())
        } else {
            Value::Null
        };
        return Ok(json!({
            "ok": true,
            "class": "ok",
            "label": check_class_label("ok"),
            "list_ok": true,
            "chat_ok": false,
            "models_found": models_found,
            "models": listed_models,
            "http_status": http_status,
            "chat_status": Value::Null,
            "latency_ms": latency_ms,
            "detail": list_detail,
            "note": "模型列表可用",
            "tools_ok": tools_ok,
            "reasoning_effort": reasoning_effort,
            "probe_model": probe_model,
            "probe_checked_ms": probe_checked_ms,
        }));
    }

    let can_chat = fallback_eligible
        && model.is_some()
        && matches!(protocol.as_str(), "openai-chat" | "responses");
    let mut chat_ok = false;
    let mut chat_status: Option<u16> = None;
    let mut chat_class: Option<&'static str> = None;
    let mut chat_detail = String::new();
    if can_chat {
        let model_name = model.as_deref().unwrap_or("");
        let (chat_url, chat_body) = if protocol == "responses" {
            (
                format!("{base}/responses"),
                json!({
                    "model": model_name,
                    "input": "ping",
                    "max_output_tokens": 8,
                    "stream": false,
                }),
            )
        } else {
            (
                format!("{base}/chat/completions"),
                json!({
                    "model": model_name,
                    "messages": [{"role": "user", "content": "ping"}],
                    "max_tokens": 8,
                    "stream": false,
                }),
            )
        };
        let bytes = serde_json::to_vec(&chat_body)?;
        let reply = ccb_win_platform::http(
            "POST",
            &chat_url,
            &post_headers,
            Some(bytes.as_slice()),
            CHECK_TIMEOUT_MS,
        );
        match reply {
            Ok(reply) => {
                chat_status = Some(reply.status);
                if (200..=299).contains(&reply.status) {
                    chat_ok = true;
                    if let Ok(parsed) = serde_json::from_slice::<Value>(&reply.body)
                        && let Some(usage) = parsed.get("usage")
                    {
                        record_auto_usage(
                            layout,
                            billing_base,
                            interface_id.as_deref().unwrap_or(""),
                            &alias,
                            model_name,
                            usage,
                        );
                    }
                } else {
                    let class = classify_http_status(reply.status, &reply.body);
                    chat_class = Some(class);
                    let prefix = format!(
                        "模型列表不可用（{list_desc}）；对话测试失败：HTTP {}（{}）",
                        reply.status,
                        check_class_label(class)
                    );
                    chat_detail = detail_with_body(&prefix, &reply.body, &secret);
                }
            }
            Err(err) => {
                let class = if is_timeout_error(&err) {
                    "timeout"
                } else {
                    "network"
                };
                chat_class = Some(class);
                let prefix = if class == "timeout" {
                    "对话测试超时"
                } else {
                    "对话测试网络请求失败"
                };
                chat_detail = finalize_detail(
                    &format!("模型列表不可用（{list_desc}）；{prefix}：{err}"),
                    &secret,
                );
            }
        }
    }
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if chat_ok {
        let status_text = chat_status
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-".to_string());
        let detail = finalize_detail(
            &format!("模型列表不可用，对话可用（{list_desc}，HTTP {status_text}）"),
            &secret,
        );
        let probe_model = if probe { model.clone() } else { None };
        let (tools_ok, reasoning_effort) = match probe_model.as_deref() {
            Some(m) => {
                let outcome = probe_model_capabilities_capture(
                    base,
                    &protocol,
                    &post_headers,
                    m,
                    CHECK_TIMEOUT_MS,
                );
                record_probe_usages(
                    layout,
                    billing_base,
                    interface_id.as_deref().unwrap_or(""),
                    &alias,
                    m,
                    &outcome.usages,
                );
                (outcome.tools_ok, outcome.reasoning_effort)
            }
            None => (None, None),
        };
        let probe_checked_ms = if probe_model.is_some() {
            json!(now())
        } else {
            Value::Null
        };
        return Ok(json!({
            "ok": true,
            "class": "ok",
            "label": check_class_label("ok"),
            "list_ok": false,
            "chat_ok": true,
            "models_found": models_found,
            "models": listed_models,
            "http_status": http_status,
            "chat_status": chat_status,
            "latency_ms": latency_ms,
            "detail": detail,
            "note": "模型列表不可用，对话可用",
            "tools_ok": tools_ok,
            "reasoning_effort": reasoning_effort,
            "probe_model": probe_model,
            "probe_checked_ms": probe_checked_ms,
        }));
    }
    let (class, detail, note) = if let Some(class) = chat_class {
        (
            class,
            chat_detail,
            "模型列表不可用，对话测试失败".to_string(),
        )
    } else if !fallback_eligible {
        (list_class, list_detail, "模型列表接口测试失败".to_string())
    } else if model.is_none() {
        (
            list_class,
            list_detail,
            "模型列表不可用；未提供 model，无法进行对话测试".to_string(),
        )
    } else {
        (
            list_class,
            list_detail,
            format!("模型列表不可用；协议 {protocol} 不支持对话回退测试"),
        )
    };
    Ok(json!({
        "ok": false,
        "class": class,
        "label": check_class_label(class),
        "list_ok": false,
        "chat_ok": false,
        "models_found": models_found,
        "models": listed_models,
        "http_status": http_status,
        "chat_status": chat_status,
        "latency_ms": latency_ms,
        "detail": detail,
        "note": note,
    }))
}

// ---------------------------------------------------------------------------
// 能力批量探测 models-probe-batch（V-P1-17：只补测未测/过期项，需显式 confirm，可选字段回填）
// ---------------------------------------------------------------------------

fn model_cap_needs_probe(model: &Value, cred_updated_ms: u64) -> bool {
    let tools_ok = model.get("tools_ok").and_then(Value::as_bool);
    let checked_ms = model.get("cap_checked_ms").and_then(Value::as_u64);
    match (tools_ok, checked_ms) {
        (Some(_), Some(at)) => at < cred_updated_ms,
        _ => true,
    }
}

fn probe_plan_model(iface: &Value, cred_updated_ms: u64) -> Option<(String, &'static str)> {
    let models = iface.get("models").and_then(Value::as_array)?;
    for model_id in interface_enabled_models(iface) {
        let Some(model) = models.iter().find(|m| {
            m.get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|id| id == model_id.as_str())
        }) else {
            continue;
        };
        let id = model_id.as_str();
        if id.is_empty() || !valid_model_token(id, true) {
            continue;
        }
        if !model_cap_needs_probe(model, cred_updated_ms) {
            continue;
        }
        let checked = model.get("cap_checked_ms").and_then(Value::as_u64);
        let has_tools = model.get("tools_ok").and_then(Value::as_bool).is_some();
        let reason = if checked.is_some_and(|at| at < cred_updated_ms) {
            "凭证或地址已更新，旧探测已过期"
        } else if has_tools && checked.is_none() {
            "缺少能力检测时间"
        } else {
            "尚未探测工具能力"
        };
        return Some((id.to_string(), reason));
    }
    None
}

struct ProbePlan {
    candidates: Vec<Value>,
    skipped: Vec<Value>,
}

fn build_probe_plan(models: &Value, secret_dir: &Path) -> ProbePlan {
    let interfaces = models["interfaces"].as_array().cloned().unwrap_or_default();
    let mut candidates: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for iface in &interfaces {
        let id = iface["id"].as_str().unwrap_or("").trim().to_string();
        if !clean_id(&id) {
            continue;
        }
        let alias = iface["alias"].as_str().unwrap_or("").trim().to_string();
        let vendor = iface["vendor"].as_str().unwrap_or("").trim().to_string();
        let protocol = iface["protocol"]
            .as_str()
            .unwrap_or("unknown")
            .trim()
            .to_string();
        let enabled = iface
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let cred_updated_ms = iface_cred_updated_ms(iface);
        let has_models = iface
            .get("models")
            .and_then(Value::as_array)
            .is_some_and(|list| !list.is_empty());
        if !has_models {
            skipped.push(json!({"interface_id": id, "alias": alias, "reason": "未录入模型"}));
            continue;
        }
        let Some((model, reason)) = probe_plan_model(iface, cred_updated_ms) else {
            skipped.push(json!({"interface_id": id, "alias": alias, "reason": "已探测，无需重复"}));
            continue;
        };
        if !enabled {
            skipped.push(json!({"interface_id": id, "alias": alias, "reason": "接口已停用，跳过"}));
            continue;
        }
        if protocol != "openai-chat" {
            skipped.push(json!({"interface_id": id, "alias": alias, "reason": "协议不支持能力探测（仅 OpenAI Chat）"}));
            continue;
        }
        if !secret_exists(secret_dir, &id) {
            skipped.push(
                json!({"interface_id": id, "alias": alias, "reason": "尚未保存密钥，无法探测"}),
            );
            continue;
        }
        candidates.push(json!({
            "interface_id": id,
            "alias": alias,
            "model": model,
            "vendor": vendor,
            "protocol": protocol,
            "reason": reason,
        }));
    }
    ProbePlan {
        candidates,
        skipped,
    }
}

fn probe_auth_headers(vendor: &str, secret: &str) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    match vendor {
        "anthropic" => {
            headers.push(("x-api-key".to_string(), secret.to_string()));
            headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
        }
        "google" => headers.push(("x-goog-api-key".to_string(), secret.to_string())),
        _ => headers.push(("Authorization".to_string(), format!("Bearer {secret}"))),
    }
    headers.push(("Content-Type".to_string(), "application/json".to_string()));
    headers
}

fn models_probe_batch_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "能力探测参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("能力探测参数必须是 JSON 对象".into());
    };
    let confirm = match obj.get("confirm") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("confirm 字段格式错误".into()),
    };
    models_probe_batch_core(layout, secret_dir, confirm, CHECK_TIMEOUT_MS)
}

fn models_probe_batch_core(
    layout: &Layout,
    secret_dir: &Path,
    confirm: bool,
    timeout_ms: u32,
) -> Result<Value> {
    models_probe_batch_core_with(layout, secret_dir, confirm, timeout_ms, None)
}

/// `billing_base_override` 仅供单元测试指向 mock HTTP 的同时模拟官方 host 计费；生产传 None。
fn models_probe_batch_core_with(
    layout: &Layout,
    secret_dir: &Path,
    confirm: bool,
    timeout_ms: u32,
    billing_base_override: Option<&str>,
) -> Result<Value> {
    let mut models = read_models(layout);
    let plan = build_probe_plan(&models, secret_dir);
    let total = plan.candidates.len();
    let allowed = total.min(PROBE_BATCH_LIMIT);
    if !confirm {
        return Ok(json!({
            "ok": true,
            "dry_run": true,
            "authorized": false,
            "confirm_required": true,
            "candidates": plan.candidates,
            "skipped": plan.skipped,
            "count": total,
            "limit": PROBE_BATCH_LIMIT,
            "remaining": total.saturating_sub(allowed),
            "notice": "尚未发送任何请求。确认后将对候选接口各发送一次最小能力探测（工具调用 + 思考参数，约 2 次极短请求，可能产生少量 token 费用）；不会发送题目、日志或工作区内容。",
        }));
    }
    if allowed == 0 {
        return Ok(json!({
            "ok": true,
            "dry_run": false,
            "authorized": true,
            "results": [],
            "skipped": plan.skipped,
            "count": 0,
            "limit": PROBE_BATCH_LIMIT,
            "succeeded": 0,
            "failed": 0,
            "updated": 0,
            "remaining": 0,
            "checked_ms": now(),
            "notice": "没有需要探测的接口，未发送任何请求。",
        }));
    }
    let mut results: Vec<Value> = Vec::new();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    for candidate in plan.candidates.iter().take(allowed) {
        let id = candidate["interface_id"].as_str().unwrap_or("");
        let alias = candidate["alias"].as_str().unwrap_or("");
        let model = candidate["model"].as_str().unwrap_or("");
        let vendor = candidate["vendor"].as_str().unwrap_or("");
        let base_url = find_interface(&models, id)
            .and_then(|iface| iface["base_url"].as_str())
            .unwrap_or("")
            .trim()
            .trim_end_matches('/')
            .to_string();
        let secret: std::result::Result<String, String> = if secret_exists(secret_dir, id) {
            read_secret(secret_dir, id).map_err(|e| e.to_string())
        } else {
            Err("尚未保存密钥".to_string())
        };
        let secret = match secret {
            Ok(secret) if !secret.trim().is_empty() => secret,
            Ok(_) => {
                failed += 1;
                results.push(json!({
                    "interface_id": id,
                    "alias": alias,
                    "model": model,
                    "ok": false,
                    "status": "failed",
                    "tools_ok": Value::Null,
                    "reasoning_effort": Value::Null,
                    "cap_checked_ms": Value::Null,
                    "detail": "接口密钥为空，未探测，未写入能力字段。",
                }));
                continue;
            }
            Err(err) => {
                failed += 1;
                results.push(json!({
                    "interface_id": id,
                    "alias": alias,
                    "model": model,
                    "ok": false,
                    "status": "failed",
                    "tools_ok": Value::Null,
                    "reasoning_effort": Value::Null,
                    "cap_checked_ms": Value::Null,
                    "detail": format!("接口「{alias}」的密钥无法读取（{}），未探测，未写入能力字段。", truncate_chars(&err, 80)),
                }));
                continue;
            }
        };
        let headers_owned = probe_auth_headers(vendor, &secret);
        let headers: Vec<(&str, &str)> = headers_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        // usage 入账：测试可注入官方 host 覆盖；生产使用接口真实 base_url（非官方中转自动忽略）。
        let outcome =
            probe_model_capabilities_capture(&base_url, "openai-chat", &headers, model, timeout_ms);
        let (tools_ok, reasoning_effort) = (outcome.tools_ok, outcome.reasoning_effort);
        record_probe_usages(
            layout,
            billing_base_override.unwrap_or(&base_url),
            id,
            alias,
            model,
            &outcome.usages,
        );
        match tools_ok {
            Some(flag) => {
                let stamp = now();
                if let Some(iface) = models["interfaces"]
                    .as_array_mut()
                    .and_then(|list| list.iter_mut().find(|i| i["id"].as_str() == Some(id)))
                    && let Some(entries) = iface.get_mut("models").and_then(Value::as_array_mut)
                    && let Some(entry) =
                        entries.iter_mut().find(|m| m["id"].as_str() == Some(model))
                    && let Some(map) = entry.as_object_mut()
                {
                    map.insert("tools_ok".to_string(), json!(flag));
                    map.insert("cap_checked_ms".to_string(), json!(stamp));
                    match reasoning_effort {
                        Some(value) => {
                            map.insert("reasoning_effort".to_string(), json!(value));
                        }
                        None => {
                            map.remove("reasoning_effort");
                        }
                    }
                }
                // 每个成功项立即落盘：后续项失败不回滚已成功结果。
                write_models(layout, &models)?;
                succeeded += 1;
                let detail = if flag {
                    "工具调用已验证"
                } else {
                    "不支持工具调用（服务拒绝带 tools 的请求）"
                };
                results.push(json!({
                    "interface_id": id,
                    "alias": alias,
                    "model": model,
                    "ok": true,
                    "status": "ok",
                    "tools_ok": flag,
                    "reasoning_effort": reasoning_effort,
                    "cap_checked_ms": stamp,
                    "detail": detail,
                }));
            }
            None => {
                failed += 1;
                results.push(json!({
                    "interface_id": id,
                    "alias": alias,
                    "model": model,
                    "ok": false,
                    "status": "failed",
                    "tools_ok": Value::Null,
                    "reasoning_effort": Value::Null,
                    "cap_checked_ms": Value::Null,
                    "detail": "未获得有效响应（网络错误、超时或 HTTP 错误），未写入能力字段；可稍后重试。",
                }));
            }
        }
    }
    let processed = results.len();
    Ok(json!({
        "ok": true,
        "dry_run": false,
        "authorized": true,
        "results": results,
        "skipped": plan.skipped,
        "count": processed,
        "limit": PROBE_BATCH_LIMIT,
        "succeeded": succeeded,
        "failed": failed,
        "updated": succeeded,
        "remaining": total.saturating_sub(processed),
        "checked_ms": now(),
        "notice": format!("能力探测完成：成功 {succeeded}，失败 {failed}。"),
    }))
}

// ---------------------------------------------------------------------------
// 中控台 AI 调度建议 console-ai
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum ConsoleApi {
    OpenAiChat,
    Responses,
    AnthropicMessages,
    Google,
}

/// 以接口协议为准；`native`（或未知协议）按 vendor 归一到最接近的调用方式。
fn console_api_kind(iface: &Value) -> ConsoleApi {
    let protocol = iface.get("protocol").and_then(Value::as_str).unwrap_or("");
    let vendor = iface.get("vendor").and_then(Value::as_str).unwrap_or("");
    match protocol {
        "responses" => ConsoleApi::Responses,
        "anthropic-messages" => ConsoleApi::AnthropicMessages,
        "google" => ConsoleApi::Google,
        "openai-chat" | "custom" | "unknown" => ConsoleApi::OpenAiChat,
        _ => match vendor {
            "anthropic" => ConsoleApi::AnthropicMessages,
            "google" => ConsoleApi::Google,
            _ => ConsoleApi::OpenAiChat,
        },
    }
}

/// 模型名仅编码必要字符：保留 `/` 原样拼接，其余非 unreserved 字节做百分比编码。
fn encode_model_path(model: &str) -> String {
    let mut out = String::with_capacity(model.len());
    for &byte in model.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn console_endpoint(base_url: &str, api: ConsoleApi, model: &str) -> String {
    let base = base_url.trim_end_matches('/');
    match api {
        ConsoleApi::OpenAiChat => format!("{base}/chat/completions"),
        ConsoleApi::Responses => format!("{base}/responses"),
        ConsoleApi::AnthropicMessages => format!("{base}/messages"),
        ConsoleApi::Google => format!("{base}/models/{}:generateContent", encode_model_path(model)),
    }
}

fn join_content_text(items: &[Value]) -> String {
    items
        .iter()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

fn openai_content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| part.as_str())
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn responses_text(value: &Value) -> String {
    let mut out = String::new();
    if let Some(output) = value.get("output").and_then(Value::as_array) {
        for item in output {
            if let Some(content) = item.get("content").and_then(Value::as_array) {
                out.push_str(&join_content_text(content));
            }
        }
    }
    if out.trim().is_empty()
        && let Some(text) = value.get("output_text").and_then(Value::as_str)
    {
        out = text.to_string();
    }
    out
}

fn console_reply_text(api: ConsoleApi, value: &Value) -> String {
    match api {
        ConsoleApi::OpenAiChat => value
            .pointer("/choices/0/message/content")
            .map(openai_content_text)
            .unwrap_or_default(),
        ConsoleApi::Responses => responses_text(value),
        ConsoleApi::AnthropicMessages => value
            .get("content")
            .and_then(Value::as_array)
            .map(|items| join_content_text(items))
            .unwrap_or_default(),
        ConsoleApi::Google => value
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .map(|items| join_content_text(items))
            .unwrap_or_default(),
    }
}

fn console_ai_http_error(status: u16, body: &[u8], secret: &str) -> String {
    let base = match status {
        401 => "模型认证失败（HTTP 401），请检查 API Key".to_string(),
        403 => "模型拒绝访问（HTTP 403），请检查 API Key 权限".to_string(),
        402 => "模型账户额度不足（HTTP 402）".to_string(),
        404 => "模型接口不存在（HTTP 404），请检查接口地址与协议".to_string(),
        429 => "模型请求被限流（HTTP 429），请稍后重试".to_string(),
        500..=599 => format!("模型服务端错误（HTTP {status}），请稍后重试"),
        _ => format!("模型请求失败（HTTP {status}）"),
    };
    detail_with_body(&base, body, secret)
}

fn console_ai_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    console_ai_at_with_billing_base(layout, secret_dir, raw, None)
}

/// `billing_base_override` 仅供单元测试指向 mock HTTP 的同时模拟官方 host 计费；生产传 None。
fn console_ai_at_with_billing_base(
    layout: &Layout,
    secret_dir: &Path,
    raw: &str,
    billing_base_override: Option<&str>,
) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "console-ai 参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("console-ai 参数必须是 JSON 对象".into());
    };
    let question = match obj.get("question") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_string(),
        Some(_) => return Err("question 字段格式错误".into()),
    };
    if question.chars().count() > CONSOLE_AI_MAX_QUESTION_CHARS {
        return Err("问题过长（最多 2000 字）".into());
    }
    let context = match obj.get("context") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return Err("context 必须是 JSON 对象".into()),
    };
    let context_text = serde_json::to_string(&context)?;
    if context_text.len() > CONSOLE_AI_MAX_CONTEXT_BYTES {
        return Err("赛况摘要过大（最多 32KB）".into());
    }
    let system = match obj.get("system") {
        None | Some(Value::Null) => CONSOLE_SYSTEM_PROMPT.to_string(),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                CONSOLE_SYSTEM_PROMPT.to_string()
            } else if trimmed.chars().count() > CONSOLE_AI_MAX_SYSTEM_CHARS {
                return Err("系统提示过长（最多 8000 字）".into());
            } else {
                trimmed.to_string()
            }
        }
        Some(_) => return Err("system 字段格式错误".into()),
    };

    let role = match obj.get("role") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if CONSOLE_ROLES.contains(&trimmed) {
                Some(trimmed.to_string())
            } else {
                return Err("role 字段无效（允许 assistant/agent/autopilot）".into());
            }
        }
        Some(_) => return Err("role 字段格式错误".into()),
    };
    let model_override = match obj.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if !valid_model_token(trimmed, true) {
                return Err("model 字段无效".into());
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err("model 字段格式错误".into()),
    };
    let reasoning_override = match obj.get("reasoning") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else if CONSOLE_REASONING.contains(&trimmed) {
                Some(trimmed.to_string())
            } else {
                return Err("reasoning 字段无效（允许 off/low/medium/high）".into());
            }
        }
        Some(_) => return Err("reasoning 字段格式错误".into()),
    };
    let legacy_mode = role.is_none() && model_override.is_none() && reasoning_override.is_none();

    let models = read_models(layout);
    let not_connected = "中控台尚未连接模型，请到 设置 → 模型与接口 为中控台添加模型";
    let missing_secret = "中控台模型缺少密钥，请到 设置 → 模型与接口 为中控台重新保存密钥";
    let (iface_id, model, role_out, reasoning) = if legacy_mode {
        let rec = &models["apps"]["console"];
        let iface_id = rec
            .get("interface")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let model = rec
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let Some(iface_id) = iface_id else {
            return Err(not_connected.into());
        };
        if model.is_empty() {
            return Err(not_connected.into());
        }
        (iface_id, model, String::new(), "off".to_string())
    } else {
        let assignments = resolve_assignments(&models);
        let role_eff = role.clone().unwrap_or_else(|| "assistant".to_string());
        let cfg = &assignments["console"][role_eff.as_str()];
        let iface_opt = cfg
            .get("interface")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let assigned_model = cfg
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let Some(iface_id) = iface_opt else {
            return Err(
                format!("中控台用途 {role_eff} 尚未分配模型，请到 设置 → 模型与接口 配置").into(),
            );
        };
        if assigned_model.is_empty() {
            return Err(
                format!("中控台用途 {role_eff} 尚未分配模型，请到 设置 → 模型与接口 配置").into(),
            );
        }
        let iface_value = find_interface(&models, &iface_id).ok_or(not_connected)?;
        let enabled = interface_enabled_models(iface_value);
        let model = model_override.unwrap_or(assigned_model);
        if !enabled.iter().any(|m| m == &model) {
            return Err(format!("模型 {model} 未在当前用途接口的已启用模型列表中").into());
        }
        let reasoning = reasoning_override.unwrap_or_else(|| {
            cfg.get("reasoning")
                .and_then(Value::as_str)
                .filter(|s| CONSOLE_REASONING.contains(s))
                .unwrap_or("off")
                .to_string()
        });
        (iface_id, model, role_eff, reasoning)
    };
    let Some(iface) = find_interface(&models, &iface_id).cloned() else {
        return Err(not_connected.into());
    };
    if !secret_exists(secret_dir, &iface_id) {
        return Err(missing_secret.into());
    }
    let secret = read_secret(secret_dir, &iface_id)
        .map_err(|e| format!("中控台模型缺少密钥，无法读取密钥：{e}"))?;
    if secret.trim().is_empty() {
        return Err(missing_secret.into());
    }

    let ask = if question.is_empty() {
        CONSOLE_DEFAULT_QUESTION
    } else {
        question.as_str()
    };
    let user = format!("本地赛况摘要（JSON）：{context_text}\n问题：{ask}");
    let api = console_api_kind(&iface);
    let base_url = iface.get("base_url").and_then(Value::as_str).unwrap_or("");
    let url = console_endpoint(base_url, api, &model);
    let mut owned_headers: Vec<(String, String)> =
        vec![("Content-Type".to_string(), "application/json".to_string())];
    match api {
        ConsoleApi::OpenAiChat | ConsoleApi::Responses => {
            owned_headers.push(("Authorization".to_string(), format!("Bearer {secret}")))
        }
        ConsoleApi::AnthropicMessages => {
            owned_headers.push(("x-api-key".to_string(), secret.clone()));
            owned_headers.push(("anthropic-version".to_string(), "2023-06-01".to_string()));
        }
        ConsoleApi::Google => {
            owned_headers.push(("x-goog-api-key".to_string(), secret.clone()));
        }
    }
    let headers: Vec<(&str, &str)> = owned_headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut body = match api {
        ConsoleApi::OpenAiChat => json!({
            "model": &model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "temperature": 0.2,
            "stream": false,
        }),
        ConsoleApi::Responses => json!({
            "model": &model,
            "input": [
                {"role": "system", "content": [{"type": "input_text", "text": system}]},
                {"role": "user", "content": [{"type": "input_text", "text": user}]},
            ],
        }),
        ConsoleApi::AnthropicMessages => json!({
            "model": &model,
            "max_tokens": 1200,
            "system": system,
            "messages": [{"role": "user", "content": user}],
        }),
        ConsoleApi::Google => json!({
            "system_instruction": {"parts": [{"text": system}]},
            "contents": [{"role": "user", "parts": [{"text": user}]}],
        }),
    };
    let mut reasoning_applied = false;
    let mut reasoning_note: Option<String> = None;
    if !legacy_mode && reasoning != "off" {
        match api {
            ConsoleApi::OpenAiChat | ConsoleApi::Responses => {
                if let Some(map) = body.as_object_mut() {
                    map.insert("reasoning_effort".to_string(), json!(reasoning));
                }
                reasoning_applied = true;
            }
            _ => {
                reasoning_note = Some("当前接口协议暂不支持思考深度参数".to_string());
            }
        }
    }

    let started = std::time::Instant::now();
    let send = |body: &Value| -> std::io::Result<ccb_win_platform::Reply> {
        let bytes = serde_json::to_vec(body).unwrap_or_default();
        ccb_win_platform::http(
            "POST",
            &url,
            &headers,
            Some(bytes.as_slice()),
            CONSOLE_AI_TIMEOUT_MS,
        )
    };
    let mut reply = match send(&body) {
        Ok(reply) => reply,
        Err(err) => {
            let message = if is_timeout_error(&err) {
                "模型请求超时，请检查网络或稍后重试".to_string()
            } else {
                format!(
                    "模型请求网络错误：{}",
                    finalize_detail(&err.to_string(), &secret)
                )
            };
            return Err(message.into());
        }
    };
    if reasoning_applied
        && (400..500).contains(&reply.status)
        && !matches!(reply.status, 401 | 402 | 403 | 429)
        && reasoning_retry_candidate(&reply.body)
    {
        if let Some(map) = body.as_object_mut() {
            map.remove("reasoning_effort");
        }
        if let Ok(retry) = send(&body) {
            reply = retry;
        }
        reasoning_applied = false;
        reasoning_note =
            Some("接口未接受 reasoning_effort 参数，已自动去掉该字段后重试".to_string());
    }
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if reply.body.len() > CONSOLE_AI_MAX_BODY_BYTES {
        return Err("模型响应过大（超过 512KB）".into());
    }
    if !(200..=299).contains(&reply.status) {
        return Err(console_ai_http_error(reply.status, &reply.body, &secret).into());
    }
    if reply.body.iter().all(u8::is_ascii_whitespace) {
        return Err("模型返回为空".into());
    }
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|_| "模型响应格式异常（不是有效的 JSON）".to_string())?;
    let raw_text = console_reply_text(api, &value);
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err("模型返回为空".into());
    }
    let redacted = redact_secret(trimmed, &secret);
    let text = truncate_chars(&redacted, CONSOLE_AI_MAX_TEXT_CHARS);
    // 自动计费：控制台真实对话返回 usage 时按官方 host + 价格表入账（非官方中转不计）。
    if let Some(usage) = value.get("usage") {
        let billing_base = billing_base_override.unwrap_or(base_url);
        let alias = iface["alias"].as_str().unwrap_or("");
        record_auto_usage(layout, billing_base, &iface_id, alias, &model, usage);
    }
    let mut out = json!({
        "ok": true,
        "text": text,
        "model": model,
        "interface": iface_id,
        "elapsed_ms": elapsed_ms,
    });
    if !legacy_mode && let Some(map) = out.as_object_mut() {
        map.insert("role".to_string(), json!(role_out));
        map.insert("reasoning".to_string(), json!(reasoning));
        map.insert("reasoning_applied".to_string(), json!(reasoning_applied));
        map.insert(
            "reasoning_note".to_string(),
            reasoning_note.map(Value::String).unwrap_or(Value::Null),
        );
        map.insert(
            "usage".to_string(),
            value.get("usage").cloned().unwrap_or(Value::Null),
        );
    }
    Ok(out)
}

/// 只读读取中控台某个用途的聊天目标，供流式调用使用：不写盘、不产生副作用。
/// `purpose` 允许 `agent`/`assistant`/`autopilot`，非法或空按 `agent` 处理。
/// 优先使用 `assignments.console.<purpose>`；该用途未配置或模型为空时回退旧 `apps.console`。
pub fn chat_target_at(layout: &Layout, secret_dir: &Path, purpose: &str) -> Result<Value> {
    let role = match purpose.trim() {
        "assistant" => "assistant",
        "autopilot" => "autopilot",
        _ => "agent",
    };
    let models = read_models(layout);
    let assignments = resolve_assignments(&models);
    let role_cfg = &assignments["console"][role];
    let mut iface_id = role_cfg
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut model = role_cfg
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let mut reasoning = role_cfg
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| CONSOLE_REASONING.contains(s))
        .unwrap_or("off")
        .to_string();
    if iface_id.is_none() || model.is_empty() {
        let rec = &models["apps"]["console"];
        let legacy_iface = rec
            .get("interface")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let legacy_model = rec
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if legacy_iface.is_some() && !legacy_model.is_empty() {
            iface_id = legacy_iface;
            model = legacy_model;
            reasoning = "off".to_string();
        }
    }
    let not_configured = "尚未配置中控台模型，请到 设置 → 模型与接口 为中控台添加模型";
    let Some(id) = iface_id else {
        return Err(not_configured.into());
    };
    if model.is_empty() {
        return Err(not_configured.into());
    }
    let Some(iface) = find_interface(&models, &id) else {
        return Err("尚未配置中控台模型：接口档案不存在，请到 设置 → 模型与接口 重新配置".into());
    };
    let no_secret = "中控台模型接口未保存密钥，请到 设置 → 模型与接口 重新保存密钥";
    if !secret_exists(secret_dir, &id) {
        return Err(no_secret.into());
    }
    let secret = read_secret(secret_dir, &id)
        .map_err(|e| format!("中控台模型接口未保存密钥或无法读取密钥：{e}"))?;
    if secret.trim().is_empty() {
        return Err(no_secret.into());
    }
    Ok(json!({
        "ok": true,
        "interface_id": id,
        "alias": iface.get("alias").and_then(Value::as_str).unwrap_or(""),
        "vendor": iface.get("vendor").and_then(Value::as_str).unwrap_or(""),
        "protocol": iface.get("protocol").and_then(Value::as_str).unwrap_or("unknown"),
        "base_url": iface.get("base_url").and_then(Value::as_str).unwrap_or(""),
        "model": model,
        "reasoning": reasoning,
        "secret": secret,
    }))
}

/// 4xx 响应是否疑似“不支持 reasoning_effort 参数”（用于自动降级重试一次）。
fn reasoning_retry_candidate(body: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(body).to_ascii_lowercase();
    [
        "reasoning",
        "unsupported",
        "unknown parameter",
        "unrecognized",
        "unexpected parameter",
        "extra fields",
        "invalid parameter",
        "not permitted",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

// ---------------------------------------------------------------------------
// 模型中心 v2：按用途/应用分配（assignments）与绑定应用
// ---------------------------------------------------------------------------

// 以下占位常量保留用于状态推导测试

fn valid_model_token(model: &str, allow_slash: bool) -> bool {
    !model.is_empty()
        && model.chars().count() <= MAX_MODEL_ID_CHARS
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
        && (allow_slash || !model.contains('/'))
}

/// 严格启用清单：接口存有 `enabled_models` 则用它；否则回退 `models[].id`。
fn interface_enabled_models(iface: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(arr) = iface.get("enabled_models").and_then(Value::as_array) {
        for item in arr {
            if let Some(text) = item.as_str() {
                let id = text.trim();
                if !id.is_empty() && seen.insert(id.to_string()) {
                    out.push(id.to_string());
                }
            }
        }
        return out;
    }
    if let Some(arr) = iface.get("models").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                let id = id.trim();
                if !id.is_empty() && seen.insert(id.to_string()) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

/// models-info 回填显示用：缺省 enabled_models 时合并 models[].id 与旧 apps 已引用模型。
fn interface_display_enabled_models(iface: &Value, models: &Value) -> Vec<String> {
    if iface
        .get("enabled_models")
        .and_then(Value::as_array)
        .is_some()
    {
        return interface_enabled_models(iface);
    }
    let mut out = interface_enabled_models(iface);
    let mut seen: BTreeSet<String> = out.iter().cloned().collect();
    let iface_id = iface.get("id").and_then(Value::as_str).unwrap_or("");
    if !iface_id.is_empty()
        && let Some(apps) = models.get("apps").and_then(Value::as_object)
    {
        for entry in apps.values() {
            if entry.get("interface").and_then(Value::as_str) == Some(iface_id)
                && let Some(model) = entry.get("model").and_then(Value::as_str)
            {
                let model = model.trim();
                let cli_spec = model.starts_with("claude-sdk/") || model.starts_with("codex/");
                if !model.is_empty() && !cli_spec && seen.insert(model.to_string()) {
                    out.push(model.to_string());
                }
            }
        }
    }
    out
}

fn unconfigured_role() -> Value {
    json!({"interface": Value::Null, "model": "", "reasoning": "off"})
}

fn legacy_console_role(models: &Value) -> Value {
    let rec = &models["apps"]["console"];
    let iface = rec
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = rec
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (iface, model) {
        (Some(iface), Some(model)) => {
            json!({"interface": iface, "model": model, "reasoning": "off"})
        }
        _ => unconfigured_role(),
    }
}

fn legacy_swarm_rows(models: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    let rec = &models["apps"]["swarm"];
    let iface = rec
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = rec
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if model.is_empty() {
        return rows;
    }
    let parts: Vec<&str> = model.split('/').collect();
    if parts.len() >= 2 && matches!(parts[0], "claude-sdk" | "codex") {
        let model_id = parts[1].trim();
        if !model_id.is_empty() {
            let effort = if parts.len() >= 3 && SWARM_REASONING.contains(&parts[2]) {
                parts[2]
            } else {
                "medium"
            };
            rows.push(json!({
                "backend": parts[0],
                "interface": Value::Null,
                "model": model_id,
                "reasoning": effort,
                "enabled": true
            }));
        }
    } else if let Some(iface) = iface {
        rows.push(json!({
            "backend": "api",
            "interface": iface,
            "model": model,
            "reasoning": "medium",
            "enabled": true
        }));
    }
    rows
}

fn legacy_btfly_profiles(models: &Value) -> Vec<Value> {
    let mut profiles = Vec::new();
    let rec = &models["apps"]["btfly"];
    let iface = rec
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = rec
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(iface), Some(model)) = (iface, model) {
        let images = find_interface(models, iface)
            .map(|i| model_supports_images(i, model))
            .unwrap_or(false);
        profiles.push(json!({
            "name": "default",
            "interface": iface,
            "model": model,
            "supports_images": images,
            "default": true
        }));
    }
    profiles
}

fn legacy_assignments(models: &Value) -> Value {
    let console = legacy_console_role(models);
    let rows = legacy_swarm_rows(models);
    // 不再无条件默认 Claude CLI：旧数据没有保存过协调器时，优先复用第一条 API 模型；
    // 没有任何 API 时退回基础规则协调器，保证无官方账号也能自动运转。
    let coordinator = rows
        .iter()
        .find_map(|row| {
            let iface = row.get("interface").and_then(Value::as_str)?;
            let model = row.get("model").and_then(Value::as_str)?;
            (row.get("backend").and_then(Value::as_str) == Some("api") && !iface.is_empty() && !model.is_empty())
                .then(|| json!({"backend": "api", "interface": iface, "model": model, "reasoning": "high"}))
        })
        .unwrap_or_else(|| json!({"backend": "basic"}));
    json!({
        "console": {
            "agent": console.clone(),
            "assistant": console.clone(),
            "autopilot": console,
        },
        "swarm": {
            "models": rows,
            "coordinator": coordinator,
        },
        "btfly": {
            "profiles": legacy_btfly_profiles(models),
        },
        "updated_ms": Value::Null,
    })
}

fn sanitize_stored_console_role(obj: &Map<String, Value>) -> Value {
    let iface = obj
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let reasoning = obj
        .get("reasoning")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| CONSOLE_REASONING.contains(s))
        .unwrap_or("off");
    match iface {
        Some(id) if !model.is_empty() => {
            json!({"interface": id, "model": model, "reasoning": reasoning})
        }
        _ => unconfigured_role(),
    }
}

fn sanitize_stored_swarm_row(obj: &Map<String, Value>) -> Option<Value> {
    let backend = obj
        .get("backend")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !SWARM_BACKENDS.contains(&backend) {
        return None;
    }
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if model.is_empty() {
        return None;
    }
    let reasoning = obj
        .get("reasoning")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| SWARM_REASONING.contains(s))
        .unwrap_or("medium");
    let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let iface = if backend == "api" {
        obj.get("interface")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| json!(s))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Some(json!({
        "backend": backend,
        "interface": iface,
        "model": model,
        "reasoning": reasoning,
        "enabled": enabled
    }))
}

fn sanitize_stored_coordinator(obj: &Map<String, Value>) -> Value {
    let backend = match obj.get("backend").and_then(Value::as_str) {
        Some("api") => "api",
        Some("basic") => "basic",
        Some("codex") => "codex",
        Some("claude_code") => "claude_code",
        Some("claude") | Some("claude-sdk") => "claude",
        _ => "claude",
    };
    if backend == "basic" {
        return json!({"backend": "basic"});
    }
    let reasoning = obj
        .get("reasoning")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| SWARM_REASONING.contains(s))
        .unwrap_or(if backend == "api" { "high" } else { "medium" });
    if backend == "api" {
        let mut out = Map::new();
        out.insert("backend".to_string(), json!("api"));
        if let Some(profile) = obj
            .get("profile")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.insert("profile".to_string(), json!(profile));
        }
        if let Some(iface) = obj
            .get("interface")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.insert("interface".to_string(), json!(iface));
        }
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        out.insert("model".to_string(), json!(model));
        out.insert("reasoning".to_string(), json!(reasoning));
        return Value::Object(out);
    }
    let default_model = if backend == "codex" {
        "gpt-5.4"
    } else if backend == "claude_code" {
        "deepseek-flash"
    } else {
        "claude-opus-4-6"
    };
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model);
    json!({"backend": backend, "model": model, "reasoning": reasoning})
}

fn sanitize_stored_btfly_profile(obj: &Map<String, Value>) -> Option<Value> {
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    let iface = obj
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let supports_images = obj
        .get("supports_images")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let default = obj.get("default").and_then(Value::as_bool).unwrap_or(false);
    Some(json!({
        "name": name,
        "interface": iface,
        "model": model,
        "supports_images": supports_images,
        "default": default
    }))
}

/// 始终返回完整 resolved assignments；未保存过 assignments 时完全由旧 apps.* 回填，只读无副作用。
fn resolve_assignments(models: &Value) -> Value {
    let mut out = legacy_assignments(models);
    let Some(saved) = models.get("assignments").and_then(Value::as_object) else {
        return out;
    };
    if let Some(updated) = saved.get("updated_ms").and_then(Value::as_u64) {
        out["updated_ms"] = json!(updated);
    }
    if let Some(console) = saved.get("console").and_then(Value::as_object) {
        for role in CONSOLE_ROLES {
            if let Some(obj) = console.get(role).and_then(Value::as_object) {
                out["console"][role] = sanitize_stored_console_role(obj);
            }
        }
    }
    if let Some(swarm) = saved.get("swarm").and_then(Value::as_object) {
        if let Some(rows) = swarm.get("models").and_then(Value::as_array) {
            let mut clean = Vec::new();
            for item in rows {
                if let Some(obj) = item.as_object()
                    && let Some(row) = sanitize_stored_swarm_row(obj)
                {
                    clean.push(row);
                }
            }
            out["swarm"]["models"] = Value::Array(clean);
        }
        if let Some(coord) = swarm.get("coordinator").and_then(Value::as_object) {
            out["swarm"]["coordinator"] = sanitize_stored_coordinator(coord);
        }
    }
    if let Some(btfly) = saved.get("btfly").and_then(Value::as_object)
        && let Some(profiles) = btfly.get("profiles").and_then(Value::as_array)
    {
        let mut clean = Vec::new();
        for item in profiles {
            if let Some(obj) = item.as_object()
                && let Some(profile) = sanitize_stored_btfly_profile(obj)
            {
                clean.push(profile);
            }
        }
        out["btfly"]["profiles"] = Value::Array(clean);
    }
    out
}

fn parse_console_reasoning(value: Option<&Value>, default: &str) -> Result<String> {
    match value {
        None | Some(Value::Null) => Ok(default.to_string()),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if CONSOLE_REASONING.contains(&trimmed) {
                Ok(trimmed.to_string())
            } else {
                Err("中控台思考深度无效（允许 off/low/medium/high）".into())
            }
        }
        Some(_) => Err("reasoning 字段格式错误".into()),
    }
}

fn parse_swarm_reasoning(value: Option<&Value>, default: &str) -> Result<String> {
    match value {
        None | Some(Value::Null) => Ok(default.to_string()),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if SWARM_REASONING.contains(&trimmed) {
                Ok(trimmed.to_string())
            } else {
                Err("思考深度无效（允许 low/medium/high/max）".into())
            }
        }
        Some(_) => Err("reasoning 字段格式错误".into()),
    }
}

fn validate_console_role(
    models: &Value,
    role: &str,
    current: &Value,
    input: &Value,
) -> Result<Value> {
    let Some(obj) = input.as_object() else {
        return Err(format!("console.{role} 必须是 JSON 对象").into());
    };
    let mut iface = current
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut model = current
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let mut reasoning = current
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| CONSOLE_REASONING.contains(s))
        .unwrap_or("off")
        .to_string();
    if obj.contains_key("interface") {
        match obj.get("interface") {
            Some(Value::Null) | None => {
                iface = None;
                model.clear();
            }
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    iface = None;
                    model.clear();
                } else {
                    if find_interface(models, trimmed).is_none() {
                        return Err(format!("console.{role} 指定的接口不存在").into());
                    }
                    iface = Some(trimmed.to_string());
                }
            }
            Some(_) => return Err(format!("console.{role}.interface 字段格式错误").into()),
        }
    }
    if obj.contains_key("model") {
        match obj.get("model") {
            None | Some(Value::Null) => model.clear(),
            Some(Value::String(text)) => model = text.trim().to_string(),
            Some(_) => return Err(format!("console.{role}.model 字段格式错误").into()),
        }
    }
    if obj.contains_key("reasoning") {
        reasoning = parse_console_reasoning(obj.get("reasoning"), &reasoning)?;
    }
    match iface {
        None => {
            if !model.is_empty() {
                return Err(format!("console.{role} 未选择接口时不能指定模型").into());
            }
            let reasoning = if CONSOLE_REASONING.contains(&reasoning.as_str()) {
                reasoning
            } else {
                "off".to_string()
            };
            Ok(json!({"interface": Value::Null, "model": "", "reasoning": reasoning}))
        }
        Some(id) => {
            let iface_value = find_interface(models, &id)
                .ok_or_else(|| format!("console.{role} 指定的接口不存在"))?;
            if model.is_empty() {
                return Err(format!("console.{role} 请先选择模型").into());
            }
            if !valid_model_token(&model, true) {
                return Err(format!("console.{role} 的模型编号无效").into());
            }
            let enabled = interface_enabled_models(iface_value);
            if !enabled.iter().any(|m| m == &model) {
                return Err(
                    format!("console.{role} 的模型 {model} 未在接口的已启用模型列表中").into(),
                );
            }
            if !CONSOLE_REASONING.contains(&reasoning.as_str()) {
                reasoning = "off".to_string();
            }
            Ok(json!({"interface": id, "model": model, "reasoning": reasoning}))
        }
    }
}

fn validate_swarm_models(models: &Value, arr: &[Value]) -> Result<Vec<Value>> {
    if arr.is_empty() {
        return Err("蜂群至少需要一个模型行".into());
    }
    if arr.len() > MAX_SWARM_MODELS {
        return Err(format!("蜂群最多支持 {MAX_SWARM_MODELS} 个模型行").into());
    }
    let mut out = Vec::new();
    let mut enabled_count = 0usize;
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("swarm.models[{idx}] 必须是 JSON 对象").into());
        };
        let backend = obj
            .get("backend")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !SWARM_BACKENDS.contains(&backend) {
            return Err("蜂群模型后端无效（允许 api/claude-sdk/codex）".into());
        }
        let reasoning = parse_swarm_reasoning(obj.get("reasoning"), "medium")?;
        let enabled = match obj.get("enabled") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err("swarm.models.enabled 字段格式错误".into()),
        };
        if enabled {
            enabled_count += 1;
        }
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if backend == "api" {
            let iface_id = obj
                .get("interface")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("蜂群 API 模型必须选择接口")?;
            let iface_value =
                find_interface(models, iface_id).ok_or("蜂群 API 模型的接口不存在")?;
            if model.is_empty() || !valid_model_token(model, true) {
                return Err("蜂群 API 模型的模型编号无效".into());
            }
            let enabled_models = interface_enabled_models(iface_value);
            if !enabled_models.iter().any(|m| m == model) {
                return Err(format!("蜂群 API 模型 {model} 未在接口的已启用模型列表中").into());
            }
            let protocol = iface_value
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            if !SWARM_API_PROTOCOLS.contains(&protocol) {
                return Err(
                    "蜂群 API 模型仅支持 OpenAI 兼容协议（openai-chat / responses）".into(),
                );
            }
            out.push(json!({
                "backend": "api",
                "interface": iface_id,
                "model": model,
                "reasoning": reasoning,
                "enabled": enabled
            }));
        } else {
            if let Some(value) = obj.get("interface")
                && !value.is_null()
            {
                return Err("claude-sdk / codex 模型不需要接口，interface 必须为 null".into());
            }
            if model.is_empty() || !valid_model_token(model, false) {
                return Err("CLI 模型编号无效（必须为非空且不含斜杠）".into());
            }
            out.push(json!({
                "backend": backend,
                "interface": Value::Null,
                "model": model,
                "reasoning": reasoning,
                "enabled": enabled
            }));
        }
    }
    if enabled_count == 0 {
        return Err("蜂群至少需要启用一个模型行".into());
    }
    Ok(out)
}

fn validate_coordinator(models: &Value, current: &Value, input: &Value) -> Result<Value> {
    let Some(obj) = input.as_object() else {
        return Err("swarm.coordinator 必须是 JSON 对象".into());
    };
    let previous_backend = match current.get("backend").and_then(Value::as_str) {
        Some("api") => "api",
        Some("basic") => "basic",
        Some("codex") => "codex",
        Some("claude_code") => "claude_code",
        _ => "claude",
    };
    let mut backend = previous_backend.to_string();
    if obj.contains_key("backend") {
        match obj.get("backend") {
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                if !matches!(
                    trimmed,
                    "api" | "basic" | "claude" | "codex" | "claude_code"
                ) {
                    return Err(
                        "蜂群协调器后端仅支持 api、basic、claude、codex 或 claude_code".into(),
                    );
                }
                backend = trimmed.to_string();
            }
            _ => return Err("swarm.coordinator.backend 字段格式错误".into()),
        }
    }
    if backend == "basic" {
        return Ok(json!({"backend": "basic"}));
    }
    if backend == "api" {
        let cur = if previous_backend == "api" {
            current
        } else {
            &Value::Null
        };
        let iface_id = match obj.get("interface") {
            None => cur
                .get("interface")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.trim().to_string(),
            Some(_) => return Err("swarm.coordinator.interface 字段格式错误".into()),
        };
        if iface_id.is_empty() {
            return Err("蜂群协调器 API 模式必须选择接口".into());
        }
        let iface = find_interface(models, &iface_id).ok_or("蜂群协调器所选接口不存在")?;
        let mut model = cur
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if obj.contains_key("model") {
            match obj.get("model") {
                None | Some(Value::Null) => model.clear(),
                Some(Value::String(text)) => model = text.trim().to_string(),
                Some(_) => return Err("swarm.coordinator.model 字段格式错误".into()),
            }
        }
        if model.is_empty() {
            return Err("蜂群协调器 API 模式必须选择模型".into());
        }
        if !valid_model_token(&model, true) {
            return Err("蜂群协调器模型编号无效".into());
        }
        let enabled = interface_enabled_models(iface);
        if !enabled.iter().any(|m| m == &model) {
            return Err(format!("蜂群协调器模型 {model} 未在接口的已启用模型列表中").into());
        }
        let protocol = iface
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        const COORD_PROTOCOLS: [&str; 3] = ["openai-chat", "responses", "openai-responses"];
        if !COORD_PROTOCOLS.contains(&protocol) {
            return Err(
                "蜂群协调器 API 模式目前仅支持 OpenAI 兼容协议（openai-chat / responses）".into(),
            );
        }
        let mut reasoning = cur
            .get("reasoning")
            .and_then(Value::as_str)
            .filter(|s| SWARM_REASONING.contains(s))
            .unwrap_or("high")
            .to_string();
        if obj.contains_key("reasoning") {
            reasoning = parse_swarm_reasoning(obj.get("reasoning"), &reasoning)?;
        }
        return Ok(json!({
            "backend": "api",
            "interface": iface_id,
            "model": model,
            "reasoning": reasoning
        }));
    }

    // Claude / Codex CLI 兼容路径：保留旧校验与默认模型。
    let backend_changed = backend != previous_backend;
    let default_model = if backend == "codex" {
        "gpt-5.4"
    } else if backend == "claude_code" {
        "deepseek-flash"
    } else {
        "claude-opus-4-6"
    };
    let mut model = current
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();
    if backend_changed && !obj.contains_key("model") {
        model = default_model.to_string();
    }
    if obj.contains_key("model") {
        match obj.get("model") {
            None | Some(Value::Null) => model = default_model.to_string(),
            Some(Value::String(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    model = default_model.to_string();
                } else {
                    model = trimmed.to_string();
                }
            }
            Some(_) => return Err("swarm.coordinator.model 字段格式错误".into()),
        }
    }
    if !valid_model_token(&model, false) {
        return Err("蜂群协调器模型编号无效（必须为非空且不含斜杠）".into());
    }
    let mut reasoning = current
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| SWARM_REASONING.contains(s))
        .unwrap_or("medium")
        .to_string();
    if obj.contains_key("reasoning") {
        reasoning = parse_swarm_reasoning(obj.get("reasoning"), &reasoning)?;
    }
    Ok(json!({"backend": backend, "model": model, "reasoning": reasoning}))
}
fn valid_profile_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=24).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn validate_btfly_profiles(models: &Value, arr: &[Value]) -> Result<Vec<Value>> {
    if arr.is_empty() {
        return Err("BTFLy 至少需要一个模型档位".into());
    }
    if arr.len() > MAX_BTFLY_PROFILES {
        return Err(format!("BTFLy 最多支持 {MAX_BTFLY_PROFILES} 个模型档位").into());
    }
    let mut out: Vec<Map<String, Value>> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut default_count = 0usize;
    for (idx, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            return Err(format!("btfly.profiles[{idx}] 必须是 JSON 对象").into());
        };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !valid_profile_name(name) {
            return Err(
                "BTFLy 档位名称无效（1-24 位字母数字、短横线或下划线，且以字母或数字开头）".into(),
            );
        }
        let name = name.to_ascii_lowercase();
        if !seen.insert(name.to_ascii_uppercase()) {
            return Err("BTFLy 档位名称重复（不区分大小写）".into());
        }
        let iface_id = obj
            .get("interface")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("BTFLy 档位必须选择接口")?;
        let iface_value = find_interface(models, iface_id).ok_or("BTFLy 档位指定的接口不存在")?;
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if model.is_empty() || !valid_model_token(model, true) {
            return Err("BTFLy 档位的模型编号无效".into());
        }
        let enabled = interface_enabled_models(iface_value);
        if !enabled.iter().any(|m| m == model) {
            return Err(format!("BTFLy 档位模型 {model} 未在接口的已启用模型列表中").into());
        }
        let supports_images = match obj.get("supports_images") {
            None | Some(Value::Null) => model_supports_images(iface_value, model),
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err("BTFLy 档位 supports_images 字段格式错误".into()),
        };
        let default = match obj.get("default") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err("BTFLy 档位 default 字段格式错误".into()),
        };
        if default {
            default_count += 1;
        }
        let mut clean = Map::new();
        clean.insert("name".to_string(), json!(name));
        clean.insert("interface".to_string(), json!(iface_id));
        clean.insert("model".to_string(), json!(model));
        clean.insert("supports_images".to_string(), json!(supports_images));
        clean.insert("default".to_string(), json!(default));
        out.push(clean);
    }
    if default_count > 1 {
        return Err("BTFLy 只能有一个默认档位".into());
    }
    if default_count == 0
        && let Some(first) = out.first_mut()
    {
        first.insert("default".to_string(), json!(true));
    }
    Ok(out.into_iter().map(Value::Object).collect())
}

fn models_binding_set_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "绑定参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("绑定参数必须是 JSON 对象".into());
    };
    let apply = match obj.get("apply") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("apply 字段格式错误".into()),
    };
    let mut models = read_models(layout);
    let current = resolve_assignments(&models);
    let mut next = current.clone();

    if let Some(console_patch) = obj.get("console") {
        let Some(console_obj) = console_patch.as_object() else {
            return Err("console 必须是 JSON 对象".into());
        };
        for key in console_obj.keys() {
            if !CONSOLE_ROLES.contains(&key.as_str()) {
                return Err(format!("未知的中控台用途：{key}").into());
            }
        }
        for role in CONSOLE_ROLES {
            if let Some(role_patch) = console_obj.get(role) {
                let validated =
                    validate_console_role(&models, role, &current["console"][role], role_patch)?;
                next["console"][role] = validated;
            }
        }
    }
    if let Some(swarm_patch) = obj.get("swarm") {
        let Some(swarm_obj) = swarm_patch.as_object() else {
            return Err("swarm 必须是 JSON 对象".into());
        };
        for key in swarm_obj.keys() {
            if key != "models" && key != "coordinator" {
                return Err(format!("未知的蜂群配置项：{key}").into());
            }
        }
        if let Some(rows_patch) = swarm_obj.get("models") {
            let Some(arr) = rows_patch.as_array() else {
                return Err("swarm.models 必须是数组".into());
            };
            next["swarm"]["models"] = Value::Array(validate_swarm_models(&models, arr)?);
        }
        if let Some(coord_patch) = swarm_obj.get("coordinator") {
            next["swarm"]["coordinator"] =
                validate_coordinator(&models, &current["swarm"]["coordinator"], coord_patch)?;
        }
    }
    if let Some(btfly_patch) = obj.get("btfly") {
        let Some(btfly_obj) = btfly_patch.as_object() else {
            return Err("btfly 必须是 JSON 对象".into());
        };
        for key in btfly_obj.keys() {
            if key != "profiles" {
                return Err(format!("未知的 BTFLy 配置项：{key}").into());
            }
        }
        if let Some(profiles_patch) = btfly_obj.get("profiles") {
            let Some(arr) = profiles_patch.as_array() else {
                return Err("btfly.profiles 必须是数组".into());
            };
            next["btfly"]["profiles"] = Value::Array(validate_btfly_profiles(&models, arr)?);
        }
    }

    let stamp = now();
    next["updated_ms"] = json!(stamp);
    mirror_legacy_apps(&mut models, &next, stamp);
    models["assignments"] = next.clone();
    write_models(layout, &models)?;

    if !apply {
        let bindings = bindings_status_at(layout, secret_dir, &models, &next);
        let sync = binding_sync_info(&bindings);
        return Ok(json!({
            "ok": true,
            "assignments": next,
            "apply_requested": false,
            "results": Value::Null,
            "warnings": [],
            "bindings": bindings,
            "sync": sync,
        }));
    }
    let outcome = apply_bindings(layout, secret_dir, &mut models, &next)?;
    let bindings = bindings_status_at(layout, secret_dir, &models, &next);
    let sync = binding_sync_info(&bindings);
    Ok(json!({
        "ok": true,
        "assignments": next,
        "apply_requested": true,
        "results": outcome.results,
        "warnings": outcome.warnings,
        "bindings": bindings,
        "sync": sync,
    }))
}

fn models_binding_apply_at(layout: &Layout, secret_dir: &Path, raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    let input: Value = if trimmed.is_empty() {
        json!({})
    } else {
        serde_json::from_str(trimmed).map_err(|_| "绑定参数不是有效的 JSON".to_string())?
    };
    if !input.is_object() && !input.is_null() {
        return Err("绑定参数必须是 JSON 对象".into());
    }
    let mut models = read_models(layout);
    let assignments = resolve_assignments(&models);
    let outcome = apply_bindings(layout, secret_dir, &mut models, &assignments)?;
    let bindings = bindings_status_at(layout, secret_dir, &models, &assignments);
    let sync = binding_sync_info(&bindings);
    Ok(json!({
        "ok": true,
        "assignments": assignments,
        "results": outcome.results,
        "warnings": outcome.warnings,
        "bindings": bindings,
        "sync": sync,
    }))
}

fn legacy_app_entry(prev: Option<&Value>) -> Map<String, Value> {
    prev.and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| default_app().as_object().cloned().unwrap_or_default())
}

fn clear_app_entry(entry: &mut Map<String, Value>) {
    for key in ["interface", "model", "saved_ms", "last_check"] {
        entry.insert(key.to_string(), Value::Null);
    }
    entry.remove("undo");
    entry.remove("last_backup");
}

/// 将 assignments 镜像回旧 apps.console/swarm/btfly，供旧 UI/旧 API 继续工作。
fn mirror_legacy_apps(models: &mut Value, assignments: &Value, stamp: u64) {
    let snapshot = models.clone();

    let agent = &assignments["console"]["agent"];
    let mut entry = legacy_app_entry(models["apps"].get("console"));
    entry.remove("undo");
    entry.remove("last_backup");
    let agent_iface = agent
        .get("interface")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let agent_model = agent
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    match agent_iface {
        Some(id) if !agent_model.is_empty() => {
            entry.insert("interface".to_string(), json!(id));
            entry.insert("model".to_string(), json!(agent_model));
            entry.insert("saved_ms".to_string(), json!(stamp));
            entry.insert(
                "last_check".to_string(),
                carried_last_check(&snapshot, id, &agent_model, stamp).unwrap_or(Value::Null),
            );
        }
        _ => clear_app_entry(&mut entry),
    }
    models["apps"]["console"] = Value::Object(entry);

    let empty_rows = Vec::new();
    let rows = assignments["swarm"]["models"]
        .as_array()
        .unwrap_or(&empty_rows);
    let api_row = rows
        .iter()
        .find(|r| r["backend"] == "api" && r["enabled"].as_bool() != Some(false));
    let cli_row = rows
        .iter()
        .find(|r| r["backend"] != "api" && r["enabled"].as_bool() != Some(false));
    let mut entry = legacy_app_entry(models["apps"].get("swarm"));
    entry.remove("undo");
    entry.remove("last_backup");
    if let Some(row) = api_row {
        let id = row["interface"].as_str().unwrap_or("");
        let model = row["model"].as_str().unwrap_or("");
        entry.insert("interface".to_string(), json!(id));
        entry.insert("model".to_string(), json!(model));
        entry.insert("saved_ms".to_string(), json!(stamp));
        entry.insert(
            "last_check".to_string(),
            carried_last_check(&snapshot, id, model, stamp).unwrap_or(Value::Null),
        );
    } else if let Some(row) = cli_row {
        let backend = row["backend"].as_str().unwrap_or("");
        let model = row["model"].as_str().unwrap_or("");
        let reasoning = row["reasoning"].as_str().unwrap_or("medium");
        let spec = format!("{backend}/{model}/{reasoning}");
        entry.insert("interface".to_string(), Value::Null);
        entry.insert("model".to_string(), json!(spec));
        entry.insert("saved_ms".to_string(), json!(stamp));
        entry.insert("last_check".to_string(), Value::Null);
    } else {
        clear_app_entry(&mut entry);
    }
    models["apps"]["swarm"] = Value::Object(entry);

    let empty_profiles = Vec::new();
    let profiles = assignments["btfly"]["profiles"]
        .as_array()
        .unwrap_or(&empty_profiles);
    let default_profile = profiles
        .iter()
        .find(|p| p["default"].as_bool() == Some(true))
        .or_else(|| profiles.first());
    let mut entry = legacy_app_entry(models["apps"].get("btfly"));
    entry.remove("undo");
    entry.remove("last_backup");
    if let Some(profile) = default_profile {
        let id = profile["interface"].as_str().unwrap_or("");
        let model = profile["model"].as_str().unwrap_or("");
        entry.insert("interface".to_string(), json!(id));
        entry.insert("model".to_string(), json!(model));
        entry.insert("saved_ms".to_string(), json!(stamp));
        entry.insert(
            "last_check".to_string(),
            carried_last_check(&snapshot, id, model, stamp).unwrap_or(Value::Null),
        );
    } else {
        clear_app_entry(&mut entry);
    }
    models["apps"]["btfly"] = Value::Object(entry);
}

fn assignment_refs(models: &Value, id: &str) -> Vec<String> {
    let assignments = resolve_assignments(models);
    let mut out = Vec::new();
    for role in CONSOLE_ROLES {
        if assignments["console"][role]["interface"].as_str() == Some(id) {
            out.push(match role {
                "agent" => "中控台 Agent".to_string(),
                "assistant" => "中控台 AI 调度建议".to_string(),
                _ => "中控台 AI 自动值守".to_string(),
            });
        }
    }
    if let Some(rows) = assignments["swarm"]["models"].as_array()
        && rows
            .iter()
            .any(|r| r["interface"].as_str() == Some(id) && r["enabled"].as_bool() != Some(false))
    {
        out.push("蜂群".to_string());
    }
    if let Some(profiles) = assignments["btfly"]["profiles"].as_array()
        && profiles.iter().any(|p| p["interface"].as_str() == Some(id))
    {
        out.push("BTFLy 1.3.1".to_string());
    }
    out
}

fn console_role_binding(secret_dir: &Path, models: &Value, cfg: &Value) -> Value {
    let iface_id = cfg
        .get("interface")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = cfg
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let reasoning = cfg
        .get("reasoning")
        .and_then(Value::as_str)
        .filter(|s| CONSOLE_REASONING.contains(s))
        .unwrap_or("off");
    let Some(id) = iface_id else {
        return json!({
            "configured": false,
            "interface": Value::Null,
            "model": "",
            "reasoning": reasoning,
            "has_secret": false,
            "verified": false,
            "status": status_value("unconfigured", "未配置", "尚未为该用途分配模型", None),
        });
    };
    if model.is_empty() {
        return json!({
            "configured": false,
            "interface": Value::Null,
            "model": "",
            "reasoning": reasoning,
            "has_secret": false,
            "verified": false,
            "status": status_value("unconfigured", "未配置", "尚未为该用途分配模型", None),
        });
    }
    let Some(iface) = find_interface(models, id) else {
        return json!({
            "configured": true,
            "interface": id,
            "model": model,
            "reasoning": reasoning,
            "has_secret": false,
            "verified": false,
            "status": status_value(
                "failed",
                "上次检查失败：interface_missing",
                "分配的接口档案已不存在",
                None,
            ),
        });
    };
    let has_secret = secret_exists(secret_dir, id);
    let status = if !has_secret {
        status_value(
            "saved",
            "已保存待验证",
            "接口缺少密钥，请重新保存密钥",
            None,
        )
    } else {
        let check = models.get("checks").and_then(|c| c.get(id));
        let cred_updated_ms = iface_cred_updated_ms(iface);
        let checked_ms = check
            .and_then(|c| c.get("checked_ms"))
            .and_then(Value::as_u64);
        let fresh = checked_ms.is_some_and(|at| at >= cred_updated_ms);
        match check {
            Some(c) if c.get("ok").and_then(Value::as_bool) == Some(true) && fresh => {
                status_value("verified", "已验证", "最近一次连接检查通过", checked_ms)
            }
            Some(c) if c.get("ok").and_then(Value::as_bool) == Some(false) && fresh => {
                let class = c
                    .get("class")
                    .or_else(|| c.get("error_class"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let class_cn = check_class_label(class);
                let detail = match c
                    .get("detail")
                    .or_else(|| c.get("message"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    Some(text) => format!("{text}（{class_cn}）"),
                    None => format!("上次检查失败：{class_cn}"),
                };
                status_value(
                    "failed",
                    &format!("上次检查失败：{class}"),
                    &detail,
                    checked_ms,
                )
            }
            _ => status_value("saved", "已保存待验证", "已分配模型，待连接检查验证", None),
        }
    };
    let verified = status["state"] == "verified";
    json!({
        "configured": true,
        "interface": id,
        "model": model,
        "reasoning": reasoning,
        "has_secret": has_secret,
        "verified": verified,
        "status": status,
    })
}

struct SwarmProfile {
    id: String,
    interface_id: String,
    model: String,
    base_url: String,
    protocol: String,
    vendor: String,
    reasoning: String,
    api_key_env: String,
    vision: bool,
}

fn normalize_swarm_protocol(raw: &str) -> &'static str {
    match raw {
        "responses" | "openai-responses" => "openai-responses",
        _ => "openai-chat",
    }
}

fn build_swarm_profiles(
    models: &Value,
    assignments: &Value,
) -> Result<(Vec<SwarmProfile>, Vec<String>, Value)> {
    let mut profiles = Vec::new();
    let mut specs: Vec<String> = Vec::new();
    let mut api_index = 0usize;
    let empty = Vec::new();
    let rows = assignments["swarm"]["models"].as_array().unwrap_or(&empty);
    for row in rows {
        if row.get("enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let backend = row.get("backend").and_then(Value::as_str).unwrap_or("");
        let model = row.get("model").and_then(Value::as_str).unwrap_or("");
        let reasoning = row
            .get("reasoning")
            .and_then(Value::as_str)
            .unwrap_or("medium");
        if backend == "api" {
            let iface_id = row
                .get("interface")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let iface = find_interface(models, iface_id)
                .ok_or_else(|| format!("蜂群绑定引用的接口不存在：{iface_id}"))?;
            api_index += 1;
            let id = format!("m{api_index}");
            let iface_str = iface_id.to_string();
            let protocol = normalize_swarm_protocol(
                iface
                    .get("protocol")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown"),
            );
            let p = SwarmProfile {
                id: id.clone(),
                interface_id: iface_str,
                model: model.to_string(),
                base_url: iface
                    .get("base_url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                protocol: protocol.to_string(),
                vendor: iface
                    .get("vendor")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                reasoning: reasoning.to_string(),
                api_key_env: format!("CCB_MODEL_KEY_M{api_index}"),
                vision: model_supports_images(iface, model),
            };
            specs.push(format!("api/{id}/{reasoning}"));
            profiles.push(p);
        } else {
            specs.push(format!("{backend}/{model}/{reasoning}"));
        }
    }
    let coord_in = &assignments["swarm"]["coordinator"];
    let coord_backend = coord_in
        .get("backend")
        .and_then(Value::as_str)
        .unwrap_or("claude");
    let coordinator = match coord_backend {
        "api" => {
            let iface_id = coord_in
                .get("interface")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let model = coord_in
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if iface_id.is_empty() || model.is_empty() {
                return Err("蜂群协调器 API 模型尚未选择接口或模型".into());
            }
            let iface = find_interface(models, iface_id)
                .ok_or_else(|| format!("蜂群协调器引用的接口不存在：{iface_id}"))?;
            let enabled = interface_enabled_models(iface);
            if !enabled.iter().any(|m| m == model) {
                return Err(format!("蜂群协调器模型 {model} 未在接口的已启用模型列表中").into());
            }
            let protocol_raw = iface
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .trim();
            if !matches!(
                protocol_raw,
                "openai-chat" | "responses" | "openai-responses"
            ) {
                return Err("蜂群协调器 API 模式目前仅支持 OpenAI 兼容协议".into());
            }
            let reasoning = coord_in
                .get("reasoning")
                .and_then(Value::as_str)
                .filter(|r| SWARM_REASONING.contains(r))
                .unwrap_or("high");
            // 与某个并行模型同接口同模型时复用其 profile 和密钥 env；
            // 否则新增独立 mc 档案（密钥 env 固定 CCB_MODEL_KEY_MC）。
            let shared = profiles
                .iter()
                .find(|p| p.interface_id == iface_id && p.model == model)
                .map(|p| p.id.clone());
            let profile_id = match shared {
                Some(id) => id,
                None => {
                    if profiles.iter().any(|p| p.id == "mc") {
                        return Err("蜂群协调器档案 mc 与并行模型冲突".into());
                    }
                    profiles.push(SwarmProfile {
                        id: "mc".to_string(),
                        interface_id: iface_id.to_string(),
                        model: model.to_string(),
                        base_url: iface
                            .get("base_url")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        protocol: normalize_swarm_protocol(protocol_raw).to_string(),
                        vendor: iface
                            .get("vendor")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        reasoning: reasoning.to_string(),
                        api_key_env: "CCB_MODEL_KEY_MC".to_string(),
                        vision: model_supports_images(iface, model),
                    });
                    "mc".to_string()
                }
            };
            json!({
                "backend": "api",
                "profile": profile_id,
                "interface": iface_id,
                "model": model,
                "reasoning": reasoning,
            })
        }
        "basic" => json!({"backend": "basic"}),
        other => {
            let backend = if other == "codex" {
                "codex"
            } else if other == "claude_code" {
                "claude_code"
            } else {
                "claude"
            };
            let default_model = if backend == "codex" {
                "gpt-5.4"
            } else if backend == "claude_code" {
                "deepseek-flash"
            } else {
                "claude-opus-4-6"
            };
            let model = coord_in
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_model);
            let reasoning = coord_in
                .get("reasoning")
                .and_then(Value::as_str)
                .filter(|r| SWARM_REASONING.contains(r))
                .unwrap_or("medium");
            json!({"backend": backend, "model": model, "reasoning": reasoning})
        }
    };
    Ok((profiles, specs, coordinator))
}

fn swarm_profile_json(p: &SwarmProfile) -> Value {
    json!({
        "id": p.id,
        "interface": p.interface_id,
        "model": p.model,
        "base_url": p.base_url,
        "protocol": p.protocol,
        "vendor": p.vendor,
        "reasoning": p.reasoning,
        "api_key_env": p.api_key_env,
        "vision": p.vision,
    })
}

fn managed_keys(models: &Value, app: &str) -> Vec<String> {
    models
        .get("managed_env")
        .and_then(|m| m.get(app))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn apply_swarm_bindings(
    layout: &Layout,
    secret_dir: &Path,
    models: &mut Value,
    assignments: &Value,
    stamp: u64,
    warnings: &mut Vec<String>,
) -> Result<Value> {
    let (profiles, specs, coordinator) = build_swarm_profiles(models, assignments)?;
    if specs.is_empty() {
        return Ok(json!({
            "ok": true,
            "applied": false,
            "skipped": true,
            "reason": "尚未配置蜂群模型",
            "restart_required": false,
            "models_count": 0,
            "specs": [],
            "missing_secret": [],
        }));
    }
    let env = env_path(layout, "swarm")?;
    let before_text = load_env_text(&env)?;
    let base_text = match &before_text {
        Some(text) => text.clone(),
        None => match fs::read_to_string(example_path(&env)) {
            Ok(text) => {
                warnings.push("当前没有蜂群 .env，将在首次应用时从 .env.example 生成".to_string());
                text
            }
            Err(_) => String::new(),
        },
    };
    let mut doc = EnvDoc::parse(&base_text);

    let mut desired: Vec<Desired> = vec![
        Desired {
            key: "CCB_MODELS_FILE",
            value: "ccb_models.json".to_string(),
            secret: false,
        },
        Desired {
            key: "SWARM_MODELS",
            value: specs.join(","),
            secret: false,
        },
    ];
    let mut missing_secret: Vec<String> = Vec::new();
    let mut profile_items = Vec::new();
    let mut first_vendor: Option<(usize, String)> = None;
    for (idx, profile) in profiles.iter().enumerate() {
        let has_secret = secret_exists(secret_dir, &profile.interface_id);
        let mut secret_value: Option<String> = None;
        if has_secret {
            let secret = read_secret(secret_dir, &profile.interface_id)
                .map_err(|e| format!("接口 {} 的密钥无法读取：{e}", profile.interface_id))?;
            desired.push(Desired {
                key: leaked_key_name(&profile.api_key_env),
                value: secret.clone(),
                secret: true,
            });
            if first_vendor.is_none() {
                first_vendor = Some((idx, secret.clone()));
            }
            secret_value = Some(secret);
        } else {
            missing_secret.push(profile.interface_id.clone());
            let alias = find_interface(models, &profile.interface_id)
                .and_then(|i| i.get("alias"))
                .and_then(Value::as_str)
                .unwrap_or(&profile.interface_id)
                .to_string();
            warnings.push(format!(
                "接口 {alias} 尚未保存密钥，蜂群模型 {} 暂不可用",
                profile.id
            ));
        }
        profile_items.push(json!({
            "id": profile.id,
            "interface": profile.interface_id,
            "model": profile.model,
            "base_url": profile.base_url,
            "protocol": profile.protocol,
            "vendor": profile.vendor,
            "reasoning": profile.reasoning,
            "api_key_env": profile.api_key_env,
            "vision": profile.vision,
            "has_key": secret_value.is_some(),
        }));
    }
    if let Some((idx, secret)) = &first_vendor
        && let Some(profile) = profiles.get(*idx)
        && let Some(iface) = find_interface(models, &profile.interface_id)
        && let Ok(items) = swarm_desired(iface, secret)
    {
        for item in items {
            if !desired.iter().any(|d| d.key == item.key) {
                desired.push(item);
            }
        }
    }

    let mut changed_keys = Vec::new();
    for item in &desired {
        if doc.set(item.key, &item.value) {
            changed_keys.push(item.key.to_string());
        }
    }
    let previous = managed_keys(models, "swarm");
    let mut new_managed: Vec<String> = Vec::new();
    for item in &desired {
        if !new_managed.iter().any(|k| k == item.key) {
            new_managed.push(item.key.to_string());
        }
    }
    let mut removed_keys = Vec::new();
    for old in &previous {
        if !new_managed.iter().any(|k| k == old) && doc.remove(old) {
            changed_keys.push(old.clone());
            removed_keys.push(old.clone());
        }
    }

    let ccb_models = json!({
        "schema": "ccb-swarm-models/1",
        "profiles": profiles.iter().map(swarm_profile_json).collect::<Vec<_>>(),
        "specs": specs.clone(),
        "coordinator": coordinator.clone(),
        "max_models": specs.len(),
        "updated_ms": stamp,
    });
    let ccb_path = layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json");
    if let Some(parent) = ccb_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建蜂群配置目录 {}：{e}", plain(parent)))?;
    }
    let ccb_bytes = serde_json::to_vec_pretty(&ccb_models)?;
    atomic(&ccb_path, &ccb_bytes)?;

    if let Some(parent) = env.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建环境目录 {}：{e}", plain(parent)))?;
    }
    let backup: Option<PathBuf> = match &before_text {
        Some(text) => {
            let path = backup_path(&env, stamp);
            fs::write(&path, text.as_bytes())
                .map_err(|e| format!("无法写入备份 {}：{e}", plain(&path)))?;
            rotate_backups(&env, MAX_BACKUPS)?;
            Some(path)
        }
        None => None,
    };
    replace_file(&env, doc.render().as_bytes())?;

    if let Some(obj) = models.as_object_mut() {
        let managed = obj
            .entry("managed_env".to_string())
            .or_insert_with(|| json!({}));
        if !managed.is_object() {
            *managed = json!({});
        }
        if let Some(map) = managed.as_object_mut() {
            map.insert("swarm".to_string(), json!(new_managed));
        }
    }
    write_models(layout, models)?;

    Ok(json!({
        "ok": true,
        "applied": true,
        "skipped": false,
        "restart_required": true,
        "restart_note": SWARM_RESTART_NOTE,
        "models_file": plain(&ccb_path),
        "env_path": plain(&env),
        "backup": backup.as_ref().map(|p| json!(plain(p))).unwrap_or(Value::Null),
        "profiles": profile_items,
        "specs": specs,
        "coordinator": coordinator,
        "max_models": specs.len(),
        "models_count": specs.len(),
        "missing_secret": missing_secret,
        "removed_keys": removed_keys,
        "changed": changed_keys,
        "warnings": warnings.clone(),
    }))
}

/// 仅用于让 Desired.key 持有静态 str：把 profile 的密钥 env 名映射到静态字符串常量。
/// `CCB_MODEL_KEY_M<n>` 的 n 最多 12，直接按表取；异常值回退为固定前缀（不会静默丢密钥）。
fn leaked_key_name(api_key_env: &str) -> &'static str {
    const NAMES: [&str; 13] = [
        "CCB_MODEL_KEY_M1",
        "CCB_MODEL_KEY_M2",
        "CCB_MODEL_KEY_M3",
        "CCB_MODEL_KEY_M4",
        "CCB_MODEL_KEY_M5",
        "CCB_MODEL_KEY_M6",
        "CCB_MODEL_KEY_M7",
        "CCB_MODEL_KEY_M8",
        "CCB_MODEL_KEY_M9",
        "CCB_MODEL_KEY_M10",
        "CCB_MODEL_KEY_M11",
        "CCB_MODEL_KEY_M12",
        "CCB_MODEL_KEY_MC",
    ];
    for name in NAMES {
        if name == api_key_env {
            return name;
        }
    }
    "CCB_MODEL_KEY_M1"
}

fn apply_btfly_bindings(
    layout: &Layout,
    secret_dir: &Path,
    models: &mut Value,
    assignments: &Value,
    stamp: u64,
    warnings: &mut Vec<String>,
) -> Result<Value> {
    let empty = Vec::new();
    let profiles = assignments["btfly"]["profiles"]
        .as_array()
        .unwrap_or(&empty);
    if profiles.is_empty() {
        return Ok(json!({
            "ok": true,
            "applied": false,
            "skipped": true,
            "reason": "尚未配置 BTFLy 档位",
            "restart_required": false,
            "profiles": [],
            "missing_secret": [],
            "reasoning_supported": false,
            "reasoning_note": BTFLY_REASONING_NOTE,
        }));
    }
    let default_name = profiles
        .iter()
        .find(|p| p["default"].as_bool() == Some(true))
        .or_else(|| profiles.first())
        .and_then(|p| p["name"].as_str())
        .unwrap_or("default")
        .to_string();
    let env = env_path(layout, "btfly")?;
    let before_text = load_env_text(&env)?;
    let base_text = match &before_text {
        Some(text) => text.clone(),
        None => match fs::read_to_string(example_path(&env)) {
            Ok(text) => {
                warnings
                    .push("当前没有 BTFLy .env，将在首次应用时从 .env.example 生成".to_string());
                text
            }
            Err(_) => String::new(),
        },
    };
    let mut doc = EnvDoc::parse(&base_text);
    let previous = managed_keys(models, "btfly");
    let external_detected =
        doc.has_key("CTF_MODELS") && !previous.iter().any(|k| k == "CTF_MODELS");
    let discovered_profiles: Vec<String> = if external_detected {
        doc.get("CTF_MODELS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    if external_detected {
        warnings.push(format!(
            "检测到外部手写的多模型配置（CTF_MODELS={}），已先备份原 .env 并覆盖",
            discovered_profiles.join(",")
        ));
    }

    let names: Vec<String> = profiles
        .iter()
        .map(|p| p["name"].as_str().unwrap_or("").to_string())
        .collect();
    let mut desired: Vec<Desired> = vec![
        Desired {
            key: "CTF_MODELS",
            value: names.join(","),
            secret: false,
        },
        Desired {
            key: "CTF_DEFAULT_MODEL",
            value: default_name.clone(),
            secret: false,
        },
    ];
    let mut missing_secret: Vec<String> = Vec::new();
    let mut profile_items = Vec::new();
    let mut dynamic: Vec<(String, String)> = Vec::new();
    let mut managed_names: Vec<String> = desired.iter().map(|d| d.key.to_string()).collect();
    let mut missing_key_vars: Vec<String> = Vec::new();
    let mut default_secret: Option<String> = None;
    for profile in profiles {
        let name = profile["name"].as_str().unwrap_or("");
        let iface_id = profile["interface"].as_str().unwrap_or("");
        let model = profile["model"].as_str().unwrap_or("");
        let images = profile["supports_images"].as_bool().unwrap_or(false);
        let iface = find_interface(models, iface_id)
            .ok_or_else(|| format!("BTFLy 绑定引用的接口不存在：{iface_id}"))?;
        let base_url = iface.get("base_url").and_then(Value::as_str).unwrap_or("");
        let upper = name.to_ascii_uppercase();
        let key_env = format!("CTF_MODEL_{upper}_API_KEY");
        let base_env = format!("CTF_MODEL_{upper}_BASE_URL");
        let id_env = format!("CTF_MODEL_{upper}_ID");
        let img_env = format!("CTF_MODEL_{upper}_SUPPORTS_IMAGES");
        let has_secret = secret_exists(secret_dir, iface_id);
        let mut secret_value: Option<String> = None;
        if has_secret {
            let secret = read_secret(secret_dir, iface_id)
                .map_err(|e| format!("接口 {iface_id} 的密钥无法读取：{e}"))?;
            secret_value = Some(secret.clone());
        } else {
            missing_secret.push(iface_id.to_string());
            missing_key_vars.push(key_env.clone());
            let alias = iface
                .get("alias")
                .and_then(Value::as_str)
                .unwrap_or(iface_id);
            warnings.push(format!(
                "接口 {alias} 尚未保存密钥，BTFLy 档位 {name} 暂不可用"
            ));
        }
        dynamic.push((base_env.clone(), base_url.to_string()));
        dynamic.push((id_env.clone(), model.to_string()));
        dynamic.push((
            img_env.clone(),
            if images { "true" } else { "false" }.to_string(),
        ));
        managed_names.push(base_env);
        managed_names.push(id_env);
        managed_names.push(img_env);
        if let Some(secret) = &secret_value {
            dynamic.push((key_env.clone(), secret.clone()));
            managed_names.push(key_env.clone());
        }
        if name == default_name {
            default_secret = secret_value.clone();
        }
        profile_items.push(json!({
            "name": name,
            "interface": iface_id,
            "model": model,
            "supports_images": images,
            "default": profile["default"].as_bool() == Some(true),
            "api_key_env": key_env,
            "has_key": secret_value.is_some(),
        }));
    }
    // 默认档位镜像到旧单模型键
    let default_profile = profiles
        .iter()
        .find(|p| p["name"].as_str() == Some(default_name.as_str()))
        .or_else(|| profiles.first());
    if let Some(profile) = default_profile {
        let iface_id = profile["interface"].as_str().unwrap_or("");
        let model = profile["model"].as_str().unwrap_or("");
        let images = profile["supports_images"].as_bool().unwrap_or(false);
        let iface = find_interface(models, iface_id)
            .ok_or_else(|| format!("BTFLy 绑定引用的接口不存在：{iface_id}"))?;
        let base_url = iface.get("base_url").and_then(Value::as_str).unwrap_or("");
        desired.push(Desired {
            key: "CTF_UPSTREAM_MODEL_BASE_URL",
            value: base_url.to_string(),
            secret: false,
        });
        desired.push(Desired {
            key: "CTF_MODEL_ID",
            value: model.to_string(),
            secret: false,
        });
        desired.push(Desired {
            key: "CTF_MODEL_SUPPORTS_IMAGES",
            value: if images { "true" } else { "false" }.to_string(),
            secret: false,
        });
        for key in [
            "CTF_UPSTREAM_MODEL_BASE_URL",
            "CTF_MODEL_ID",
            "CTF_MODEL_SUPPORTS_IMAGES",
        ] {
            managed_names.push(key.to_string());
        }
        if default_secret.is_some() {
            managed_names.push("CTF_UPSTREAM_MODEL_API_KEY".to_string());
        } else {
            missing_key_vars.push("CTF_UPSTREAM_MODEL_API_KEY".to_string());
        }
    }
    let need_include_usage = !doc.has_key("CTF_MODEL_INCLUDE_STREAM_USAGE");
    if need_include_usage {
        doc.set("CTF_MODEL_INCLUDE_STREAM_USAGE", "true");
        managed_names.push("CTF_MODEL_INCLUDE_STREAM_USAGE".to_string());
    } else if previous
        .iter()
        .any(|k| k == "CTF_MODEL_INCLUDE_STREAM_USAGE")
    {
        managed_names.push("CTF_MODEL_INCLUDE_STREAM_USAGE".to_string());
    }

    let mut changed_keys: Vec<String> = Vec::new();
    for item in &desired {
        if doc.set(item.key, &item.value) {
            changed_keys.push(item.key.to_string());
        }
    }
    for (key, value) in &dynamic {
        if doc.set(key, value) {
            changed_keys.push(key.clone());
        }
    }
    if let Some(secret) = &default_secret
        && doc.set("CTF_UPSTREAM_MODEL_API_KEY", secret)
    {
        changed_keys.push("CTF_UPSTREAM_MODEL_API_KEY".to_string());
    }
    for key in &missing_key_vars {
        if doc.remove(key) {
            changed_keys.push(key.clone());
        }
    }
    let mut new_managed: Vec<String> = Vec::new();
    for key in &managed_names {
        if !new_managed.contains(key) {
            new_managed.push(key.clone());
        }
    }
    let mut removed_keys = Vec::new();
    for old in &previous {
        if !new_managed.iter().any(|k| k == old) && doc.remove(old) {
            changed_keys.push(old.clone());
            removed_keys.push(old.clone());
        }
    }

    if let Some(parent) = env.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建环境目录 {}：{e}", plain(parent)))?;
    }
    let backup: Option<PathBuf> = match &before_text {
        Some(text) => {
            let path = backup_path(&env, stamp);
            fs::write(&path, text.as_bytes())
                .map_err(|e| format!("无法写入备份 {}：{e}", plain(&path)))?;
            rotate_backups(&env, MAX_BACKUPS)?;
            Some(path)
        }
        None => None,
    };
    replace_file(&env, doc.render().as_bytes())?;

    let backup_plain = backup
        .as_ref()
        .map(|p| json!(plain(p)))
        .unwrap_or(Value::Null);
    if let Some(obj) = models.as_object_mut() {
        let managed = obj
            .entry("managed_env".to_string())
            .or_insert_with(|| json!({}));
        if !managed.is_object() {
            *managed = json!({});
        }
        if let Some(map) = managed.as_object_mut() {
            map.insert("btfly".to_string(), json!(new_managed));
        }
        let apps = obj.entry("apps".to_string()).or_insert_with(|| json!({}));
        if let Some(apps_map) = apps.as_object_mut() {
            let entry = apps_map
                .entry("btfly".to_string())
                .or_insert_with(default_app);
            if let Some(rec) = entry.as_object_mut() {
                rec.insert("last_backup".to_string(), backup_plain.clone());
                rec.insert(
                    "interface".to_string(),
                    json!(
                        default_profile
                            .and_then(|p| p["interface"].as_str())
                            .unwrap_or("")
                    ),
                );
                rec.insert(
                    "model".to_string(),
                    json!(
                        default_profile
                            .and_then(|p| p["model"].as_str())
                            .unwrap_or("")
                    ),
                );
            }
        }
    }
    write_models(layout, models)?;

    Ok(json!({
        "ok": true,
        "applied": true,
        "skipped": false,
        "restart_required": true,
        "restart_note": BTFLY_RESTART_NOTE,
        "env_path": plain(&env),
        "backup": backup_plain,
        "profiles": profile_items,
        "default": default_name,
        "ctf_models": names,
        "legacy_mirrored": true,
        "external_multi_model_detected": external_detected,
        "discovered_profiles": discovered_profiles,
        "missing_secret": missing_secret,
        "removed_keys": removed_keys,
        "changed": changed_keys,
        "reasoning_supported": false,
        "reasoning_note": BTFLY_REASONING_NOTE,
        "warnings": warnings.clone(),
    }))
}

struct ApplyOutcome {
    results: Value,
    warnings: Vec<String>,
}

fn apply_bindings(
    layout: &Layout,
    secret_dir: &Path,
    models: &mut Value,
    assignments: &Value,
) -> Result<ApplyOutcome> {
    let stamp = now();
    let mut warnings: Vec<String> = Vec::new();

    let mut roles = Map::new();
    let mut any_console = false;
    for role in CONSOLE_ROLES {
        let cfg = &assignments["console"][role];
        let binding = console_role_binding(secret_dir, models, cfg);
        if binding["configured"] == true {
            any_console = true;
        }
        roles.insert(role.to_string(), binding);
    }
    let console_result = json!({
        "ok": true,
        "applied": true,
        "restart_required": false,
        "configured": any_console,
        "roles": Value::Object(roles),
        "note": "中控台读取 models.json 中的绑定，无需写入外部文件，下次调用即生效",
    });

    let swarm_result = apply_swarm_bindings(
        layout,
        secret_dir,
        models,
        assignments,
        stamp,
        &mut warnings,
    )?;
    let btfly_result = apply_btfly_bindings(
        layout,
        secret_dir,
        models,
        assignments,
        stamp,
        &mut warnings,
    )?;
    Ok(ApplyOutcome {
        results: json!({
            "console": console_result,
            "swarm": swarm_result,
            "btfly": btfly_result,
        }),
        warnings,
    })
}

fn swarm_bindings_status(
    layout: &Layout,
    secret_dir: &Path,
    models: &Value,
    assignments: &Value,
) -> Value {
    let rows = assignments["swarm"]["models"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let configured = !rows.is_empty();
    if !configured {
        return json!({
            "configured": false,
            "specs": [],
            "models_count": 0,
            "missing_secret": [],
            "applied": false,
            "restart_required": false,
            "restart_note": SWARM_RESTART_NOTE,
            "reasoning_supported": true,
        });
    }
    let (profiles, specs, coordinator) = match build_swarm_profiles(models, assignments) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "configured": true,
                "error": e.to_string(),
                "applied": false,
                "restart_required": true,
                "restart_note": SWARM_RESTART_NOTE,
                "reasoning_supported": true,
            });
        }
    };
    let missing_secret: Vec<String> = profiles
        .iter()
        .filter(|p| !secret_exists(secret_dir, &p.interface_id))
        .map(|p| p.interface_id.clone())
        .collect();
    let ccb_path = layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json");
    let expected_profiles: Vec<Value> = profiles.iter().map(swarm_profile_json).collect();
    let mut structural = false;
    if let Ok(text) = fs::read_to_string(&ccb_path)
        && let Ok(doc) = serde_json::from_str::<Value>(&text)
    {
        structural = doc.get("schema").and_then(Value::as_str) == Some("ccb-swarm-models/1")
            && doc.get("profiles") == Some(&Value::Array(expected_profiles))
            && doc.get("specs") == Some(&json!(specs))
            && doc.get("coordinator") == Some(&coordinator)
            && doc.get("max_models") == Some(&json!(specs.len()));
        if structural
            && let Ok(env) = env_path(layout, "swarm")
            && let Ok(Some(text)) = load_env_text(&env)
        {
            let doc = EnvDoc::parse(&text);
            structural = doc.get("CCB_MODELS_FILE").as_deref() == Some("ccb_models.json")
                && doc.get("SWARM_MODELS").as_deref() == Some(specs.join(",").as_str());
        }
    }
    let applied = structural && missing_secret.is_empty();
    let mut profile_items = Vec::new();
    for p in &profiles {
        profile_items.push(json!({
            "id": p.id,
            "interface": p.interface_id,
            "model": p.model,
            "reasoning": p.reasoning,
            "api_key_env": p.api_key_env,
            "has_key": secret_exists(secret_dir, &p.interface_id),
        }));
    }
    json!({
        "configured": true,
        "profiles": profile_items,
        "specs": specs,
        "models_count": specs.len(),
        "coordinator": coordinator,
        "missing_secret": missing_secret,
        "applied": applied,
        "restart_required": true,
        "restart_note": SWARM_RESTART_NOTE,
        "reasoning_supported": true,
    })
}

fn btfly_bindings_status(
    layout: &Layout,
    secret_dir: &Path,
    models: &Value,
    assignments: &Value,
) -> Value {
    let profiles = assignments["btfly"]["profiles"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let configured = !profiles.is_empty();
    if !configured {
        return json!({
            "configured": false,
            "profiles": [],
            "missing_secret": [],
            "applied": false,
            "restart_required": false,
            "restart_note": BTFLY_RESTART_NOTE,
            "reasoning_supported": false,
            "reasoning_note": BTFLY_REASONING_NOTE,
        });
    }
    let mut missing_secret = Vec::new();
    let mut profile_items = Vec::new();
    let mut expected_ok = true;
    let default_name = profiles
        .iter()
        .find(|p| p["default"].as_bool() == Some(true))
        .or_else(|| profiles.first())
        .and_then(|p| p["name"].as_str())
        .unwrap_or("default")
        .to_string();
    let env_doc: Option<EnvDoc> = env_path(layout, "btfly")
        .ok()
        .and_then(|p| load_env_text(&p).ok().flatten())
        .map(|t| EnvDoc::parse(&t));
    let mut names = Vec::new();
    for profile in &profiles {
        let name = profile["name"].as_str().unwrap_or("");
        let iface_id = profile["interface"].as_str().unwrap_or("");
        let model = profile["model"].as_str().unwrap_or("");
        let images = profile["supports_images"].as_bool().unwrap_or(false);
        let has_secret = secret_exists(secret_dir, iface_id);
        if !has_secret {
            missing_secret.push(iface_id.to_string());
        }
        names.push(name.to_string());
        let upper = name.to_ascii_uppercase();
        if let Some(iface) = find_interface(models, iface_id) {
            let base_url = iface.get("base_url").and_then(Value::as_str).unwrap_or("");
            if let Some(doc) = &env_doc {
                let matches = doc.get(&format!("CTF_MODEL_{upper}_BASE_URL")).as_deref()
                    == Some(base_url)
                    && doc.get(&format!("CTF_MODEL_{upper}_ID")).as_deref() == Some(model)
                    && doc
                        .get(&format!("CTF_MODEL_{upper}_SUPPORTS_IMAGES"))
                        .as_deref()
                        == Some(if images { "true" } else { "false" });
                if !matches {
                    expected_ok = false;
                }
            } else {
                expected_ok = false;
            }
        } else {
            expected_ok = false;
        }
        profile_items.push(json!({
            "name": name,
            "interface": iface_id,
            "model": model,
            "supports_images": images,
            "default": profile["default"].as_bool() == Some(true),
            "has_key": has_secret,
        }));
    }
    let env_structural = match &env_doc {
        Some(doc) => {
            doc.get("CTF_MODELS").as_deref() == Some(names.join(",").as_str())
                && doc.get("CTF_DEFAULT_MODEL").as_deref() == Some(default_name.as_str())
        }
        None => false,
    };
    let applied = env_structural && expected_ok && missing_secret.is_empty();
    json!({
        "configured": true,
        "profiles": profile_items,
        "default": default_name,
        "ctf_models": names,
        "missing_secret": missing_secret,
        "applied": applied,
        "restart_required": true,
        "restart_note": BTFLY_RESTART_NOTE,
        "reasoning_supported": false,
        "reasoning_note": BTFLY_REASONING_NOTE,
    })
}

fn bindings_status_at(
    layout: &Layout,
    secret_dir: &Path,
    models: &Value,
    assignments: &Value,
) -> Value {
    let mut roles = Map::new();
    let mut any_console = false;
    for role in CONSOLE_ROLES {
        let binding = console_role_binding(secret_dir, models, &assignments["console"][role]);
        if binding["configured"] == true {
            any_console = true;
        }
        roles.insert(role.to_string(), binding);
    }
    json!({
        "console": {
            "configured": any_console,
            "roles": Value::Object(roles),
            "reasoning_supported": true,
        },
        "swarm": swarm_bindings_status(layout, secret_dir, models, assignments),
        "btfly": btfly_bindings_status(layout, secret_dir, models, assignments),
    })
}

/// 是否有任何一端的应用分配已配置（中控台任一用途、蜂群模型行、BTFLy 档位）。
fn assignments_configured(assignments: &Value) -> bool {
    if CONSOLE_ROLES.iter().any(|role| {
        assignments["console"][*role]["interface"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    }) {
        return true;
    }
    if assignments["swarm"]["models"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        return true;
    }
    assignments["btfly"]["profiles"]
        .as_array()
        .is_some_and(|profiles| !profiles.is_empty())
}

/// 单个端的同步状态：configured 表示已配置，applied 表示配置已写入且可用（缺密钥视为未完成）。
fn app_sync_state(bindings: &Value, app: &str) -> Value {
    if app == "console" {
        let roles = &bindings["console"]["roles"];
        let mut configured = false;
        let mut ready = true;
        let mut missing: Vec<String> = Vec::new();
        for role in CONSOLE_ROLES {
            if roles[role]["configured"] == true {
                configured = true;
                if roles[role]["has_secret"] != true {
                    ready = false;
                    missing.push(role.to_string());
                }
            }
        }
        return json!({
            "configured": configured,
            "applied": configured && ready,
            "missing_secret": missing,
        });
    }
    let configured = bindings[app]["configured"] == true;
    let applied = configured && bindings[app]["applied"] == true;
    let missing = bindings[app]
        .get("missing_secret")
        .cloned()
        .unwrap_or_else(|| json!([]));
    json!({
        "configured": configured,
        "applied": applied,
        "missing_secret": missing,
    })
}

/// 汇总三端同步状态；state 取值 unconfigured / synced / partial / pending。
fn binding_sync_info(bindings: &Value) -> Value {
    let console = app_sync_state(bindings, "console");
    let swarm = app_sync_state(bindings, "swarm");
    let btfly = app_sync_state(bindings, "btfly");
    let console_cfg = console["configured"] == true;
    let swarm_cfg = swarm["configured"] == true;
    let btfly_cfg = btfly["configured"] == true;
    let any_configured = console_cfg || swarm_cfg || btfly_cfg;
    let console_ok = !console_cfg || console["applied"] == true;
    let swarm_ok = !swarm_cfg || swarm["applied"] == true;
    let btfly_ok = !btfly_cfg || btfly["applied"] == true;
    let all_ok = console_ok && swarm_ok && btfly_ok;
    let any_applied =
        console["applied"] == true || swarm["applied"] == true || btfly["applied"] == true;
    let state = if !any_configured {
        "unconfigured"
    } else if all_ok {
        "synced"
    } else if any_applied {
        "partial"
    } else {
        "pending"
    };
    json!({
        "configured": any_configured,
        "synced": any_configured && all_ok,
        "state": state,
        "apps": {"console": console, "swarm": swarm, "btfly": btfly},
    })
}

/// 接口档案/密钥变更后自动同步已配置的应用分配（写入 swarm .env + ccb_models.json + BTFLy .env）。
/// 未配置任何分配时跳过；同步失败如实返回 ok=false/synced=false，不伪造成功。
fn auto_sync_bindings(
    layout: &Layout,
    secret_dir: &Path,
    models: &mut Value,
    reason: &str,
) -> Value {
    // 仅当配置里已有显式保存的应用分配时自动同步；旧版单端（仅 apps）流程保持原状，
    // 由 models-apply 的 sync 字段给出真实同步状态。
    if models
        .get("assignments")
        .and_then(Value::as_object)
        .is_none()
    {
        return json!({
            "attempted": false,
            "ok": true,
            "synced": false,
            "skipped": true,
            "state": "legacy",
            "reason": "未保存应用分配（旧版单端配置），无需联动同步",
            "warnings": [],
        });
    }
    let assignments = resolve_assignments(models);
    if !assignments_configured(&assignments) {
        return json!({
            "attempted": false,
            "ok": true,
            "synced": false,
            "skipped": true,
            "state": "unconfigured",
            "reason": "尚未配置应用分配，无需同步",
            "warnings": [],
        });
    }
    let mut next = models.clone();
    match apply_bindings(layout, secret_dir, &mut next, &assignments) {
        Ok(outcome) => {
            *models = next;
            let status = bindings_status_at(layout, secret_dir, models, &assignments);
            let sync = binding_sync_info(&status);
            json!({
                "attempted": true,
                "ok": true,
                "synced": sync["synced"],
                "state": sync["state"],
                "apps": sync["apps"],
                "reason": reason,
                "results": outcome.results,
                "warnings": outcome.warnings,
                "status": status,
            })
        }
        Err(err) => json!({
            "attempted": true,
            "ok": false,
            "synced": false,
            "state": "error",
            "reason": reason,
            "error": err.to_string(),
            "warnings": [],
        }),
    }
}

/// 旧版单端 apply 的选择是否与当前应用分配一致（无保存 assignments 时回退旧 apps 推导）。
fn assignments_reflect_legacy_apply(
    assignments: &Value,
    app: &str,
    interface_id: &str,
    model: &str,
) -> bool {
    match app {
        "console" => CONSOLE_ROLES.iter().any(|role| {
            let cfg = &assignments["console"][*role];
            cfg["interface"].as_str() == Some(interface_id) && cfg["model"].as_str() == Some(model)
        }),
        "swarm" => assignments["swarm"]["models"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["backend"].as_str() == Some("api")
                        && row["enabled"].as_bool() != Some(false)
                        && row["interface"].as_str() == Some(interface_id)
                        && row["model"].as_str() == Some(model)
                })
            }),
        "btfly" => assignments["btfly"]["profiles"]
            .as_array()
            .is_some_and(|profiles| {
                profiles.iter().any(|profile| {
                    profile["interface"].as_str() == Some(interface_id)
                        && profile["model"].as_str() == Some(model)
                })
            }),
        _ => false,
    }
}

/// models-apply（旧版单端保存）的明确同步状态：env 是否一致、是否反映到应用分配、
/// 环境依赖 ccb_models.json/CTF_MODELS 时绑定是否已对齐。
fn legacy_apply_sync(
    layout: &Layout,
    secret_dir: &Path,
    models: &Value,
    app: &str,
    interface_id: &str,
    model: &str,
    status: &Value,
) -> Value {
    let state = status["state"].as_str().unwrap_or("");
    let assignments = resolve_assignments(models);
    let reflected = assignments_reflect_legacy_apply(&assignments, app, interface_id, model);
    let configured = assignments_configured(&assignments);
    if app == "console" {
        let synced = reflected && matches!(state, "saved" | "verified");
        let warnings: Vec<String> = if configured && !reflected {
            vec![
                "中控台已保存旧版连接，但「应用分配」中的用途配置与本次选择不同；请在「应用分配」重新保存以统一"
                    .to_string(),
            ]
        } else {
            Vec::new()
        };
        return json!({
            "app": "console",
            "env_path": Value::Null,
            "env_written": false,
            "status": state,
            "assignments_reflected": reflected,
            "bindings_applied": true,
            "requires_ccb_models": false,
            "synced": synced,
            "warnings": warnings,
        });
    }
    let env = env_path(layout, app).ok();
    let env_exists = env.as_ref().is_some_and(|path| path.is_file());
    let env_ok = state != "changed" && env_exists;
    let env_doc = env
        .as_ref()
        .and_then(|path| load_env_text(path).ok().flatten())
        .map(|text| EnvDoc::parse(&text));
    let bindings = bindings_status_at(layout, secret_dir, models, &assignments);
    let bindings_applied = bindings[app]["applied"] == true;
    let requires_bindings = match app {
        "swarm" => env_doc
            .as_ref()
            .is_some_and(|doc| doc.get("CCB_MODELS_FILE").as_deref() == Some("ccb_models.json")),
        "btfly" => env_doc
            .as_ref()
            .is_some_and(|doc| doc.has_key("CTF_MODELS")),
        _ => false,
    };
    let synced = env_ok && reflected && (!requires_bindings || bindings_applied);
    let mut warnings: Vec<String> = Vec::new();
    if !env_ok {
        warnings.push("写入后状态与环境文件不一致，请检查 .env 是否被外部修改".to_string());
    }
    if configured && !reflected {
        warnings.push(
            "本次按旧版单端方式保存，未更新「应用分配」配置；请在「应用分配」重新保存/应用以同步"
                .to_string(),
        );
    } else if env_ok && requires_bindings && !bindings_applied {
        warnings.push(
            "当前环境使用 ccb_models.json/多档位配置，但绑定尚未对齐；请重新应用分配".to_string(),
        );
    }
    json!({
        "app": app,
        "env_path": env.as_ref().map(|path| json!(plain(path))).unwrap_or(Value::Null),
        "env_written": true,
        "status": state,
        "assignments_reflected": reflected,
        "bindings_applied": bindings_applied,
        "requires_ccb_models": requires_bindings,
        "synced": synced,
        "warnings": warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-models-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ccb-models-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    /// 临时安装布局：exe 位于 `<tmp>/02-Control/app`，install_root=`<tmp>`，data_root=`<tmp>/02-Control`。
    struct Fx {
        t: Temp,
        layout: Layout,
        secret_dir: PathBuf,
    }

    impl Fx {
        fn new() -> Self {
            let t = Temp::new();
            let exe = t
                .path()
                .join("02-Control")
                .join("app")
                .join("ccb-desktop.exe");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            let layout = Layout::resolve_with(&exe, None);
            assert_eq!(layout.install_root(), t.path());
            assert_eq!(layout.data_root(), t.path().join("02-Control").as_path());
            let secret_dir = t.path().join("secrets");
            Self {
                t,
                layout,
                secret_dir,
            }
        }
        fn op(&self, op: &str, args: &[&str]) -> Result<Value> {
            let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            request_at(&self.layout, &self.secret_dir, op, &owned)
        }
        fn env(&self, app: &str) -> PathBuf {
            env_path(&self.layout, app).unwrap()
        }
        fn write_env(&self, app: &str, text: &str) {
            let path = self.env(app);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
        fn read_env(&self, app: &str) -> String {
            fs::read_to_string(self.env(app)).unwrap()
        }
        fn save(&self, iface: Value) -> Value {
            self.op("models-save-interface", &[&iface.to_string()])
                .unwrap()["interface"]
                .clone()
        }
        fn backups(&self, app: &str) -> Vec<String> {
            let env = self.env(app);
            let dir = env.parent().unwrap();
            let prefix = format!("{}.ccb-backup-", env.file_name().unwrap().to_string_lossy());
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with(&prefix))
                .collect();
            names.sort();
            names
        }
    }

    fn iface(alias: &str, vendor: &str, base_url: &str) -> Value {
        json!({
            "id": "",
            "alias": alias,
            "vendor": vendor,
            "protocol": "openai-chat",
            "base_url": base_url,
            "account": "个人账户",
            "group": "默认",
            "enabled": true,
            "models": [
                {"id": "deepseek-chat", "label": "DeepSeek Chat", "tags": ["chat"], "favorite": true}
            ],
            "notes": ""
        })
    }

    #[test]
    fn env_doc_preserves_comments_blank_unknown_and_crlf() {
        let original = "# 顶部注释\r\n\r\nOPENAI_API_KEY=placeholder-value\r\n# 中间注释\r\nUNKNOWN_KEY=keep me\r\nEMPTY=\r\n";
        let mut doc = EnvDoc::parse(original);
        assert!(doc.set("OPENAI_API_KEY", "sk-real"));
        assert!(doc.set("NEW_KEY", "v1"));
        let out = doc.render();
        assert_eq!(
            out,
            "# 顶部注释\r\n\r\nOPENAI_API_KEY=sk-real\r\n# 中间注释\r\nUNKNOWN_KEY=keep me\r\nEMPTY=\r\nNEW_KEY=v1\r\n"
        );
        assert_eq!(doc.get("EMPTY"), Some(String::new()));
        assert!(doc.has_key("EMPTY"));
        assert!(!doc.has_key("MISSING"));
        // 原值未变时不报告改动
        let mut again = EnvDoc::parse(&out);
        assert!(!again.set("OPENAI_API_KEY", "sk-real"));
        assert_eq!(again.render(), out);

        // LF 文件保持 LF
        let mut lf = EnvDoc::parse("# c\nA=1\n");
        assert!(lf.set("B", "2"));
        assert_eq!(lf.render(), "# c\nA=1\nB=2\n");
        // 无尾换行时先补换行再追加
        let mut no_nl = EnvDoc::parse("A=1");
        assert!(no_nl.set("B", "2"));
        assert_eq!(no_nl.render(), "A=1\nB=2\n");
        // 空文件
        let mut empty = EnvDoc::parse("");
        assert!(empty.set("K", "V"));
        assert_eq!(empty.render(), "K=V\n");
        // 注释行与未知键不被误认成键值
        assert_eq!(parse_pair("# A=1"), None);
        assert_eq!(parse_pair(""), None);
        assert_eq!(parse_pair("   "), None);
        assert_eq!(parse_pair("export A=1"), Some(("A".into(), "1".into())));
        assert_eq!(
            parse_pair("A=\"quoted\""),
            Some(("A".into(), "quoted".into()))
        );
    }

    #[test]
    fn placeholder_detection_matches_contract() {
        for bad in [
            "replace-with-your-key",
            "REPLACE-WITH-KEY",
            "sk-...",
            "sk-ant-...",
            "your-api-key",
            "your_openai_key",
            "ctfd_your_token",
        ] {
            assert!(is_placeholder(bad), "{bad} 应识别为占位符");
        }
        for ok in [
            "sk-test-123456",
            "sk-ant-api03-abcdef",
            "https://ctfd.example.com",
            "real-value",
            "",
        ] {
            assert!(!is_placeholder(ok), "{ok} 不应识别为占位符");
        }
    }

    #[test]
    fn vendor_key_mapping_covers_all_vendors() {
        const EXPECTED: &[(&str, &[&str])] = &[
            ("anthropic", &["ANTHROPIC_API_KEY"]),
            ("openai", &["OPENAI_API_KEY"]),
            ("deepseek", &["OPENAI_API_KEY"]),
            ("minimax", &["OPENAI_API_KEY"]),
            ("glm", &["OPENAI_API_KEY"]),
            ("openrouter", &["OPENAI_API_KEY"]),
            ("self-hosted", &["OPENAI_API_KEY"]),
            ("custom", &["OPENAI_API_KEY"]),
            ("google", &["GEMINI_API_KEY"]),
            ("azure", &["AZURE_OPENAI_ENDPOINT", "AZURE_OPENAI_API_KEY"]),
            ("zen", &["OPENCODE_ZEN_API_KEY"]),
            ("bedrock", &["AWS_BEARER_TOKEN"]),
        ];
        assert_eq!(EXPECTED.len(), VENDORS.len());
        for vendor in VENDORS {
            assert!(
                EXPECTED.iter().any(|(v, _)| v == &vendor),
                "缺少厂商映射 {vendor}"
            );
        }
        for (vendor, keys) in EXPECTED {
            assert_eq!(swarm_vendor_keys(vendor), Some(*keys), "{vendor}");
            let desired = swarm_desired(
                &json!({"vendor": vendor, "base_url": "https://x.example.com"}),
                "sk-s",
            )
            .unwrap();
            let got: Vec<&str> = desired.iter().map(|d| d.key).collect();
            assert_eq!(&got[..], *keys, "{vendor}");
        }
        assert_eq!(swarm_vendor_keys("nope"), None);
        assert!(swarm_desired(&json!({"vendor": "nope"}), "k").is_err());

        // azure：endpoint=base_url 明文、key=secret 密钥
        let azure = swarm_desired(
            &json!({"vendor": "azure", "base_url": "https://x.openai.azure.com/openai"}),
            "sk-secret",
        )
        .unwrap();
        assert_eq!(azure[0].key, "AZURE_OPENAI_ENDPOINT");
        assert_eq!(azure[0].value, "https://x.openai.azure.com/openai");
        assert!(!azure[0].secret);
        assert_eq!(azure[1].key, "AZURE_OPENAI_API_KEY");
        assert_eq!(azure[1].value, "sk-secret");
        assert!(azure[1].secret);

        // zen / bedrock
        let zen = swarm_desired(
            &json!({"vendor": "zen", "base_url": "https://opencode.ai/zen/v1"}),
            "k",
        )
        .unwrap();
        assert_eq!(zen[0].key, "OPENCODE_ZEN_API_KEY");
        assert_eq!(zen[0].value, "k");
        let bedrock = swarm_desired(
            &json!({"vendor": "bedrock", "base_url": "https://bedrock.aws"}),
            "k",
        )
        .unwrap();
        assert_eq!(bedrock[0].key, "AWS_BEARER_TOKEN");
        assert_eq!(bedrock[0].value, "k");

        // btfly：include_stream_usage 只在缺失时补；supports_images 显式设置
        let iface = json!({
            "vendor": "deepseek",
            "base_url": "https://api.deepseek.com/v1",
            "models": [{"id": "m1", "supports_images": true}, {"id": "m2"}]
        });
        let doc = EnvDoc::parse("CTF_MODEL_INCLUDE_STREAM_USAGE=false\n");
        let d = btfly_desired(&iface, "m1", "sk-s", &doc);
        let keys: Vec<&str> = d.iter().map(|x| x.key).collect();
        assert_eq!(
            keys,
            [
                "CTF_UPSTREAM_MODEL_BASE_URL",
                "CTF_UPSTREAM_MODEL_API_KEY",
                "CTF_MODEL_ID",
                "CTF_MODEL_SUPPORTS_IMAGES"
            ]
        );
        assert_eq!(d[0].value, "https://api.deepseek.com/v1");
        assert_eq!(d[1].value, "sk-s");
        assert!(d[1].secret);
        assert_eq!(d[2].value, "m1");
        assert_eq!(d[3].value, "true");
        let d2 = btfly_desired(&iface, "m2", "sk-s", &doc);
        assert_eq!(d2[3].value, "false");
        let empty = EnvDoc::parse("");
        let d3 = btfly_desired(&iface, "m1", "sk-s", &empty);
        let keys3: Vec<&str> = d3.iter().map(|x| x.key).collect();
        assert_eq!(
            keys3,
            [
                "CTF_UPSTREAM_MODEL_BASE_URL",
                "CTF_UPSTREAM_MODEL_API_KEY",
                "CTF_MODEL_ID",
                "CTF_MODEL_INCLUDE_STREAM_USAGE",
                "CTF_MODEL_SUPPORTS_IMAGES"
            ]
        );
        assert_eq!(d3[3].value, "true");
    }

    #[test]
    fn info_default_shape_and_unknown_fields_preserved() {
        let fx = Fx::new();
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["schema"], "ccb-models/1");
        assert_eq!(info["interfaces"], json!([]));
        assert_eq!(info["apps"]["swarm"]["interface"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["model"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["saved_ms"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["last_check"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(info["apps"]["swarm"]["status"]["label"], "未配置");
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "unconfigured");
        let swarm_env = plain(&fx.t.path().join("01-Swarm").join("extension").join(".env"));
        assert_eq!(info["files"]["swarm_env"]["path"], json!(swarm_env));
        assert_eq!(info["files"]["swarm_env"]["exists"], false);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], false);
        assert_eq!(info["files"]["swarm_env"]["placeholder"], false);
        let btfly_env = plain(&fx.t.path().join("03-BTFly").join("config").join(".env"));
        assert_eq!(info["files"]["btfly_env"]["path"], json!(btfly_env));
        assert_eq!(info["files"]["btfly_env"]["exists"], false);

        // 未知顶层字段、未知 apps 字段与未知 app 键在保存接口后仍保留
        let mut raw = read_models(&fx.layout);
        raw["x_top"] = json!({"a": 1});
        raw["apps"]["swarm"]["x_app"] = json!("keep");
        raw["apps"]["custom"] = json!({"interface": null});
        write_models(&fx.layout, &raw).unwrap();
        fx.save(iface("extra-alias", "openai", "https://api.openai.com/v1"));
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(models_path(&fx.layout)).unwrap()).unwrap();
        assert_eq!(stored["schema"], "ccb-models/1");
        assert_eq!(stored["x_top"], json!({"a": 1}));
        assert_eq!(stored["apps"]["swarm"]["x_app"], "keep");
        assert_eq!(stored["apps"]["custom"], json!({"interface": null}));
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["x_app"], "keep");
        assert_eq!(info["apps"]["custom"], json!({"interface": null}));
    }

    #[test]
    fn save_interface_validates_and_generates_id() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("int-") && id.len() == 12, "{id}");
        assert!(id[4..].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(saved["has_secret"], false);
        assert_eq!(saved["account"], "个人账户");
        assert_eq!(saved["group"], "默认");
        assert_eq!(saved["enabled"], true);
        assert!(saved["updated_ms"].as_u64().unwrap() > 0);

        // alias 重复（含大小写不同的等价写法）
        for dup in ["deepseek-main", "DeepSeek-Main"] {
            let err = fx
                .op(
                    "models-save-interface",
                    &[&iface(dup, "openai", "https://api.openai.com/v1").to_string()],
                )
                .unwrap_err();
            assert!(err.to_string().contains("别名"), "{err}");
        }
        // alias 非法
        let long = "a".repeat(33);
        for bad in [
            "A",
            "Upper",
            "a",
            "1",
            "-x",
            "_x",
            "has space",
            "中文别名",
            long.as_str(),
        ] {
            let mut v = iface("ok-alias", "openai", "https://api.openai.com/v1");
            v["alias"] = json!(bad);
            assert!(
                fx.op("models-save-interface", &[&v.to_string()]).is_err(),
                "alias {bad} 应被拒绝"
            );
        }
        // alias 合法形式
        for good in ["a1", "a_b-9", "deepseek_main"] {
            let mut v = iface(good, "openai", "https://api.openai.com/v1");
            v["id"] = json!("");
            let saved = fx.save(v);
            assert_eq!(saved["alias"], good);
        }

        // base_url 校验
        let local = fx.save(iface(
            "http-local",
            "self-hosted",
            "http://127.0.0.1:11434/v1",
        ));
        assert_eq!(local["base_url"], "http://127.0.0.1:11434/v1");
        let ok_localhost = fx.save(iface(
            "http-localhost",
            "self-hosted",
            "http://localhost:8080/v1",
        ));
        assert_eq!(ok_localhost["base_url"], "http://localhost:8080/v1");
        let mut v = iface("bad-url", "openai", "https://api.openai.com/v1");
        for bad in [
            "http://example.com/v1",
            "ftp://127.0.0.1/x",
            "api.openai.com/v1",
            "https://",
            "https://exa mple.com",
            "https://example.com/v1 x",
        ] {
            v["base_url"] = json!(bad);
            assert!(
                fx.op("models-save-interface", &[&v.to_string()]).is_err(),
                "base_url {bad} 应被拒绝"
            );
        }
        let too_long = format!("https://example.com/{}", "a".repeat(700));
        assert!(too_long.chars().count() > 700);
        v["base_url"] = json!(too_long);
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());

        // vendor / protocol
        let mut v = iface("bad-vendor", "nope", "https://x.example.com");
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
        v["vendor"] = json!("openai");
        v["protocol"] = json!("weird");
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
        v["protocol"] = json!("responses");
        let saved = fx.save(v);
        assert_eq!(saved["protocol"], "responses");
        let mut v = iface("no-protocol", "openai", "https://api.openai.com/v1");
        v["protocol"] = Value::Null;
        assert_eq!(fx.save(v)["protocol"], "unknown");

        // 未知字段保留；客户端传 has_secret 不生效
        let mut v = iface("with-extra", "openai", "https://api.openai.com/v1");
        v["has_secret"] = json!(true);
        v["x_extra"] = json!({"keep": [1, 2, 3]});
        let saved = fx.save(v);
        assert_eq!(saved["has_secret"], false);
        assert_eq!(saved["x_extra"], json!({"keep": [1, 2, 3]}));
        let info = fx.op("models-info", &[]).unwrap();
        let found = info["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["alias"] == "with-extra")
            .unwrap()
            .clone();
        assert_eq!(found["has_secret"], false);
        assert_eq!(found["x_extra"]["keep"][0], 1);

        // 更新已有接口：保留 id 与未知字段
        let id = saved["id"].as_str().unwrap().to_string();
        let mut upd = saved.clone();
        upd["notes"] = json!("改备注");
        upd["x_extra"] = json!({"keep": [9]});
        let updated = fx.save(upd);
        assert_eq!(updated["id"], json!(id));
        assert_eq!(updated["notes"], "改备注");
        assert_eq!(updated["x_extra"], json!({"keep": [9]}));

        // 不存在的 id 编辑 / 结构错误
        let mut ghost = iface("ghost-iface", "openai", "https://api.openai.com/v1");
        ghost["id"] = json!("int-ffffffff");
        assert!(
            fx.op("models-save-interface", &[&ghost.to_string()])
                .is_err()
        );
        assert!(fx.op("models-save-interface", &["not json"]).is_err());
        assert!(fx.op("models-save-interface", &["[]"]).is_err());

        // 模型项校验
        let mut v = iface("bad-models", "openai", "https://api.openai.com/v1");
        v["models"] = json!("nope");
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
        v["models"] = json!([{"id": ""}]);
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
        v["models"] = json!([{"id": "m1"}, {"id": "m1"}]);
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
        v["models"] = json!([{"id": "m1", "supports_images": "yes"}]);
        assert!(fx.op("models-save-interface", &[&v.to_string()]).is_err());
    }

    #[test]
    fn secret_dpapi_roundtrip_validate_and_clear() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        // 未保存密钥时 apply / preview 报错
        let err = fx
            .op(
                "models-apply",
                &["swarm", &id, "claude-sdk/claude-opus-4-6/medium"],
            )
            .unwrap_err();
        assert_eq!(err.to_string(), "接口 deepseek-main 尚未保存密钥");
        let err = fx
            .op("models-preview-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap_err();
        assert!(err.to_string().contains("尚未保存密钥"), "{err}");

        // 校验
        assert!(fx.op("models-set-secret", &[&id, ""]).is_err());
        assert!(fx.op("models-set-secret", &[&id, "sk-has space"]).is_err());
        assert!(fx.op("models-set-secret", &[&id, "sk-a\nb"]).is_err());
        assert!(fx.op("models-set-secret", &[&id, "sk-a\tb"]).is_err());
        assert!(
            fx.op("models-set-secret", &[&id, &"k".repeat(4097)])
                .is_err()
        );
        assert!(
            fx.op("models-set-secret", &["int-00000000", "sk-test"])
                .is_err()
        );
        assert!(fx.op("models-set-secret", &["bad id", "sk-test"]).is_err());

        // 保存：返回不回显密钥，密文落盘且可经 DPAPI 还原
        let res = fx
            .op("models-set-secret", &[&id, "sk-test-123456"])
            .unwrap();
        assert_eq!(res, json!({"ok": true, "has_secret": true}));
        assert!(!res.to_string().contains("sk-test-123456"));
        let file = fx.secret_dir.join(format!("{id}.bin"));
        assert!(file.is_file());
        let blob = fs::read(&file).unwrap();
        assert!(!blob.windows(6).any(|w| w == b"sk-tes"));
        let plain_bytes = ccb_win_platform::unprotect(&blob).unwrap();
        assert_eq!(String::from_utf8(plain_bytes).unwrap(), "sk-test-123456");
        assert_eq!(read_secret(&fx.secret_dir, &id).unwrap(), "sk-test-123456");
        // 无残留临时文件
        let leftovers = fs::read_dir(&fx.secret_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("ccb-tmp"))
            .count();
        assert_eq!(leftovers, 0);

        // has_secret 由密文存在性推导，不信任 JSON 手写值
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["interfaces"][0]["has_secret"], true);
        fs::remove_file(&file).unwrap();
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["interfaces"][0]["has_secret"], false);
        let mut raw = read_models(&fx.layout);
        raw["interfaces"][0]["has_secret"] = json!(true);
        write_models(&fx.layout, &raw).unwrap();
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["interfaces"][0]["has_secret"], false);

        // 清除密钥
        fx.op("models-set-secret", &[&id, "sk-test-2"]).unwrap();
        assert!(file.is_file());
        let res = fx.op("models-clear-secret", &[&id]).unwrap();
        assert_eq!(res, json!({"ok": true, "has_secret": false}));
        assert!(!file.exists());
        assert_eq!(
            fx.op("models-clear-secret", &[&id]).unwrap(),
            json!({"ok": true, "has_secret": false})
        );
        assert!(fx.op("models-clear-secret", &["int-00000000"]).is_err());
        let stored = read_models(&fx.layout);
        assert_eq!(stored["interfaces"][0]["has_secret"], false);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["interfaces"][0]["has_secret"], false);
    }

    #[test]
    fn copy_interface_keeps_fields_but_drops_secret() {
        let fx = Fx::new();
        let mut src = iface("deepseek-main", "deepseek", "https://api.deepseek.com/v1");
        src["x_extra"] = json!({"k": 1});
        let saved = fx.save(src);
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-copy"]).unwrap();

        let mut copy = saved.clone();
        copy["id"] = json!("");
        copy["alias"] = json!("deepseek-copy");
        let copied = fx.save(copy);
        let copy_id = copied["id"].as_str().unwrap().to_string();
        assert_ne!(copy_id, id);
        assert_eq!(copied["alias"], "deepseek-copy");
        assert_eq!(copied["has_secret"], false);
        assert_eq!(copied["x_extra"], json!({"k": 1}));
        assert_eq!(copied["base_url"], saved["base_url"]);
        assert_eq!(copied["models"], saved["models"]);
        assert_eq!(copied["vendor"], saved["vendor"]);
        assert!(!fx.secret_dir.join(format!("{copy_id}.bin")).exists());
        assert!(fx.secret_dir.join(format!("{id}.bin")).exists());

        let info = fx.op("models-info", &[]).unwrap();
        let rows = info["interfaces"].as_array().unwrap();
        let original = rows.iter().find(|r| r["id"] == json!(id)).unwrap();
        assert_eq!(original["has_secret"], true);
        let clone_row = rows.iter().find(|r| r["id"] == json!(copy_id)).unwrap();
        assert_eq!(clone_row["has_secret"], false);
    }

    #[test]
    fn delete_interface_rejects_referenced_and_removes_secret() {
        let fx = Fx::new();
        let a = fx.save(iface(
            "used-iface",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let a_id = a["id"].as_str().unwrap().to_string();
        let b = fx.save(iface("free-iface", "openai", "https://api.openai.com/v1"));
        let b_id = b["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&a_id, "sk-test-a"]).unwrap();
        fx.op("models-set-secret", &[&b_id, "sk-test-b"]).unwrap();

        // 仅被蜂群引用
        fx.op("models-apply", &["swarm", &a_id, "codex/gpt-5.4"])
            .unwrap();
        let err = fx.op("models-delete-interface", &[&a_id]).unwrap_err();
        assert!(err.to_string().contains("蜂群"), "{err}");
        assert!(!err.to_string().contains("BTFly"), "{err}");

        // 两端都引用时列出全部受影响端
        fx.op("models-apply", &["btfly", &a_id, "deepseek-chat"])
            .unwrap();
        let err = fx.op("models-delete-interface", &[&a_id]).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("蜂群") && text.contains("BTFly"), "{text}");

        // 未被引用可删除，同时删除密文；被引用者的密文不受影响
        let res = fx.op("models-delete-interface", &[&b_id]).unwrap();
        assert_eq!(res, json!({"ok": true}));
        assert!(!fx.secret_dir.join(format!("{b_id}.bin")).exists());
        assert!(fx.secret_dir.join(format!("{a_id}.bin")).exists());
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["interfaces"].as_array().unwrap().len(), 1);
        assert!(fx.op("models-delete-interface", &["int-00000000"]).is_err());
        assert!(fx.op("models-delete-interface", &["bad id"]).is_err());
    }

    #[test]
    fn preview_apply_reports_masked_changes_without_writing() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-preview"])
            .unwrap();
        let env_before =
            "# 蜂群配置\nOPENAI_API_KEY=replace-with-your-key\nCTFD_URL=https://ctf.example.com\n";
        fx.write_env("swarm", env_before);

        let preview = fx
            .op("models-preview-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(preview["app"], "swarm");
        assert_eq!(preview["env_path"], json!(plain(&fx.env("swarm"))));
        assert_eq!(preview["exists"], true);
        assert_eq!(preview["unknown_lines_kept"], true);
        assert_eq!(preview["model"], "codex/gpt-5.4");
        let changes = preview["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["key"], "OPENAI_API_KEY");
        assert_eq!(changes[0]["before"], "占位/空");
        assert_eq!(changes[0]["after"], "来自接口 deepseek-main 的密钥(***)");
        assert!(!preview.to_string().contains("sk-test-preview"));
        assert!(
            preview["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("--models"))
        );
        // 只读：env 未变、无备份、无 models 记录变化
        assert_eq!(fx.read_env("swarm"), env_before);
        assert!(fx.backups("swarm").is_empty());
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["interface"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["saved_ms"], Value::Null);
        assert_eq!(info["files"]["swarm_env"]["placeholder"], true);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], false);

        // 已配置密钥时 before 显示 已配置(***)
        let preview = fx
            .op("models-preview-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        fx.write_env("swarm", "OPENAI_API_KEY=sk-old-real\n");
        let preview2 = fx
            .op("models-preview-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(preview["changes"][0]["before"], "占位/空");
        assert_eq!(preview2["changes"][0]["before"], "已配置(***)");

        // btfly：多模型块警告、include_stream_usage 已存在则不列出
        fx.write_env(
            "btfly",
            "# btfly\nCTF_MODELS=block\nCTF_MODEL_INCLUDE_STREAM_USAGE=false\n",
        );
        let preview = fx
            .op("models-preview-apply", &["btfly", &id, "deepseek-chat"])
            .unwrap();
        let keys: Vec<&str> = preview["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            [
                "CTF_UPSTREAM_MODEL_BASE_URL",
                "CTF_UPSTREAM_MODEL_API_KEY",
                "CTF_MODEL_ID",
                "CTF_MODEL_SUPPORTS_IMAGES"
            ]
        );
        assert!(
            preview["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("CTF_MODELS"))
        );
        assert_eq!(
            preview["changes"][0]["after"],
            "https://api.deepseek.com/v1"
        );
        assert_eq!(preview["changes"][3]["after"], "false");

        // 参数校验
        assert!(fx.op("models-preview-apply", &["nope", &id, "m"]).is_err());
        assert!(fx.op("models-preview-apply", &["btfly", &id, " "]).is_err());
        assert!(
            fx.op("models-preview-apply", &["btfly", &id, "has space"])
                .is_err()
        );
        assert!(
            fx.op("models-preview-apply", &["swarm", "int-00000000", "m"])
                .is_err()
        );
        let other = fx.save(iface("noskey", "openai", "https://api.openai.com/v1"));
        let oid = other["id"].as_str().unwrap().to_string();
        let err = fx
            .op("models-preview-apply", &["swarm", &oid, "m"])
            .unwrap_err();
        assert!(err.to_string().contains("尚未保存密钥"), "{err}");
    }

    #[test]
    fn apply_swarm_tracks_status_and_chained_undo() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-apply"]).unwrap();
        let btfly_before = "# btfly\nSOME_UNKNOWN=1\n";
        fx.write_env("btfly", btfly_before);

        // 首次保存：没有 .env → 新生成、无备份
        let applied = fx
            .op(
                "models-apply",
                &["swarm", &id, "claude-sdk/claude-opus-4-6/medium"],
            )
            .unwrap();
        assert_eq!(applied["ok"], true);
        assert_eq!(applied["changed"], json!(["OPENAI_API_KEY"]));
        assert_eq!(applied["backup"], Value::Null);
        assert_eq!(applied["status"]["state"], "saved");
        assert_eq!(applied["status"]["label"], "已保存待验证");
        assert!(!applied.to_string().contains("sk-test-apply"));
        assert_eq!(fx.read_env("swarm"), "OPENAI_API_KEY=sk-test-apply\n");
        assert_eq!(fx.read_env("btfly"), btfly_before);

        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["files"]["swarm_env"]["exists"], true);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], true);
        assert_eq!(info["files"]["swarm_env"]["placeholder"], false);
        let swarm = &info["apps"]["swarm"];
        assert_eq!(swarm["interface"], json!(id));
        assert_eq!(swarm["model"], "claude-sdk/claude-opus-4-6/medium");
        assert!(swarm["saved_ms"].as_u64().unwrap() > 0);
        assert_eq!(swarm["last_check"], Value::Null);
        assert_eq!(swarm["status"]["state"], "saved");
        assert_eq!(swarm["status"]["checked_ms"], Value::Null);
        assert_eq!(
            swarm["status"]["detail"],
            json!(format!("已写入 {}", plain(&fx.env("swarm"))))
        );
        // 另一端不受影响
        assert_eq!(info["apps"]["btfly"]["interface"], Value::Null);
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "unconfigured");
        assert_eq!(fx.read_env("btfly"), btfly_before);

        // 第二次保存（同内容）：已有 env → 产生备份，内容未变 → changed 为空
        let first_env = fx.read_env("swarm");
        let applied2 = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        let backup = applied2["backup"].as_str().unwrap().to_string();
        assert!(Path::new(&backup).is_file());
        assert_eq!(fs::read_to_string(&backup).unwrap(), first_env);
        assert_eq!(applied2["changed"], json!([]));
        assert_eq!(applied2["status"]["state"], "saved");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["model"], "codex/gpt-5.4");

        // 撤销一次：env 恢复为备份内容，apps 回滚到上一次保存状态
        let undone = fx.op("models-undo", &["swarm"]).unwrap();
        assert_eq!(undone, json!({"ok": true}));
        assert_eq!(fx.read_env("swarm"), first_env);
        assert_eq!(fx.read_env("btfly"), btfly_before);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(
            info["apps"]["swarm"]["model"],
            "claude-sdk/claude-opus-4-6/medium"
        );
        assert_eq!(info["apps"]["swarm"]["interface"], json!(id));
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "saved");
        assert!(info["apps"]["swarm"]["saved_ms"].as_u64().unwrap() > 0);

        // 再撤销：回到首次保存之前（原无 .env → 删除生成的文件，apps 清空）
        fx.op("models-undo", &["swarm"]).unwrap();
        assert!(!fx.env("swarm").exists());
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["interface"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["model"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["saved_ms"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(fx.read_env("btfly"), btfly_before);

        // 没有更多可撤销
        let err = fx.op("models-undo", &["swarm"]).unwrap_err();
        assert_eq!(err.to_string(), "没有可撤销的保存");
    }

    #[test]
    fn apply_preserves_comments_crlf_and_undo_restores_exact_bytes() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-new"]).unwrap();
        let original = "# 顶部注释\r\nOPENAI_API_KEY=old-value\r\n# 未知键\r\nCTFD_URL=https://ctf.example.com\r\nCTFD_TOKEN=ctfd_keep\r\n";
        fx.write_env("swarm", original);

        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["changed"], json!(["OPENAI_API_KEY"]));
        let backup = applied["backup"].as_str().unwrap().to_string();
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        let next = fx.read_env("swarm");
        assert_eq!(
            next,
            "# 顶部注释\r\nOPENAI_API_KEY=sk-test-new\r\n# 未知键\r\nCTFD_URL=https://ctf.example.com\r\nCTFD_TOKEN=ctfd_keep\r\n"
        );
        assert!(next.contains("\r\n"));
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "saved");
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], true);
        assert_eq!(info["files"]["swarm_env"]["placeholder"], false);

        // 撤销：字节级恢复原文件
        fx.op("models-undo", &["swarm"]).unwrap();
        assert_eq!(fx.read_env("swarm"), original);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["interface"], Value::Null);
        assert_eq!(info["apps"]["swarm"]["saved_ms"], Value::Null);
        // 外部有真实凭据但未关联接口 → changed
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "changed");
        assert_eq!(
            info["apps"]["swarm"]["status"]["label"],
            "配置已在外部修改，待重新读取/保存"
        );
    }

    #[test]
    fn apply_btfly_writes_single_model_keys_and_keeps_other_content() {
        let fx = Fx::new();
        let mut v = iface("btfly-main", "deepseek", "https://api.deepseek.com/v1");
        v["models"] = json!([
            {"id": "deepseek-chat", "label": "DeepSeek Chat", "tags": ["chat"], "favorite": true},
            {"id": "deepseek-vl", "label": "DeepSeek VL", "tags": ["vision"], "favorite": false, "supports_images": true}
        ]);
        let saved = fx.save(v);
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-btfly"]).unwrap();
        let original = "# BTFly 配置\nCTF_MODELS=deepseek-chat,deepseek-vl\nCTF_MODEL_INCLUDE_STREAM_USAGE=false\nUNKNOWN=1\n# 末尾注释\n";
        fx.write_env("btfly", original);

        let applied = fx
            .op("models-apply", &["btfly", &id, "deepseek-vl"])
            .unwrap();
        let mut keys: Vec<String> = applied["changed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "CTF_MODEL_ID",
                "CTF_MODEL_SUPPORTS_IMAGES",
                "CTF_UPSTREAM_MODEL_API_KEY",
                "CTF_UPSTREAM_MODEL_BASE_URL"
            ]
        );
        let text = fx.read_env("btfly");
        assert!(text.starts_with("# BTFly 配置\nCTF_MODELS=deepseek-chat,deepseek-vl\nCTF_MODEL_INCLUDE_STREAM_USAGE=false\nUNKNOWN=1\n# 末尾注释\n"));
        assert!(text.contains("CTF_UPSTREAM_MODEL_BASE_URL=https://api.deepseek.com/v1\n"));
        assert!(text.contains("CTF_UPSTREAM_MODEL_API_KEY=sk-test-btfly\n"));
        assert!(text.contains("CTF_MODEL_ID=deepseek-vl\n"));
        assert!(text.contains("CTF_MODEL_SUPPORTS_IMAGES=true\n"));
        assert!(text.ends_with("CTF_MODEL_ID=deepseek-vl\nCTF_MODEL_SUPPORTS_IMAGES=true\n"));
        assert!(!text.contains("CTF_MODEL_INCLUDE_STREAM_USAGE=true"));
        // 蜂群 env 未生成
        assert!(!fx.env("swarm").exists());
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "saved");
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(info["files"]["btfly_env"]["exists"], true);
        assert_eq!(info["files"]["btfly_env"]["has_model_config"], true);
        assert_eq!(info["files"]["btfly_env"]["placeholder"], false);

        // 切换模型：只改 model 与 supports_images（false）
        let backup = applied["backup"].as_str().unwrap().to_string();
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        let applied2 = fx
            .op("models-apply", &["btfly", &id, "deepseek-chat"])
            .unwrap();
        let mut keys2: Vec<String> = applied2["changed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        keys2.sort();
        assert_eq!(keys2, ["CTF_MODEL_ID", "CTF_MODEL_SUPPORTS_IMAGES"]);
        let text2 = fx.read_env("btfly");
        assert!(text2.contains("CTF_MODEL_ID=deepseek-chat\n"));
        assert!(text2.contains("CTF_MODEL_SUPPORTS_IMAGES=false\n"));
        assert!(text2.contains("CTF_MODELS=deepseek-chat,deepseek-vl\n"));
        assert!(text2.contains("CTF_MODEL_INCLUDE_STREAM_USAGE=false\n"));

        // 外部改动 env 后状态变为 changed；撤销恢复最近备份
        fx.write_env(
            "btfly",
            &text2.replace(
                "https://api.deepseek.com/v1",
                "https://other.example.com/v1",
            ),
        );
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "changed");
        fx.op("models-undo", &["btfly"]).unwrap();
        assert_eq!(fx.read_env("btfly"), text);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["btfly"]["model"], "deepseek-vl");
        // 再撤销回到原始 env 与未配置状态
        fx.op("models-undo", &["btfly"]).unwrap();
        assert_eq!(fx.read_env("btfly"), original);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["btfly"]["interface"], Value::Null);
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "unconfigured");
        assert!(fx.op("models-undo", &["btfly"]).is_err());
    }

    #[test]
    fn backup_rotation_keeps_latest_three() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-rotate"])
            .unwrap();
        let dir = fx.env("swarm").parent().unwrap().to_path_buf();
        let mut expected = Vec::new();
        for i in 1..=5 {
            let content = format!("OPENAI_API_KEY=sk-old-{i}\nUNKNOWN_{i}=x\n");
            fx.write_env("swarm", &content);
            fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
                .unwrap();
            expected.push(content);
        }
        let names = fx.backups("swarm");
        assert_eq!(names.len(), 3, "{names:?}");
        for (name, content) in names.iter().zip(expected[2..].iter()) {
            assert_eq!(&fs::read_to_string(dir.join(name)).unwrap(), content);
        }
        // 逆序：最新备份对应最后一次写入前的 env
        let newest = names.last().unwrap();
        assert_eq!(fs::read_to_string(dir.join(newest)).unwrap(), expected[4]);
        // 其它文件（.env 自身、临时文件、example）不被当作备份
        assert!(
            fx.read_env("swarm")
                .contains("OPENAI_API_KEY=sk-test-rotate")
        );
        assert!(
            fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().contains("ccb-tmp"))
        );
    }

    #[test]
    fn status_derivation_covers_all_states() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-status"])
            .unwrap();
        let status = |app: &str| fx.op("models-status", &[app]).unwrap();
        assert_eq!(status("swarm")["state"], "unconfigured");
        assert_eq!(status("swarm")["label"], "未配置");
        assert_eq!(status("swarm")["checked_ms"], Value::Null);

        // .env 存在但全是占位符 → 仍 unconfigured；files.placeholder=true
        fx.write_env("swarm", "OPENAI_API_KEY=sk-...\n");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(info["files"]["swarm_env"]["placeholder"], true);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], false);

        // apply → saved
        fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "saved");
        assert_eq!(st["label"], "已保存待验证");
        assert_eq!(st["checked_ms"], Value::Null);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["files"]["swarm_env"]["placeholder"], false);

        // last_check 通过且接口/模型一致 → verified
        let mut models = read_models(&fx.layout);
        models["apps"]["swarm"]["last_check"] = json!({"ok": true, "interface": id, "model": "codex/gpt-5.4", "checked_ms": 9_999_999_999_999u64});
        write_models(&fx.layout, &models).unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "verified");
        assert_eq!(st["label"], "已验证");
        assert_eq!(st["checked_ms"], json!(9_999_999_999_999u64));
        // 内联在 models-info 中同样可见
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "verified");

        // last_check 对应旧模型 → 回到 saved
        models["apps"]["swarm"]["last_check"] =
            json!({"ok": true, "interface": id, "model": "old/model", "checked_ms": 1});
        write_models(&fx.layout, &models).unwrap();
        assert_eq!(status("swarm")["state"], "saved");

        // last_check 失败 → failed
        models["apps"]["swarm"]["last_check"] = json!({"ok": false, "interface": id, "model": "codex/gpt-5.4", "class": "network", "detail": "连接超时", "checked_ms": 9_999_999_999_999u64});
        write_models(&fx.layout, &models).unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "failed");
        assert_eq!(st["label"], "上次检查失败：network");
        let detail = st["detail"].as_str().unwrap();
        assert!(detail.contains("连接超时"));
        assert!(detail.contains("网络错误"));
        assert_eq!(st["checked_ms"], 9_999_999_999_999u64);

        // 恢复一致的 last_check 后再看外部修改（否则上一轮 ok=false 会优先显示 failed）
        models["apps"]["swarm"]["last_check"] = Value::Null;
        write_models(&fx.layout, &models).unwrap();
        assert_eq!(status("swarm")["state"], "saved");

        // 外部修改 env（删键 / 占位 / 删除文件）→ changed；仅换密钥值不逐字比对，仍为 saved
        fx.write_env("swarm", "OPENAI_API_KEY=rotated-value\n");
        assert_eq!(status("swarm")["state"], "saved");
        fx.write_env("swarm", "OTHER_KEY=1\n");
        let st = status("swarm");
        assert_eq!(st["state"], "changed");
        assert_eq!(st["label"], "配置已在外部修改，待重新读取/保存");
        assert!(st["detail"].as_str().unwrap().contains("缺少"));
        fx.write_env("swarm", "OPENAI_API_KEY=replace-with-key\n");
        let st = status("swarm");
        assert_eq!(st["state"], "changed");
        assert!(st["detail"].as_str().unwrap().contains("占位"));
        fs::remove_file(fx.env("swarm")).unwrap();
        assert_eq!(status("swarm")["state"], "changed");

        // 接口被选中但尚未 apply（saved_ms 为空）→ unconfigured
        fx.write_env("swarm", "OPENAI_API_KEY=sk-test-status\n");
        models["apps"]["swarm"]["saved_ms"] = Value::Null;
        write_models(&fx.layout, &models).unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "unconfigured");
        assert_eq!(st["label"], "未配置");

        // 没有接口但 env 有真实配置 → changed
        models["apps"]["swarm"]["interface"] = Value::Null;
        write_models(&fx.layout, &models).unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "changed");
        assert_eq!(st["label"], "配置已在外部修改，待重新读取/保存");

        // 引用不存在的接口 → failed
        models["apps"]["swarm"]["interface"] = json!("int-deadbeef");
        models["apps"]["swarm"]["saved_ms"] = json!(1);
        write_models(&fx.layout, &models).unwrap();
        let st = status("swarm");
        assert_eq!(st["state"], "failed");
        assert!(st["label"].as_str().unwrap().starts_with("上次检查失败："));

        // 未知 app
        assert!(fx.op("models-status", &["other"]).is_err());
    }

    #[test]
    fn status_checks_azure_two_keys_and_btfly_model_match() {
        let fx = Fx::new();
        let azure = fx.save(iface(
            "azure-main",
            "azure",
            "https://x.openai.azure.com/openai",
        ));
        let aid = azure["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&aid, "sk-test-azure"])
            .unwrap();
        fx.op("models-apply", &["swarm", &aid, "azure/gpt-4o"])
            .unwrap();
        let text = fx.read_env("swarm");
        assert_eq!(
            text,
            "AZURE_OPENAI_ENDPOINT=https://x.openai.azure.com/openai\nAZURE_OPENAI_API_KEY=sk-test-azure\n"
        );
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "saved"
        );
        // endpoint 被外部改动 → changed
        fx.write_env(
            "swarm",
            &text.replace("x.openai.azure.com", "other.openai.azure.com"),
        );
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "changed"
        );
        fx.write_env("swarm", &text);
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "saved"
        );

        // btfly：CTF_MODEL_ID 与 apps 记录不一致 → changed
        fx.op("models-apply", &["btfly", &aid, "gpt-4o-mini"])
            .unwrap();
        assert_eq!(
            fx.op("models-status", &["btfly"]).unwrap()["state"],
            "saved"
        );
        let btext = fx.read_env("btfly");
        fx.write_env(
            "btfly",
            &btext.replace("CTF_MODEL_ID=gpt-4o-mini", "CTF_MODEL_ID=other"),
        );
        assert_eq!(
            fx.op("models-status", &["btfly"]).unwrap()["state"],
            "changed"
        );
        fx.write_env("btfly", &btext);
        assert_eq!(
            fx.op("models-status", &["btfly"]).unwrap()["state"],
            "saved"
        );
    }

    #[test]
    fn first_save_generates_env_from_example_and_keeps_placeholder_flag() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-main",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, "sk-test-example"])
            .unwrap();
        let env = fx.env("swarm");
        fs::create_dir_all(env.parent().unwrap()).unwrap();
        let example = "# 示例 & 注释\nOPENAI_API_KEY=sk-...\nANTHROPIC_API_KEY=replace-with-your-key\nCTFD_URL=https://ctfd.example.com\nUNKNOWN=keep\n";
        fs::write(example_path(&env), example).unwrap();

        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["files"]["swarm_env"]["exists"], false);
        assert_eq!(info["files"]["swarm_env"]["placeholder"], true);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], false);
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");

        let preview = fx
            .op("models-preview-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(preview["exists"], false);
        assert!(
            preview["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains(".env.example"))
        );
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["backup"], Value::Null);
        assert_eq!(applied["changed"], json!(["OPENAI_API_KEY"]));
        let text = fs::read_to_string(&env).unwrap();
        assert!(text.starts_with("# 示例 & 注释\n"));
        assert!(text.contains("OPENAI_API_KEY=sk-test-example\n"));
        assert!(text.contains("ANTHROPIC_API_KEY=replace-with-your-key\n"));
        assert!(text.contains("CTFD_URL=https://ctfd.example.com\n"));
        assert!(text.contains("UNKNOWN=keep\n"));
        assert!(!text.contains("=sk-...\n"));
        // example 本身不被改写
        assert_eq!(fs::read_to_string(example_path(&env)).unwrap(), example);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["files"]["swarm_env"]["exists"], true);
        // 仍残留其它占位符 → placeholder 仍为 true，但已写真实密钥 → has_model_config true
        assert_eq!(info["files"]["swarm_env"]["placeholder"], true);
        assert_eq!(info["files"]["swarm_env"]["has_model_config"], true);
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "saved");
    }

    #[test]
    fn request_dispatch_validates_argument_counts_and_unknown_ops() {
        let fx = Fx::new();
        assert!(fx.op("models-info", &["x"]).is_err());
        assert!(fx.op("models-save-interface", &[]).is_err());
        assert!(fx.op("models-save-interface", &["a", "b"]).is_err());
        assert!(fx.op("models-set-secret", &["a"]).is_err());
        assert!(fx.op("models-delete-interface", &[]).is_err());
        assert!(fx.op("models-clear-secret", &[]).is_err());
        assert!(fx.op("models-preview-apply", &["swarm"]).is_err());
        assert!(fx.op("models-apply", &["swarm"]).is_err());
        assert!(fx.op("models-undo", &[]).is_err());
        assert!(fx.op("models-status", &[]).is_err());
        assert!(fx.op("models-unknown", &[]).is_err());
        assert!(fx.op("models-apply", &["nope", "int-1", "m"]).is_err());
        assert!(fx.op("models-undo", &["nope"]).is_err());
        assert!(fx.op("models-status", &["nope"]).is_err());
        let err = fx.op("models-undo", &["swarm"]).unwrap_err();
        assert_eq!(err.to_string(), "没有可撤销的保存");
        assert!(fx.op("models-check", &[]).is_err());
    }

    enum MockMode {
        Respond { status: u16, body: String },
        Hang { hold_ms: u64 },
    }

    struct Mock {
        port: u16,
        request: std::sync::Arc<std::sync::Mutex<String>>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Mock {
        fn start(mode: MockMode) -> Self {
            use std::io::{Read, Write};
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let request = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            let captured = request.clone();
            let handle = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(1500)));
                    let mut buf = [0u8; 4096];
                    let mut raw: Vec<u8> = Vec::new();
                    let mut head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                    while head_end.is_none() {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                raw.extend_from_slice(&buf[..n]);
                                head_end =
                                    raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                            }
                        }
                    }
                    if let Some(end) = head_end {
                        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                        let content_len = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        while raw.len() < end + content_len {
                            match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => raw.extend_from_slice(&buf[..n]),
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&raw).to_string();
                    *captured.lock().unwrap() = text;
                    match mode {
                        MockMode::Respond { status, body } => {
                            let head = format!(
                                "HTTP/1.1 {status} MOCK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(body.as_bytes());
                            let _ = stream.flush();
                        }
                        MockMode::Hang { hold_ms } => {
                            std::thread::sleep(std::time::Duration::from_millis(hold_ms));
                        }
                    }
                }
            });
            Self {
                port,
                request,
                handle: Some(handle),
            }
        }
        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
        fn request(&self) -> String {
            self.request.lock().unwrap().clone()
        }
    }

    impl Drop for Mock {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    const TEST_SECRET: &str = "sk-test-secret-abc12345";

    fn fx_with_mock(
        vendor: &str,
        alias: &str,
        secret: Option<&str>,
        base_url: &str,
    ) -> (Fx, String) {
        let fx = Fx::new();
        let saved = fx.save(iface(alias, vendor, base_url));
        let id = saved["id"].as_str().unwrap().to_string();
        if let Some(secret) = secret {
            fx.op("models-set-secret", &[&id, secret]).unwrap();
        }
        (fx, id)
    }

    fn check_against(status: u16, body: &str) -> Value {
        let mock = Mock::start(MockMode::Respond {
            status,
            body: body.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-case",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        fx.op("models-check", &[&id]).unwrap()
    }

    #[test]
    fn models_check_ok_counts_models_and_uses_bearer_header() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"m1"},{"id":"m2"},{"id":"m3"}]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-main",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["class"], "ok");
        assert_eq!(v["label"], "连接正常");
        assert_eq!(v["http_status"], 200);
        assert_eq!(v["models_found"], 3);
        assert!(v["latency_ms"].is_u64());
        assert!(v["checked_ms"].is_u64());
        let detail = v["detail"].as_str().unwrap();
        assert!(detail.contains("返回 3 个模型"));
        assert!(detail.chars().count() <= 200);
        assert!(!v.to_string().contains(TEST_SECRET));
        let req = mock.request();
        assert!(req.starts_with("GET /models HTTP/1.1"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer sk-test-secret-abc12345"));

        // {"models":[...]} 与 0 个模型仍为 ok
        let mock2 = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"models":[{"id":"a"},{"name":"b"}]}"#.to_string(),
        });
        let (fx2, id2) = fx_with_mock("openai", "openai-alt", Some(TEST_SECRET), &mock2.base_url());
        let v2 = fx2.op("models-check", &[&id2]).unwrap();
        assert_eq!(v2["class"], "ok");
        assert_eq!(v2["models_found"], 2);

        let mock3 = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[]}"#.to_string(),
        });
        let (fx3, id3) = fx_with_mock(
            "openai",
            "openai-empty",
            Some(TEST_SECRET),
            &mock3.base_url(),
        );
        let v3 = fx3.op("models-check", &[&id3]).unwrap();
        assert_eq!(v3["ok"], true);
        assert_eq!(v3["models_found"], 0);
        assert!(v3["detail"].as_str().unwrap().contains("未返回模型"));
    }

    #[test]
    fn models_check_uses_vendor_auth_headers() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "anthropic",
            "anthropic-main",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        fx.op("models-check", &[&id]).unwrap();
        let req = mock.request().to_ascii_lowercase();
        assert!(req.contains(&format!("x-api-key: {TEST_SECRET}")));
        assert!(req.contains("anthropic-version: 2023-06-01"));
        assert!(!req.contains("authorization:"));

        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock("google", "google-main", Some(TEST_SECRET), &mock.base_url());
        fx.op("models-check", &[&id]).unwrap();
        let req = mock.request().to_ascii_lowercase();
        assert!(req.contains(&format!("x-goog-api-key: {TEST_SECRET}")));
        assert!(!req.contains("authorization:"));

        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock("custom", "custom-main", Some(TEST_SECRET), &mock.base_url());
        fx.op("models-check", &[&id]).unwrap();
        let req = mock.request().to_ascii_lowercase();
        assert!(req.contains(&format!("authorization: bearer {TEST_SECRET}")));
    }

    #[test]
    fn models_check_classifies_http_failures() {
        let cases: &[(u16, &str, &str)] = &[
            (401, r#"{"error":"invalid api key"}"#, "auth"),
            (403, r#"{"error":"forbidden"}"#, "auth"),
            (402, r#"{"error":"payment required"}"#, "quota"),
            (429, r#"{"error":"insufficient quota"}"#, "quota"),
            (
                429,
                r#"{"error":"You exceeded your current balance"}"#,
                "quota",
            ),
            (429, r#"{"error":"too many requests"}"#, "rate_limit"),
            (404, r#"{"error":"not found"}"#, "not_supported"),
            (405, r#"{"error":"method not allowed"}"#, "not_supported"),
            (500, r#"{"error":"internal"}"#, "server"),
            (503, r#"{"error":"unavailable"}"#, "server"),
        ];
        for (status, body, class) in cases {
            let v = check_against(*status, body);
            assert_eq!(v["ok"], false, "{status}");
            assert_eq!(v["class"], *class, "{status} {body}");
            assert_eq!(v["http_status"], *status);
            assert!(v["models_found"].is_null());
            assert!(v["label"].is_string());
            assert!(v["detail"].as_str().unwrap().chars().count() <= 200);
        }
        let v = check_against(200, "not json at all");
        assert_eq!(v["ok"], false);
        assert_eq!(v["class"], "bad_response");
        assert_eq!(v["http_status"], 200);
        let v = check_against(200, r#"{"object":"list"}"#);
        assert_eq!(v["class"], "bad_response");
    }

    #[test]
    fn models_check_redacts_secret_and_truncates_detail() {
        let body = format!(
            r#"{{"error":"invalid key {TEST_SECRET} and stray prefix sk-test- {}"}}"#,
            "x".repeat(400)
        );
        let mock = Mock::start(MockMode::Respond { status: 401, body });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-redact",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = fx.op("models-check", &[&id]).unwrap();
        let detail = v["detail"].as_str().unwrap();
        assert!(!detail.contains(TEST_SECRET));
        assert!(!detail.contains("sk-test-"));
        assert!(detail.contains("***"));
        assert!(detail.chars().count() <= 200, "{}", detail.chars().count());
        let models = read_models(&fx.layout);
        let stored = models["checks"][&id]["detail"].as_str().unwrap();
        assert!(!stored.contains(TEST_SECRET));
        assert!(!stored.contains("sk-test-"));
        assert!(stored.contains("***"));
        assert_eq!(models["checks"][&id]["class"], "auth");
        assert_eq!(models["checks"][&id]["http_status"], 401);
        assert_eq!(models["checks"][&id]["ok"], false);
    }

    #[test]
    fn models_check_times_out_and_reports_network_errors() {
        let mock = Mock::start(MockMode::Hang { hold_ms: 4000 });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-timeout",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = models_check_with_timeout(&fx.layout, &fx.secret_dir, &id, 1000).unwrap();
        assert_eq!(v["class"], "timeout", "{v}");
        assert_eq!(v["ok"], false);
        assert!(v["http_status"].is_null());
        assert!(v["models_found"].is_null());
        assert_eq!(v["label"], "连接超时");
        assert!(v["detail"].as_str().unwrap().contains("请求超时"));

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let fx2 = Fx::new();
        let saved = fx2.save(iface(
            "deepseek-down",
            "deepseek",
            &format!("http://127.0.0.1:{port}"),
        ));
        let id2 = saved["id"].as_str().unwrap().to_string();
        fx2.op("models-set-secret", &[&id2, TEST_SECRET]).unwrap();
        let v = fx2.op("models-check", &[&id2]).unwrap();
        assert_eq!(v["class"], "network");
        assert_eq!(v["ok"], false);
        assert!(v["http_status"].is_null());
    }

    #[test]
    fn models_check_requires_saved_secret_and_known_interface() {
        let fx = Fx::new();
        let saved = fx.save(iface("no-secret", "deepseek", "http://127.0.0.1:9"));
        let id = saved["id"].as_str().unwrap();
        let err = fx.op("models-check", &[id]).unwrap_err();
        assert_eq!(err.to_string(), "接口 no-secret 尚未保存密钥");
        assert!(fx.op("models-check", &["int-00000000"]).is_err());
        assert!(fx.op("models-check", &["bad id"]).is_err());
        assert!(fx.op("models-check", &[]).is_err());
        assert!(fx.op("models-check", &[id, "x"]).is_err());
    }

    #[test]
    fn models_check_persists_and_drives_status_verified_then_saved() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"m1"}]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-flow",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "saved"
        );

        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["ok"], true);
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "verified");
        assert_eq!(info["apps"]["swarm"]["last_check"]["interface"], id);
        assert_eq!(
            info["apps"]["swarm"]["last_check"]["model"],
            "codex/gpt-5.4"
        );
        assert_eq!(info["apps"]["swarm"]["last_check"]["ok"], true);
        let iface_obj = info["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"].as_str() == Some(id.as_str()))
            .unwrap()
            .clone();
        assert_eq!(iface_obj["last_check"]["class"], "ok");
        assert_eq!(iface_obj["last_check"]["models_found"], 1);
        assert_eq!(info["apps"]["btfly"]["last_check"], Value::Null);

        // 再次 apply（接口/密钥未变）→ 带入最近一次通过的检查，保持 verified
        fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        let st = fx.op("models-status", &["swarm"]).unwrap();
        assert_eq!(st["state"], "verified");
        assert_eq!(st["label"], "已验证");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["last_check"]["ok"], true);
        assert_eq!(info["apps"]["swarm"]["last_check"]["interface"], json!(id));
        let iface_obj = info["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"].as_str() == Some(id.as_str()))
            .unwrap()
            .clone();
        assert_eq!(iface_obj["last_check"]["class"], "ok");

        // 失败检查 → failed，detail 带 class 中文名
        let mock_fail = Mock::start(MockMode::Respond {
            status: 401,
            body: r#"{"error":"bad"}"#.to_string(),
        });
        let mut edited = iface_obj;
        edited["base_url"] = json!(mock_fail.base_url());
        fx.save(edited);
        fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["class"], "auth");
        let st = fx.op("models-status", &["swarm"]).unwrap();
        assert_eq!(st["state"], "failed");
        assert_eq!(st["label"], "上次检查失败：auth");
        assert!(st["detail"].as_str().unwrap().contains("认证失败"));
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["last_check"]["class"], "auth");
        assert_eq!(info["apps"]["swarm"]["last_check"]["ok"], false);
    }

    #[test]
    fn parse_models_list_supports_openai_google_and_limits() {
        // OpenAI 式 data[].id：去重保序，name 回退为 id
        let openai = parse_models_list(
            br#"{"object":"list","data":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"},{"id":"gpt-4o"},{"id":"  "},{"id":123}]}"#,
        );
        assert_eq!(
            openai,
            vec![
                json!({"id": "gpt-4o", "name": "gpt-4o"}),
                json!({"id": "gpt-4o-mini", "name": "gpt-4o-mini"}),
            ]
        );

        // Google 式 models[].name：去 models/ 前缀；name=displayName|id
        let google = parse_models_list(
            br#"{"models":[{"name":"models/gemini-2.0-flash","displayName":"Gemini 2.0 Flash"},{"name":"models/gemini-2.5-pro"},{"name":"models/gemini-2.0-flash","displayName":"dup"}]}"#,
        );
        assert_eq!(
            google,
            vec![
                json!({"id": "gemini-2.0-flash", "name": "Gemini 2.0 Flash"}),
                json!({"id": "gemini-2.5-pro", "name": "gemini-2.5-pro"}),
            ]
        );

        // 非数组 / 缺字段 / 空列表 / 非法 JSON / 空响应 → 空数组不报错
        for body in [
            b"".as_slice(),
            b"not json",
            br#"[]"#,
            br#""str""#,
            br#"{"object":"list"}"#,
            br#"{"data":"nope"}"#,
            br#"{"models":{"id":"x"}}"#,
            br#"{"data":[]}"#,
            br#"{"models":[]}"#,
        ] {
            assert_eq!(
                parse_models_list(body),
                Vec::<Value>::new(),
                "{}",
                String::from_utf8_lossy(body)
            );
        }

        // 去重先于截断：前 200 个唯一模型按原顺序返回
        let mut items: Vec<Value> = Vec::new();
        items.push(json!({"id": "m-0"}));
        items.push(json!({"id": "m-0"}));
        for i in 1..260 {
            items.push(json!({"id": format!("m-{i}")}));
        }
        let body = json!({"data": items}).to_string();
        let list = parse_models_list(body.as_bytes());
        assert_eq!(list.len(), MAX_LISTED_MODELS);
        assert_eq!(list[0]["id"], "m-0");
        assert_eq!(list[1]["id"], "m-1");
        assert_eq!(
            list[MAX_LISTED_MODELS - 1]["id"],
            format!("m-{}", MAX_LISTED_MODELS - 1)
        );
        let mut ids: Vec<&str> = list.iter().map(|m| m["id"].as_str().unwrap()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), MAX_LISTED_MODELS);
    }

    #[test]
    fn models_check_returns_model_list_for_variants_and_failures() {
        // OpenAI 式：models 字段去重保序，models_found 保留原始条数
        let v = check_against(200, r#"{"data":[{"id":"m1"},{"id":"m2"},{"id":"m1"}]}"#);
        assert_eq!(v["ok"], true);
        assert_eq!(v["models_found"], 3);
        assert_eq!(
            v["models"],
            json!([
                {"id": "m1", "name": "m1"},
                {"id": "m2", "name": "m2"}
            ])
        );

        // Google 式：models[].name 去 models/ 前缀，name 用 displayName
        let v = check_against(
            200,
            r#"{"models":[{"name":"models/gemini-2.0-flash","displayName":"Gemini 2.0 Flash"},{"name":"models/gemini-2.5-pro"}]}"#,
        );
        assert_eq!(v["ok"], true);
        assert_eq!(v["models_found"], 2);
        assert_eq!(
            v["models"],
            json!([
                {"id": "gemini-2.0-flash", "name": "Gemini 2.0 Flash"},
                {"id": "gemini-2.5-pro", "name": "gemini-2.5-pro"}
            ])
        );

        // 空列表与非数组：models 为空数组
        let v = check_against(200, r#"{"data":[]}"#);
        assert_eq!(v["ok"], true);
        assert_eq!(v["models"], json!([]));
        let v = check_against(200, r#"{"data":"nope"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["class"], "bad_response");
        assert_eq!(v["models"], json!([]));
        let v = check_against(200, "not json at all");
        assert_eq!(v["class"], "bad_response");
        assert_eq!(v["models"], json!([]));

        // 失败响应：models 为空数组，不报错
        let v = check_against(401, r#"{"error":"invalid api key"}"#);
        assert_eq!(v["ok"], false);
        assert_eq!(v["class"], "auth");
        assert_eq!(v["models"], json!([]));

        // 模型清单中的密钥同样脱敏
        let body = format!(
            r#"{{"data":[{{"id":"{TEST_SECRET}-model","displayName":"key {TEST_SECRET}"}}]}}"#
        );
        let mock = Mock::start(MockMode::Respond { status: 200, body });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-model-redact",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = fx.op("models-check", &[&id]).unwrap();
        assert!(!v.to_string().contains(TEST_SECRET), "{v}");
        assert_eq!(v["models"][0]["id"], "***-model");
        assert_eq!(v["models"][0]["name"], "key ***");
    }

    #[test]
    fn apply_after_passing_check_becomes_verified() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"deepseek-chat"},{"id":"deepseek-reasoner"}]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-verified",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(
            v["models"][0],
            json!({"id": "deepseek-chat", "name": "deepseek-chat"})
        );

        let applied = fx
            .op(
                "models-apply",
                &["swarm", &id, "claude-sdk/claude-opus-4-6/medium"],
            )
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");
        assert_eq!(applied["status"]["label"], "已验证");
        let info = fx.op("models-info", &[]).unwrap();
        let rec = &info["apps"]["swarm"];
        assert_eq!(rec["interface"], json!(id));
        assert_eq!(rec["model"], "claude-sdk/claude-opus-4-6/medium");
        assert_eq!(rec["last_check"]["ok"], true);
        assert_eq!(rec["last_check"]["class"], "ok");
        assert_eq!(rec["last_check"]["interface"], json!(id));
        assert_eq!(
            rec["last_check"]["model"],
            "claude-sdk/claude-opus-4-6/medium"
        );
        assert_eq!(rec["last_check"]["checked_ms"], rec["saved_ms"]);
        assert_eq!(rec["status"]["state"], "verified");

        // 只换模型（接口/密钥未变）：仍带入检查 → verified
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["model"], "codex/gpt-5.4");
        assert_eq!(
            info["apps"]["swarm"]["last_check"]["model"],
            "codex/gpt-5.4"
        );
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "verified");
    }

    #[test]
    fn apply_reverts_to_saved_after_interface_or_secret_change() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"m1"}]}"#.to_string(),
        });
        let (fx, id) = fx_with_mock(
            "deepseek",
            "deepseek-resave",
            Some(TEST_SECRET),
            &mock.base_url(),
        );
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["ok"], true);
        let saved_iface = read_models(&fx.layout)["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"].as_str() == Some(id.as_str()))
            .unwrap()
            .clone();

        // 初次 apply：检查通过 → verified
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");

        // 重新保存接口元数据（notes 变化、凭据字段未变）：旧检查仍有效 → verified，apps.last_check 保留
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut edited = saved_iface.clone();
        edited["notes"] = json!("重新保存");
        fx.save(edited);
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");
        assert_eq!(applied["status"]["label"], "已验证");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["last_check"]["ok"], true);
        let iface_obj = info["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"].as_str() == Some(id.as_str()))
            .unwrap()
            .clone();
        assert_eq!(iface_obj["last_check"]["ok"], true);
        assert!(
            iface_obj["updated_ms"].as_u64().unwrap()
                > iface_obj["cred_updated_ms"].as_u64().unwrap()
        );

        // 换 base_url 后未检查 → saved；重新检查通过 → verified
        let mock2 = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"m2"}]}"#.to_string(),
        });
        let mut moved = saved_iface.clone();
        moved["base_url"] = json!(mock2.base_url());
        fx.save(moved);
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "saved");
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["ok"], true);
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");

        // 换密钥：旧检查过期 → saved
        std::thread::sleep(std::time::Duration::from_millis(5));
        fx.op("models-set-secret", &[&id, "sk-other-secret"])
            .unwrap();
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "saved");
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["swarm"]["last_check"], Value::Null);

        // 检查失败：ok=false 不带入 → saved
        let mock_fail = Mock::start(MockMode::Respond {
            status: 401,
            body: r#"{"error":"invalid api key"}"#.to_string(),
        });
        let mut failed = saved_iface.clone();
        failed["base_url"] = json!(mock_fail.base_url());
        fx.save(failed);
        let v = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(v["class"], "auth");
        let applied = fx
            .op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "saved");
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "saved"
        );
    }

    #[test]
    fn clear_app_clears_selection_and_keeps_env_interface_and_secret() {
        let fx = Fx::new();
        let saved = fx.save(iface(
            "deepseek-clear",
            "deepseek",
            "https://api.deepseek.com/v1",
        ));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, TEST_SECRET]).unwrap();
        fx.op("models-apply", &["swarm", &id, "codex/gpt-5.4"])
            .unwrap();
        assert_eq!(
            fx.op("models-status", &["swarm"]).unwrap()["state"],
            "saved"
        );
        let env_text = fx.read_env("swarm");
        let mut raw = read_models(&fx.layout);
        raw["apps"]["swarm"]["x_app"] = json!("keep");
        write_models(&fx.layout, &raw).unwrap();

        let cleared = fx.op("models-clear-app", &["swarm"]).unwrap();
        // 返回与 models-info 同构
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(cleared, info);
        for key in ["schema", "interfaces", "apps", "files"] {
            assert!(cleared.get(key).is_some(), "缺少 {key}");
        }
        let rec = &cleared["apps"]["swarm"];
        assert_eq!(rec["interface"], Value::Null);
        assert_eq!(rec["model"], Value::Null);
        assert_eq!(rec["saved_ms"], Value::Null);
        assert_eq!(rec["last_check"], Value::Null);
        assert_eq!(rec["x_app"], "keep");
        // .env 未动 → 检测到外部配置，状态为 changed；btfly 仍 unconfigured
        assert_eq!(rec["status"]["state"], "changed");
        assert_eq!(cleared["apps"]["btfly"]["status"]["state"], "unconfigured");
        // .env 文件、接口档案与密钥都保留
        assert_eq!(fx.read_env("swarm"), env_text);
        assert_eq!(cleared["interfaces"].as_array().unwrap().len(), 1);
        assert_eq!(cleared["interfaces"][0]["id"], json!(id));
        assert_eq!(cleared["interfaces"][0]["has_secret"], true);
        assert!(fx.secret_dir.join(format!("{id}.bin")).is_file());
        let stored = read_models(&fx.layout);
        assert_eq!(stored["apps"]["swarm"]["interface"], Value::Null);
        assert_eq!(stored["apps"]["swarm"]["model"], Value::Null);
        assert_eq!(stored["apps"]["swarm"]["saved_ms"], Value::Null);
        assert_eq!(stored["apps"]["swarm"]["last_check"], Value::Null);
        assert!(stored["apps"]["swarm"].get("undo").is_none());
        assert!(stored["apps"]["swarm"].get("last_backup").is_none());
        assert_eq!(stored["apps"]["btfly"]["interface"], Value::Null);
        // 幂等
        let again = fx.op("models-clear-app", &["swarm"]).unwrap();
        assert_eq!(again, cleared);
        // 参数校验
        assert!(fx.op("models-clear-app", &[]).is_err());
        assert!(fx.op("models-clear-app", &["swarm", "x"]).is_err());
        assert!(fx.op("models-clear-app", &["nope"]).is_err());
    }

    fn console_connected(
        fx: &Fx,
        alias: &str,
        vendor: &str,
        protocol: &str,
        base_url: &str,
        model: &str,
    ) -> String {
        let mut v = iface(alias, vendor, base_url);
        v["protocol"] = json!(protocol);
        let saved = fx.save(v);
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, TEST_SECRET]).unwrap();
        fx.op("models-apply", &["console", &id, model]).unwrap();
        id
    }

    fn mock_body(req: &str) -> Value {
        let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn console_ai_openai_chat_posts_expected_request_and_returns_text() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"  1. 先处理待复核题目\n2. 检查日志状态  "}}]}"#
                .to_string(),
        });
        let fx = Fx::new();
        let base = format!("{}/", mock.base_url());
        let id = console_connected(
            &fx,
            "console-openai",
            "deepseek",
            "openai-chat",
            &base,
            "deepseek-chat",
        );
        let payload = json!({
            "question": "先做什么？",
            "context": {"contest": {"name": "测试赛"}, "tasks": {"total": 3, "todo_review": 2}}
        });
        let v = fx.op("console-ai", &[&payload.to_string()]).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["text"], "1. 先处理待复核题目\n2. 检查日志状态");
        assert_eq!(v["model"], "deepseek-chat");
        assert_eq!(v["interface"], json!(id));
        assert!(v["elapsed_ms"].is_u64());

        let req = mock.request();
        assert!(req.starts_with("POST /chat/completions HTTP/1.1"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("authorization: bearer {TEST_SECRET}").to_ascii_lowercase()),
            "{req}"
        );
        assert!(lower.contains("content-type: application/json"), "{req}");
        let body_text = req.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(!body_text.contains(TEST_SECRET), "{body_text}");
        let body = mock_body(&req);
        assert_eq!(body["model"], "deepseek-chat");
        assert_eq!(body["stream"], false);
        assert_eq!(body["temperature"], 0.2);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], CONSOLE_SYSTEM_PROMPT);
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("本地调度助手"), "{system}");
        assert!(system.contains("不输出密钥"), "{system}");
        assert_eq!(body["messages"][1]["role"], "user");
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.starts_with("本地赛况摘要（JSON）："), "{user}");
        assert!(user.contains("\"todo_review\":2"), "{user}");
        assert!(user.contains("\n问题：先做什么？"), "{user}");
    }

    #[test]
    fn console_ai_openai_parts_and_default_question() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"choices":[{"message":{"content":[{"type":"text","text":"建议 A"},{"type":"text","text":"建议 B"}]}}]}"#
                .to_string(),
        });
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-parts",
            "custom",
            "custom",
            &mock.base_url(),
            "my-model",
        );
        let v = fx
            .op(
                "console-ai",
                &[&json!({"context": {"tasks": {"total": 1}}}).to_string()],
            )
            .unwrap();
        assert_eq!(v["text"], "建议 A建议 B");
        let req = mock.request();
        assert!(req.starts_with("POST /chat/completions HTTP/1.1"), "{req}");
        let body = mock_body(&req);
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(
            user.ends_with("\n问题：请根据以上赛况给出当前最优先的 3–5 条调度建议。"),
            "{user}"
        );
    }

    #[test]
    fn console_ai_custom_system_replaces_default_prompt() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"{\"say\":\"完成\",\"done\":true,\"actions\":[]}"}}]}"#
                .to_string(),
        });
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-agent",
            "deepseek",
            "openai-chat",
            &mock.base_url(),
            "deepseek-chat",
        );
        let custom = "你是 CCB 中控台本地调度操控 Agent，只输出一个 JSON 对象。";
        let payload = json!({
            "system": custom,
            "question": "第 1 轮：请只输出下一步 JSON 动作。",
            "context": {"step": 1}
        });
        let v = fx.op("console-ai", &[&payload.to_string()]).unwrap();
        assert_eq!(v["ok"], true);
        assert!(v["text"].as_str().unwrap().contains("\"done\":true"));
        let req = mock.request();
        let body = mock_body(&req);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], custom);
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(!system.contains("本地调度助手"), "{system}");
        assert!(!system.contains("不向任何平台自动写入"), "{system}");
        assert_eq!(body["messages"][1]["role"], "user");
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("\"step\":1"), "{user}");
        assert!(
            user.contains("\n问题：第 1 轮：请只输出下一步 JSON 动作。"),
            "{user}"
        );

        // 空 system 回退默认提示；超长或非字符串 system 被拒绝
        let mock_default = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"choices":[{"message":{"content":"默认"}}]}"#.to_string(),
        });
        let fx2 = Fx::new();
        console_connected(
            &fx2,
            "console-default",
            "deepseek",
            "openai-chat",
            &mock_default.base_url(),
            "deepseek-chat",
        );
        fx2.op(
            "console-ai",
            &[&json!({"system": "   ", "context": {}}).to_string()],
        )
        .unwrap();
        let body_default = mock_body(&mock_default.request());
        assert_eq!(
            body_default["messages"][0]["content"],
            CONSOLE_SYSTEM_PROMPT
        );
        let too_long = json!({
            "system": "字".repeat(CONSOLE_AI_MAX_SYSTEM_CHARS + 1),
            "context": {}
        });
        assert!(fx2.op("console-ai", &[&too_long.to_string()]).is_err());
        assert!(
            fx2.op(
                "console-ai",
                &[&json!({"system": 123, "context": {}}).to_string()]
            )
            .is_err()
        );
    }

    #[test]
    fn console_ai_anthropic_happy_path() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"content":[{"type":"text","text":"先处理待复核"},{"type":"text","text":"再检查日志"}]}"#
                .to_string(),
        });
        let fx = Fx::new();
        let id = console_connected(
            &fx,
            "console-anthropic",
            "anthropic",
            "anthropic-messages",
            &mock.base_url(),
            "claude-3-5-sonnet",
        );
        let payload = json!({"question": "", "context": {"tasks": {"total": 1}}});
        let v = fx.op("console-ai", &[&payload.to_string()]).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["text"], "先处理待复核再检查日志");
        assert_eq!(v["model"], "claude-3-5-sonnet");
        assert_eq!(v["interface"], json!(id));

        let req = mock.request();
        assert!(req.starts_with("POST /messages HTTP/1.1"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("x-api-key: {TEST_SECRET}").to_ascii_lowercase()),
            "{req}"
        );
        assert!(lower.contains("anthropic-version: 2023-06-01"), "{req}");
        assert!(!lower.contains("authorization:"), "{req}");
        let body_text = req.split("\r\n\r\n").nth(1).unwrap_or("");
        assert!(!body_text.contains(TEST_SECRET), "{body_text}");
        let body = mock_body(&req);
        assert_eq!(body["model"], "claude-3-5-sonnet");
        assert_eq!(body["max_tokens"], 1200);
        assert_eq!(body["system"], CONSOLE_SYSTEM_PROMPT);
        assert_eq!(body["messages"][0]["role"], "user");
        let user = body["messages"][0]["content"].as_str().unwrap();
        assert!(user.starts_with("本地赛况摘要（JSON）："), "{user}");
        assert!(
            user.ends_with("\n问题：请根据以上赛况给出当前最优先的 3–5 条调度建议。"),
            "{user}"
        );
    }

    #[test]
    fn console_ai_supports_responses_and_google_protocols() {
        assert_eq!(encode_model_path("models/a b?c"), "models/a%20b%3Fc");

        // responses：优先拼接 output[].content[].text
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"output":[{"content":[{"type":"output_text","text":"A"},{"type":"output_text","text":"B"}]}],"output_text":"ignored"}"#
                .to_string(),
        });
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-resp",
            "openai",
            "responses",
            &mock.base_url(),
            "gpt-5",
        );
        let v = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap();
        assert_eq!(v["text"], "AB");
        let req = mock.request();
        assert!(req.starts_with("POST /responses HTTP/1.1"), "{req}");
        let lower = req.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("authorization: bearer {TEST_SECRET}").to_ascii_lowercase()),
            "{req}"
        );
        let body = mock_body(&req);
        assert_eq!(body["model"], "gpt-5");
        assert_eq!(body["input"][0]["role"], "system");
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(
            body["input"][0]["content"][0]["text"],
            CONSOLE_SYSTEM_PROMPT
        );
        assert_eq!(body["input"][1]["role"], "user");
        assert!(
            body["input"][1]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("本地赛况摘要（JSON）：")
        );

        // responses：output 为空时回退 output_text
        let mock_fb = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"output_text":"仅 output_text"}"#.to_string(),
        });
        let fx_fb = Fx::new();
        console_connected(
            &fx_fb,
            "console-resp-fb",
            "openai",
            "responses",
            &mock_fb.base_url(),
            "gpt-5",
        );
        let v = fx_fb
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap();
        assert_eq!(v["text"], "仅 output_text");

        // google：模型名在 URL，x-goog-api-key 认证
        let mock2 = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"candidates":[{"content":{"parts":[{"text":"建议G1"},{"text":"建议G2"}]}}]}"#
                .to_string(),
        });
        let fx2 = Fx::new();
        console_connected(
            &fx2,
            "console-google",
            "google",
            "google",
            &format!("{}/", mock2.base_url()),
            "gemini-2.0-flash",
        );
        let v2 = fx2
            .op(
                "console-ai",
                &[&json!({"context": {"tasks": {"total": 1}}}).to_string()],
            )
            .unwrap();
        assert_eq!(v2["text"], "建议G1建议G2");
        let req2 = mock2.request();
        assert!(
            req2.starts_with("POST /models/gemini-2.0-flash:generateContent HTTP/1.1"),
            "{req2}"
        );
        let lower2 = req2.to_ascii_lowercase();
        assert!(
            lower2.contains(&format!("x-goog-api-key: {TEST_SECRET}").to_ascii_lowercase()),
            "{req2}"
        );
        assert!(!lower2.contains("authorization:"), "{req2}");
        let body2 = mock_body(&req2);
        assert_eq!(
            body2["system_instruction"]["parts"][0]["text"],
            CONSOLE_SYSTEM_PROMPT
        );
        assert_eq!(body2["contents"][0]["role"], "user");
        assert!(
            body2["contents"][0]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("本地赛况摘要（JSON）：")
        );
    }

    #[test]
    fn console_ai_maps_401_and_redacts_key() {
        let body = format!(r#"{{"error":"invalid api key {TEST_SECRET}"}}"#);
        let mock = Mock::start(MockMode::Respond { status: 401, body });
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-401",
            "deepseek",
            "openai-chat",
            &mock.base_url(),
            "deepseek-chat",
        );
        let err = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("模型认证失败（HTTP 401），请检查 API Key"),
            "{err}"
        );
        assert!(!err.contains(TEST_SECRET), "{err}");
        assert!(err.contains("***"), "{err}");
        assert!(err.chars().count() <= 250, "{}", err.chars().count());
    }

    #[test]
    fn console_ai_maps_rate_limit_server_and_network_errors() {
        for (status, needle) in [(429, "限流"), (500, "服务端错误"), (503, "服务端错误")]
        {
            let mock = Mock::start(MockMode::Respond {
                status,
                body: r#"{"error":"mock failure"}"#.to_string(),
            });
            let fx = Fx::new();
            console_connected(
                &fx,
                "console-err",
                "deepseek",
                "openai-chat",
                &mock.base_url(),
                "deepseek-chat",
            );
            let err = fx
                .op("console-ai", &[&json!({"context": {}}).to_string()])
                .unwrap_err()
                .to_string();
            assert!(err.contains(needle), "{status}: {err}");
            assert!(err.contains(&format!("HTTP {status}")), "{err}");
            assert!(!err.contains(TEST_SECRET), "{err}");
        }

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-down",
            "deepseek",
            "openai-chat",
            &format!("http://127.0.0.1:{port}"),
            "deepseek-chat",
        );
        let err = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("网络"), "{err}");
        assert!(!err.contains(TEST_SECRET), "{err}");
    }

    #[test]
    fn console_ai_requires_connected_console_and_secret() {
        let fx = Fx::new();
        let err = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("中控台尚未连接模型"), "{err}");
        assert!(err.contains("设置 → 模型与接口"), "{err}");

        // 有接口与密钥但未保存到 console → 仍未连接
        let saved = fx.save(iface("console-unused", "deepseek", "http://127.0.0.1:9"));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, TEST_SECRET]).unwrap();
        let err = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("中控台尚未连接模型"), "{err}");

        // 已保存到 console 但缺密钥
        fx.op("models-apply", &["console", &id, "deepseek-chat"])
            .unwrap();
        fx.op("models-clear-secret", &[&id]).unwrap();
        let err = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("中控台模型缺少密钥"), "{err}");
        assert!(!err.contains(TEST_SECRET), "{err}");

        // 参数校验
        assert!(fx.op("console-ai", &[]).is_err());
        assert!(fx.op("console-ai", &["not json"]).is_err());
        assert!(
            fx.op("console-ai", &[&json!({"context": []}).to_string()])
                .is_err()
        );
        assert!(
            fx.op(
                "console-ai",
                &[&json!({"question": "a".repeat(2001), "context": {}}).to_string()],
            )
            .is_err()
        );
        let big = json!({"context": {"blob": "x".repeat(33 * 1024)}}).to_string();
        assert!(fx.op("console-ai", &[&big]).is_err());
    }

    #[test]
    fn console_ai_rejects_empty_model_reply() {
        for body in [
            r#"{"choices":[{"message":{"content":"   \n\t"}}]}"#,
            r#"{"choices":[{"message":{"content":[]}}]}"#,
            r#"{"choices":[]}"#,
        ] {
            let mock = Mock::start(MockMode::Respond {
                status: 200,
                body: body.to_string(),
            });
            let fx = Fx::new();
            console_connected(
                &fx,
                "console-empty",
                "deepseek",
                "openai-chat",
                &mock.base_url(),
                "deepseek-chat",
            );
            let err = fx
                .op("console-ai", &[&json!({"context": {}}).to_string()])
                .unwrap_err()
                .to_string();
            assert_eq!(err, "模型返回为空", "{body}");
        }
    }

    #[test]
    fn console_ai_truncates_long_reply_and_redacts_secret() {
        let body = json!({
            "choices": [{"message": {"content": format!("{TEST_SECRET} {}", "长".repeat(9000))}}]
        })
        .to_string();
        let mock = Mock::start(MockMode::Respond { status: 200, body });
        let fx = Fx::new();
        console_connected(
            &fx,
            "console-long",
            "deepseek",
            "openai-chat",
            &mock.base_url(),
            "deepseek-chat",
        );
        let v = fx
            .op("console-ai", &[&json!({"context": {}}).to_string()])
            .unwrap();
        let text = v["text"].as_str().unwrap();
        assert!(text.starts_with("*** "), "{}", &text[..text.len().min(20)]);
        assert!(!text.contains(TEST_SECRET));
        assert_eq!(text.chars().count(), CONSOLE_AI_MAX_TEXT_CHARS);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn console_status_apply_undo_and_clear_app_regressions() {
        let mock = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"deepseek-chat"}]}"#.to_string(),
        });
        let fx = Fx::new();

        // 初始三端同构，console 无 .env 文件项
        let info = fx.op("models-info", &[]).unwrap();
        assert_eq!(info["apps"]["console"]["status"]["state"], "unconfigured");
        assert_eq!(info["apps"]["console"]["interface"], Value::Null);
        assert_eq!(info["apps"]["console"]["model"], Value::Null);
        assert_eq!(info["apps"]["console"]["saved_ms"], Value::Null);
        assert_eq!(info["apps"]["console"]["last_check"], Value::Null);
        assert!(info["files"].get("console_env").is_none());
        assert_eq!(info["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(info["apps"]["btfly"]["status"]["state"], "unconfigured");

        let saved = fx.save(iface("console-status", "deepseek", &mock.base_url()));
        let id = saved["id"].as_str().unwrap().to_string();
        fx.op("models-set-secret", &[&id, TEST_SECRET]).unwrap();

        // preview 只读、不涉及 .env
        let preview = fx
            .op("models-preview-apply", &["console", &id, "deepseek-chat"])
            .unwrap();
        assert_eq!(preview["app"], "console");
        assert!(preview["env_path"].is_null());
        assert_eq!(preview["changes"], json!([]));
        assert_eq!(preview["model"], "deepseek-chat");
        assert_eq!(
            fx.op("models-info", &[]).unwrap()["apps"]["console"]["interface"],
            Value::Null
        );
        assert!(!fx.env("swarm").exists());
        assert!(!fx.env("btfly").exists());

        // apply → saved；只记录 apps.console，无 .env/备份/撤销
        let applied = fx
            .op("models-apply", &["console", &id, "deepseek-chat"])
            .unwrap();
        assert_eq!(applied["ok"], true);
        assert_eq!(applied["changed"], json!([]));
        assert!(applied["backup"].is_null());
        assert_eq!(applied["status"]["state"], "saved");
        assert_eq!(
            fx.op("models-status", &["console"]).unwrap()["state"],
            "saved"
        );
        assert!(!fx.env("swarm").exists());
        assert!(!fx.env("btfly").exists());
        let stored = read_models(&fx.layout);
        assert_eq!(stored["apps"]["console"]["interface"], json!(id));
        assert_eq!(stored["apps"]["console"]["model"], "deepseek-chat");
        assert!(stored["apps"]["console"]["saved_ms"].as_u64().is_some());
        assert_eq!(stored["apps"]["console"]["last_check"], Value::Null);
        assert!(stored["apps"]["console"].get("undo").is_none());
        assert!(stored["apps"]["console"].get("last_backup").is_none());
        let err = fx.op("models-undo", &["console"]).unwrap_err();
        assert_eq!(err.to_string(), "没有可撤销的保存");

        // 被 console 引用时不能删除接口
        let err = fx.op("models-delete-interface", &[&id]).unwrap_err();
        assert!(err.to_string().contains("中控台"), "{err}");

        // 连接检查通过 → verified；不创建任何 .env
        let checked = fx.op("models-check", &[&id]).unwrap();
        assert_eq!(checked["ok"], true);
        assert_eq!(
            fx.op("models-status", &["console"]).unwrap(),
            json!({
                "state": "verified",
                "label": "已验证",
                "detail": "最近一次连接检查通过",
                "checked_ms": checked["checked_ms"],
            })
        );
        assert!(!fx.env("swarm").exists());
        assert!(!fx.env("btfly").exists());

        // 缺密钥 → 不得报 verified，降级 saved
        fx.op("models-clear-secret", &[&id]).unwrap();
        let st = fx.op("models-status", &["console"]).unwrap();
        assert_eq!(st["state"], "saved");
        assert_eq!(st["label"], "已保存待验证");

        // 换新密钥 + 重新检查 → verified
        let mock2 = Mock::start(MockMode::Respond {
            status: 200,
            body: r#"{"data":[{"id":"deepseek-chat"}]}"#.to_string(),
        });
        let mut edited = saved.clone();
        edited["base_url"] = json!(mock2.base_url());
        let saved2 = fx.save(edited);
        assert_eq!(saved2["id"], json!(id));
        std::thread::sleep(std::time::Duration::from_millis(5));
        fx.op("models-set-secret", &[&id, TEST_SECRET]).unwrap();
        assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);
        assert_eq!(
            fx.op("models-status", &["console"]).unwrap()["state"],
            "verified"
        );

        // clear-app：只清 console 的选择，接口/密钥/其他端不受影响
        let cleared = fx.op("models-clear-app", &["console"]).unwrap();
        assert_eq!(cleared, fx.op("models-info", &[]).unwrap());
        let rec = &cleared["apps"]["console"];
        assert_eq!(rec["interface"], Value::Null);
        assert_eq!(rec["model"], Value::Null);
        assert_eq!(rec["saved_ms"], Value::Null);
        assert_eq!(rec["last_check"], Value::Null);
        assert_eq!(rec["status"]["state"], "unconfigured");
        assert_eq!(cleared["interfaces"].as_array().unwrap().len(), 1);
        assert_eq!(cleared["interfaces"][0]["id"], json!(id));
        assert_eq!(cleared["interfaces"][0]["has_secret"], true);
        assert!(fx.secret_dir.join(format!("{id}.bin")).is_file());
        assert_eq!(cleared["apps"]["swarm"]["status"]["state"], "unconfigured");
        assert_eq!(cleared["apps"]["btfly"]["status"]["state"], "unconfigured");
        assert!(!fx.env("swarm").exists());
        assert!(!fx.env("btfly").exists());
        assert_eq!(fx.op("models-clear-app", &["console"]).unwrap(), cleared);

        // 重新 apply 沿用本接口最近一次通过的检查 → verified
        let applied = fx
            .op("models-apply", &["console", &id, "deepseek-chat"])
            .unwrap();
        assert_eq!(applied["status"]["state"], "verified");

        // 接口被外部删除后 → failed（不得 verified）
        let mut raw = read_models(&fx.layout);
        raw["interfaces"] = json!([]);
        write_models(&fx.layout, &raw).unwrap();
        let st = fx.op("models-status", &["console"]).unwrap();
        assert_eq!(st["state"], "failed");
        assert_eq!(st["label"], "上次检查失败：interface_missing");
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod models_tests;
