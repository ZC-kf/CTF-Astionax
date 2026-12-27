//! V-P0-07 赛事准备台（批次 A1）：建赛自动脚手架 + 准备台只读聚合。
//!
//! - 默认交接目录 `<数据目录>\02-Control\handoff\<赛事编号>\`：默认安装布局下
//!   `Layout::data_root()` 即 `<数据目录>\02-Control`，所以默认目录 = `data_root()\handoff\<编号>`。
//! - `prepare-scaffold` 幂等：创建（或补建）本场交接目录的 `inbox/`、`outbox/`；本场没有
//!   `handoff-config` 且平台地址可用时自动写入默认交接配置（交接目录 + 平台地址，自动值守默认关）；
//!   已有自定义 bridge 的旧配置保留原样，不移动文件、不覆盖旧事件。
//! - `prepare-overview` 只读聚合：平台绑定/连通性门禁、模型接口/Key 状态、交接目录与问题清单
//!   （status / fields / dirs / issues）；每行问题含中文原因与一个主动作。
//! - `prepare-contest-create`：只填赛事名（开始时间缺省取当前时间）→ 建赛 → 自动脚手架 → 返回总览。
//!
//! 安全：只读取 `settings/platform.json`、`settings/platform/bindings.json`、`settings/models.json`
//! 与凭据文件是否存在；不读取、不解密、不回显任何令牌或 API Key，不写密钥，不改旧档案。
use super::*;
use crate::models;
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const PLATFORM_SCHEMA_V1: &str = "ccb-platform/1";
const BINDINGS_SCHEMA_V1: &str = "ccb-platform-bindings/1";
const HANDOFF_INBOX: &str = "inbox";
const HANDOFF_OUTBOX: &str = "outbox";
const START_MIN_MS: u64 = 946_684_800_000;
const START_MAX_MS: u64 = 4_102_444_800_000;

fn current_layout() -> Layout {
    let exe = std::env::current_exe().unwrap_or_default();
    Layout::resolve(&exe)
}

fn default_secret_dir(layout: &Layout) -> PathBuf {
    models::default_secret_dir().unwrap_or_else(|_| layout.data_root().join("secrets-unavailable"))
}

/// 规范化路径文本用于比较：去掉 `\\?\` 前缀、统一反斜杠、去尾部分隔符、小写（Windows 语义）。
fn norm_path(p: &Path) -> String {
    let text = p.to_string_lossy();
    let raw: &str = text.as_ref();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    trimmed
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn same_path(a: &str, b: &str) -> bool {
    norm_path(Path::new(a)) == norm_path(Path::new(b))
}

fn under_root(root: &Path, p: &Path) -> bool {
    let r = norm_path(root);
    let x = norm_path(p);
    x == r || x.starts_with(&format!("{r}\\"))
}

/// 默认交接目录：`<数据目录>\02-Control\handoff\<赛事编号>`。
/// 默认安装布局下 `layout.data_root()` 即 `<数据目录>\02-Control`。
pub fn default_handoff_dir(data_root: &Path, contest: &str) -> PathBuf {
    data_root.join("handoff").join(contest)
}

fn read_json(path: &Path) -> Option<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn host_of(url: &str) -> String {
    let raw = url.trim();
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    rest.split(['/', '?', '#']).next().unwrap_or("").to_string()
}

fn platform_kind_label(kind: &str) -> &'static str {
    match kind {
        "ctfd" => "CTFd",
        "chunqiu" => "春秋",
        _ => "未配置",
    }
}

fn token_label(state: &str) -> &'static str {
    match state {
        "saved" => "已保存（不回显）",
        "expired" => "已过期，请重新保存",
        _ => "未保存",
    }
}

fn vendor_label(vendor: &str) -> String {
    match vendor {
        "deepseek" => "DeepSeek".into(),
        "openai" => "OpenAI".into(),
        "anthropic" => "Anthropic".into(),
        "minimax" => "MiniMax".into(),
        "glm" => "GLM".into(),
        "openrouter" => "OpenRouter".into(),
        "google" => "Google".into(),
        "azure" => "Azure".into(),
        "bedrock" => "Bedrock".into(),
        "self-hosted" => "自建".into(),
        "custom" => "自定义".into(),
        "" => String::new(),
        other => other.to_string(),
    }
}

#[derive(Debug, Default, Clone)]
struct PlatformSnap {
    configured: bool,
    kind: String,
    kind_mode: String,
    base_url: String,
    contest_key: String,
    token_saved: bool,
    token_state: String,
    status: String,
    gate_message: String,
    gate_checked_ms: Option<u64>,
    paused: bool,
    pause_reason: String,
    auto_sync: bool,
    last_sync_ms: Option<u64>,
    last_error: Option<String>,
}

fn platform_snap(layout: &Layout, secret_dir: &Path, contest: &str) -> PlatformSnap {
    let settings = layout.settings_dir();
    let global_doc = read_json(&settings.join("platform.json"))
        .filter(|v| v.get("schema").and_then(Value::as_str) == Some(PLATFORM_SCHEMA_V1));
    let global_kind = global_doc
        .as_ref()
        .map(|v| text(v, "kind"))
        .unwrap_or_default();
    let binding = read_json(&settings.join("platform").join("bindings.json"))
        .filter(|v| v.get("schema").and_then(Value::as_str) == Some(BINDINGS_SCHEMA_V1))
        .and_then(|v| v.get("bindings").cloned())
        .and_then(|v| v.get(contest).cloned())
        .filter(|v| v.is_object());

    let mut snap = PlatformSnap::default();
    let mut gate = Value::Null;
    if let Some(b) = binding.as_ref() {
        snap.kind = text(b, "kind");
        snap.kind_mode = text(b, "kind_mode");
        snap.base_url = text(b, "base_url");
        snap.contest_key = text(b, "contest_key");
        snap.auto_sync = b.get("auto_sync").and_then(Value::as_bool).unwrap_or(false);
        snap.paused = b.get("paused").and_then(Value::as_bool).unwrap_or(false);
        snap.pause_reason = text(b, "pause_reason");
        snap.last_sync_ms = b
            .get("last_sync_ms")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);
        if let Some(g) = b.get("gate").filter(|v| v.is_object()) {
            gate = g.clone();
        }
        snap.last_error = b
            .get("last_error")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                b.get("health")
                    .and_then(|h| h.get("last_error"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
            });
    } else if let Some(g) = global_doc
        .as_ref()
        .filter(|v| !global_kind.is_empty() && text(v, "contest") == contest)
    {
        // 旧全局平台配置只在其属于本赛事时兼容复用，避免串场。
        snap.kind = global_kind.clone();
        snap.kind_mode = "legacy".into();
        snap.base_url = text(g, "base_url");
        snap.auto_sync = g.get("auto_sync").and_then(Value::as_bool).unwrap_or(false);
    }
    if snap.kind.is_empty() {
        snap.kind = "none".into();
    }
    snap.configured = matches!(snap.kind.as_str(), "ctfd" | "chunqiu") || !snap.base_url.is_empty();
    if !snap.configured {
        snap.kind = "none".into();
    }

    let binding_token = secret_dir
        .join("platform-bindings")
        .join(format!("{contest}-{}.bin", snap.kind));
    let legacy_token = snap.kind == "ctfd"
        && global_kind == "ctfd"
        && secret_dir.join("platform-token.bin").is_file();
    snap.token_saved = snap.configured && (binding_token.is_file() || legacy_token);

    let gate_status = gate.get("status").and_then(Value::as_str).unwrap_or("");
    let error_kind = gate.get("error_kind").and_then(Value::as_str).unwrap_or("");
    snap.gate_message = gate
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    snap.gate_checked_ms = gate
        .get("checked_ms")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0);
    snap.token_state = if !snap.token_saved {
        "missing".into()
    } else if gate_status == "failed" && error_kind == "auth_expired" {
        "expired".into()
    } else {
        "saved".into()
    };
    snap.status = if !snap.configured {
        "unconfigured".into()
    } else if snap.kind == "chunqiu" {
        "unverified".into()
    } else if snap.paused {
        "failed".into()
    } else {
        match gate_status {
            "ok" => "ok".into(),
            "failed" => "failed".into(),
            "unverified" => "unverified".into(),
            _ => "unchecked".into(),
        }
    };
    snap
}

fn platform_status_label(snap: &PlatformSnap) -> &'static str {
    match snap.status.as_str() {
        "ok" => "平台已连通 · 自动同步可用",
        "failed" => "平台未连通 · 已暂停",
        "unverified" => "待验证不可用",
        "unchecked" => "待自检",
        _ => "未配置",
    }
}

fn platform_summary(snap: &PlatformSnap) -> String {
    if !snap.configured {
        return "未配置".into();
    }
    if snap.kind == "chunqiu" {
        return "春秋网页（待实机验证，不可用）".into();
    }
    let host = host_of(&snap.base_url);
    if snap.status == "ok" {
        return if host.is_empty() {
            "已连接 · 自动复用".into()
        } else {
            format!("已连接 {host} · 自动复用")
        };
    }
    let tail = match snap.status.as_str() {
        "failed" => "未连通 · 已暂停",
        "unchecked" => "待自检",
        _ => "待确认",
    };
    if host.is_empty() {
        tail.to_string()
    } else {
        format!("{host} · {tail}")
    }
}

/// 可从平台绑定/旧全局平台配置复用到交接配置的平台地址（仅 http(s) 主机形式，不含凭据）。
fn platform_address_for_handoff(layout: &Layout, snap: &PlatformSnap) -> Option<String> {
    if snap.kind == "ctfd" && ledger::platform_url(&snap.base_url) {
        return Some(snap.base_url.trim_end_matches('/').to_string());
    }
    let global = read_json(&layout.settings_dir().join("platform.json"))?;
    if global.get("schema").and_then(Value::as_str) != Some(PLATFORM_SCHEMA_V1) {
        return None;
    }
    let base = text(&global, "base_url");
    if ledger::platform_url(&base) {
        Some(base.trim_end_matches('/').to_string())
    } else {
        None
    }
}

#[derive(Debug, Default, Clone)]
struct ModelSnap {
    interfaces: usize,
    with_key: usize,
    vendors: Vec<String>,
    apps_bound: usize,
    apps: Value,
}

fn models_snap(layout: &Layout, secret_dir: &Path) -> ModelSnap {
    let mut snap = ModelSnap {
        apps: json!({}),
        ..Default::default()
    };
    let Ok(info) = models::request_at(layout, secret_dir, "models-info", &[]) else {
        return snap;
    };
    let list = info
        .get("interfaces")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    snap.interfaces = list.len();
    for iface in &list {
        if iface.get("has_secret").and_then(Value::as_bool) == Some(true) {
            snap.with_key += 1;
        }
        let label = vendor_label(&text(iface, "vendor"));
        if !label.is_empty() && !snap.vendors.contains(&label) {
            snap.vendors.push(label);
        }
    }
    let mut apps = serde_json::Map::new();
    for app in ["swarm", "btfly", "console"] {
        let rec = info
            .get("apps")
            .and_then(|v| v.get(app))
            .cloned()
            .unwrap_or(Value::Null);
        let interface = rec
            .get("interface")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let model = rec
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = rec
            .get("status")
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let label = rec
            .get("status")
            .and_then(|s| s.get("label"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !interface.is_empty() {
            snap.apps_bound += 1;
        }
        apps.insert(
            app.to_string(),
            json!({"interface": interface, "model": model, "state": state, "label": label}),
        );
    }
    snap.apps = Value::Object(apps);
    snap
}

fn model_label(snap: &ModelSnap) -> String {
    if snap.interfaces == 0 {
        return "未配置".into();
    }
    if snap.with_key == 0 {
        return format!("{} 个接口 · 尚未保存 API Key", snap.interfaces);
    }
    let vendors = if snap.vendors.is_empty() {
        "模型接口".to_string()
    } else {
        snap.vendors.join(" / ")
    };
    format!("已就绪：{vendors} · {} 个接口", snap.interfaces)
}

#[derive(Debug, Clone)]
struct HandoffSnap {
    configured: bool,
    bridge: String,
    default_bridge: String,
    customized: bool,
    bridge_valid: bool,
    exists: bool,
    inbox: bool,
    outbox: bool,
    auto: bool,
    platform: String,
    options: Value,
}

fn issue(
    id: &str,
    severity: &str,
    title: &str,
    why: impl Into<String>,
    action: &str,
    action_label: &str,
) -> Value {
    json!({
        "id": id,
        "severity": severity,
        "title": title,
        "why": why.into(),
        "action": action,
        "action_label": action_label,
    })
}

impl Archive {
    fn prepare_handoff_snap(&self, c: &str, layout: &Layout) -> Result<HandoffSnap> {
        let cfg = self.handoff_conf(c)?;
        let default_bridge = default_handoff_dir(layout.data_root(), c)
            .to_string_lossy()
            .into_owned();
        let bridge = cfg
            .as_ref()
            .map(|x| x.bridge.clone())
            .unwrap_or_else(|| default_bridge.clone());
        let customized = cfg
            .as_ref()
            .is_some_and(|x| !same_path(&x.bridge, &default_bridge));
        let bridge_path = Path::new(&bridge);
        let bridge_valid = ledger::bridge_path_ok(&bridge) && !under_root(&self.root, bridge_path);
        let exists = bridge_path.is_dir();
        let inbox = bridge_path.join(HANDOFF_INBOX).is_dir();
        let outbox = bridge_path.join(HANDOFF_OUTBOX).is_dir();
        let (auto, platform, options) = match &cfg {
            Some(x) => (
                x.auto,
                x.platform.clone(),
                json!({
                    "auto_start_btfly": x.auto_start_btfly,
                    "timeout_minutes": x.timeout_minutes,
                    "retry_max": x.retry_max,
                    "retry_backoff_seconds": x.retry_backoff_seconds,
                }),
            ),
            None => (
                false,
                String::new(),
                json!({
                    "auto_start_btfly": false,
                    "timeout_minutes": 0,
                    "retry_max": 0,
                    "retry_backoff_seconds": 0,
                }),
            ),
        };
        Ok(HandoffSnap {
            configured: cfg.is_some(),
            bridge,
            default_bridge,
            customized,
            bridge_valid,
            exists,
            inbox,
            outbox,
            auto,
            platform,
            options,
        })
    }

    /// 准备台只读聚合（生产入口：自解析数据布局与本机凭据目录）。不创建目录、不写事件账。
    pub fn prepare_overview(&self, c: &str) -> Result<Value> {
        let layout = current_layout();
        let secret_dir = default_secret_dir(&layout);
        self.prepare_overview_at(c, &layout, &secret_dir)
    }

    /// 准备台只读聚合（显式布局与凭据目录，供测试/调用方注入）。不修改工作区与设置文件。
    pub fn prepare_overview_at(
        &self,
        c: &str,
        layout: &Layout,
        secret_dir: &Path,
    ) -> Result<Value> {
        require(valid_id(c), "赛事编号无效")?;
        let base = self.base(c);
        require(
            base.join("contest.json").is_file(),
            "未找到赛事，请先新建赛事",
        )?;
        let meta: Value = json(&base.join("contest.json"))?;
        require(
            meta["id"] == c
                && meta["workspace"] == json!(self.workspace_id())
                && meta["schema"] == SCHEMA,
            "赛事身份不匹配",
        )?;
        let summary = ledger::summary(&base)?;
        let name = meta["name"].as_str().unwrap_or("").to_string();
        let started_ms = summary["started_ms"].as_u64();

        let p = platform_snap(layout, secret_dir, c);
        let m = models_snap(layout, secret_dir);
        let h = self.prepare_handoff_snap(c, layout)?;

        let mut issues: Vec<Value> = Vec::new();

        // ---- 平台：未配置 / 春秋待验证 / 凭据缺失/过期 / 未自检 / 未连通 ----
        if !p.configured {
            issues.push(issue(
                "platform_unconfigured",
                "warn",
                "平台未配置",
                "尚未绑定比赛平台：自动拉题、自动血位与自动提交不可用；填写平台地址与 Token 一次即可。",
                "go-platform",
                "去平台设置",
            ));
        } else if p.status == "unverified" {
            issues.push(issue(
                "platform_unverified",
                "warn",
                "春秋平台待实机验证",
                "春秋绑定已保存，但适配尚未实机验证：不发起真实同步与提交；如为 CTFd 请改用 CTFd 地址。",
                "go-platform",
                "去平台设置",
            ));
        } else if p.token_state == "expired" {
            issues.push(issue(
                "platform_token_expired",
                "error",
                "平台凭据已过期",
                "平台返回凭据过期/未登录，自动同步与提交已暂停；请重新登录并更新凭据。",
                "go-platform",
                "更新凭据",
            ));
        } else if !p.token_saved {
            issues.push(issue(
                "platform_token_missing",
                "warn",
                "平台凭据未保存",
                "已保存平台地址，但尚未保存 Token / 登录凭据，无法自检与同步。",
                "go-platform",
                "去保存凭据",
            ));
        } else if p.status == "unchecked" {
            issues.push(issue(
                "platform_unchecked",
                "warn",
                "平台尚未自检",
                "已保存平台绑定，尚未完成连通性自检；自检通过前自动同步与提交保持暂停。",
                "retry-check",
                "运行自检",
            ));
        } else if p.status == "failed" {
            let why = if !p.gate_message.is_empty() {
                p.gate_message.clone()
            } else if !p.pause_reason.is_empty() {
                p.pause_reason.clone()
            } else if let Some(e) = &p.last_error {
                e.clone()
            } else {
                "平台未连通或连通性自检未通过，自动同步与提交已暂停。".into()
            };
            issues.push(issue(
                "platform_failed",
                "error",
                "平台未连通 · 自动任务已暂停",
                why,
                "retry-check",
                "重试自检",
            ));
        }

        // ---- 模型：未配置 / 未保存 Key / 角色未分配 ----
        if m.interfaces == 0 {
            issues.push(issue(
                "model_unconfigured",
                "warn",
                "模型未配置",
                "模型中心还没有可用接口，蜂群、BTFLy 与中枢 AI 无法调用模型；保存 API Key 一次即可。",
                "go-models",
                "去模型中心",
            ));
        } else if m.with_key == 0 {
            issues.push(issue(
                "model_unconfigured",
                "warn",
                "模型未配置",
                format!("已有 {} 个模型接口，但都没有保存 API Key。", m.interfaces),
                "go-models",
                "去模型中心",
            ));
        } else if m.apps_bound < 3 {
            issues.push(issue(
                "model_unassigned",
                "warn",
                "模型角色未分配",
                format!(
                    "模型接口与 Key 已保存，但仅 {}/3 个角色（蜂群 / BTFLy / 中控台）绑定到模型。",
                    m.apps_bound
                ),
                "go-models",
                "去模型中心",
            ));
        }

        // ---- 交接目录：未配置 / 不可用 / 缺失（同一原因只出现一行） ----
        let platform_addr_ready = platform_address_for_handoff(layout, &p).is_some();
        if !h.configured {
            let why = if platform_addr_ready {
                format!(
                    "本场尚未写入交接配置；默认交接目录 {}。点击「一键准备」会自动创建目录并写入交接配置。",
                    h.default_bridge
                )
            } else {
                format!(
                    "本场尚未写入交接配置；默认交接目录 {}，保存平台后会自动复用平台地址写入交接配置。",
                    h.default_bridge
                )
            };
            let (action, label) = if platform_addr_ready {
                ("create-handoff", "一键准备")
            } else {
                ("go-platform", "去平台设置")
            };
            issues.push(issue(
                "handoff_unconfigured",
                "warn",
                "交接目录未配置",
                why,
                action,
                label,
            ));
        } else if !h.bridge_valid {
            issues.push(issue(
                "handoff_bridge_invalid",
                "error",
                "交接目录不可用",
                format!("已配置的交接目录不是工作区外的本机绝对路径：{}", h.bridge),
                "go-handoff",
                "查看交接说明",
            ));
        } else if !h.exists || !h.inbox || !h.outbox {
            let mut missing: Vec<&str> = Vec::new();
            if !h.exists {
                missing.push("目录本身");
            } else {
                if !h.inbox {
                    missing.push("inbox/");
                }
                if !h.outbox {
                    missing.push("outbox/");
                }
            }
            issues.push(issue(
                "handoff_dir_missing",
                "warn",
                "交接目录缺失",
                format!(
                    "交接目录不完整（缺少 {}）：{}；打开准备台或点击「创建交接目录」会自动补建。",
                    missing.join("、"),
                    h.bridge
                ),
                "create-handoff",
                "创建交接目录",
            ));
        }

        issues.sort_by_key(|i| match i["severity"].as_str() {
            Some("error") => 0u8,
            Some("warn") => 1,
            _ => 2,
        });
        let has_error = issues.iter().any(|i| i["severity"] == "error");
        let status = if has_error {
            "blocked"
        } else if issues.is_empty() {
            "ready"
        } else {
            "needs_attention"
        };

        // ---- 字段状态 ----
        let platform_state = if !p.configured {
            "muted"
        } else if p.status == "ok" && p.token_saved {
            "ok"
        } else if p.status == "failed" {
            "bad"
        } else {
            "warn"
        };
        let model_state = if m.interfaces > 0 && m.with_key > 0 {
            if m.apps_bound >= 3 { "ok" } else { "warn" }
        } else {
            "warn"
        };
        let handoff_ok = h.configured && h.bridge_valid && h.exists && h.inbox && h.outbox;
        let handoff_state = if handoff_ok {
            "ok"
        } else if h.configured && !h.bridge_valid {
            "bad"
        } else {
            "warn"
        };
        let name_state = if name.trim().is_empty() { "bad" } else { "ok" };
        let platform_summary_text = platform_summary(&p);
        let platform_gate_label = platform_status_label(&p);
        let platform_token_label = token_label(&p.token_state);
        let platform_kind_label_text = platform_kind_label(&p.kind);
        let model_summary_text = model_label(&m);
        let handoff_summary_text = if handoff_ok {
            if h.customized {
                "已就绪 · 保留自定义目录".to_string()
            } else {
                "已就绪 · 建赛自动创建".to_string()
            }
        } else if h.configured {
            "目录缺失，可自动补建".to_string()
        } else {
            "尚未写入交接配置".to_string()
        };

        let bridge = h.bridge.clone();
        let inbox = Path::new(&bridge)
            .join(HANDOFF_INBOX)
            .to_string_lossy()
            .into_owned();
        let outbox = Path::new(&bridge)
            .join(HANDOFF_OUTBOX)
            .to_string_lossy()
            .into_owned();
        let handoff_root = layout
            .data_root()
            .join("handoff")
            .to_string_lossy()
            .into_owned();

        Ok(json!({
            "ok": true,
            "contest": c,
            "name": name,
            "generated_ms": now(),
            "status": status,
            "ready": issues.is_empty(),
            "issue_count": issues.len(),
            "fields": {
                "contest": {"label": "赛事编号", "value": c, "state": "ok", "auto": true},
                "name": {"label": "赛事名称", "value": name, "state": name_state, "required": true},
                "start": {"label": "开始时间", "value_ms": started_ms, "state": if started_ms.is_some() { "ok" } else { "warn" }},
                "platform": {
                    "label": "平台连接",
                    "state": platform_state,
                    "configured": p.configured,
                    "kind": p.kind,
                    "kind_mode": p.kind_mode,
                    "kind_label": platform_kind_label_text,
                    "base_url": p.base_url,
                    "contest_key": p.contest_key,
                    "token_saved": p.token_saved,
                    "token_state": p.token_state,
                    "token_label": platform_token_label,
                    "gate_status": p.status,
                    "gate_label": platform_gate_label,
                    "gate_message": p.gate_message,
                    "gate_checked_ms": p.gate_checked_ms,
                    "paused": p.paused,
                    "auto_sync": p.auto_sync,
                    "last_sync_ms": p.last_sync_ms,
                    "summary": platform_summary_text,
                },
                "model": {
                    "label": "模型接入",
                    "state": model_state,
                    "configured": m.interfaces > 0 && m.with_key > 0,
                    "interfaces": m.interfaces,
                    "interfaces_with_key": m.with_key,
                    "key_saved": m.with_key > 0,
                    "vendors": m.vendors,
                    "apps_bound": m.apps_bound,
                    "apps": m.apps,
                    "summary": model_summary_text,
                },
                "handoff": {
                    "label": "交接目录",
                    "state": handoff_state,
                    "configured": h.configured,
                    "customized": h.customized,
                    "path": bridge,
                    "bridge": h.bridge,
                    "default_bridge": h.default_bridge,
                    "exists": h.exists,
                    "inbox": h.inbox,
                    "outbox": h.outbox,
                    "auto": h.auto,
                    "platform": h.platform,
                    "options": h.options,
                    "summary": handoff_summary_text,
                },
            },
            "dirs": {
                "handoff": bridge,
                "inbox": inbox,
                "outbox": outbox,
                "handoff_root": handoff_root,
                "data_root": layout.data_root().to_string_lossy(),
                "customized": h.customized,
            },
            "issues": issues,
        }))
    }

    /// 建赛自动脚手架（生产入口）。幂等；不覆盖旧配置、不移动旧文件。
    pub fn prepare_scaffold(&self, c: &str) -> Result<Value> {
        let layout = current_layout();
        let secret_dir = default_secret_dir(&layout);
        self.prepare_scaffold_at(c, &layout, &secret_dir)
    }

    /// 建赛自动脚手架（显式布局与凭据目录）：
    /// 1) 确保本场交接目录及 `inbox/`、`outbox/` 存在（默认目录或旧自定义目录都只补建、不改路径）；
    /// 2) 本场没有 `handoff-config` 且能复用平台地址时，写入默认交接配置（自动值守默认关）。
    ///
    /// 返回 `{ok, contest, scaffold:{...}, overview:{...}}`。
    pub fn prepare_scaffold_at(
        &self,
        c: &str,
        layout: &Layout,
        secret_dir: &Path,
    ) -> Result<Value> {
        require(valid_id(c), "赛事编号无效")?;
        require(
            self.base(c).join("contest.json").is_file(),
            "未找到赛事，请先新建赛事",
        )?;
        let default_str = default_handoff_dir(layout.data_root(), c)
            .to_string_lossy()
            .into_owned();
        let existing = self.handoff_conf(c)?;
        let bridge = existing
            .as_ref()
            .map(|x| x.bridge.clone())
            .unwrap_or_else(|| default_str.clone());
        let customized = existing
            .as_ref()
            .is_some_and(|x| !same_path(&x.bridge, &default_str));

        let mut created: Vec<String> = Vec::new();
        let mut dir_ok = true;
        let mut dir_error: Option<String> = None;
        let bridge_path = Path::new(&bridge);
        if !(ledger::bridge_path_ok(&bridge) && !under_root(&self.root, bridge_path)) {
            dir_ok = false;
            dir_error = Some(format!(
                "已配置的交接目录不可用（需工作区外的本机绝对路径）：{bridge}"
            ));
        } else {
            for dir in [
                bridge_path.to_path_buf(),
                bridge_path.join(HANDOFF_INBOX),
                bridge_path.join(HANDOFF_OUTBOX),
            ] {
                if dir.is_dir() {
                    continue;
                }
                if let Err(e) = fs::create_dir_all(&dir) {
                    dir_ok = false;
                    dir_error = Some(format!("无法创建交接目录 {}：{e}", dir.display()));
                    break;
                }
                created.push(dir.to_string_lossy().into_owned());
            }
        }

        let mut config_written = false;
        let mut config_revision: Option<u64> = None;
        let config_note: String;
        if existing.is_some() {
            config_note = if customized {
                "本场已有自定义交接配置，保留原样不覆盖".into()
            } else {
                "本场交接配置已存在（默认目录），保持不变".into()
            };
        } else if dir_ok {
            let snap = platform_snap(layout, secret_dir, c);
            match platform_address_for_handoff(layout, &snap) {
                Some(platform) => {
                    let summary = ledger::summary(&self.base(c))?;
                    let rev = summary
                        .get("event_revision")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let key = format!("prep-scaffold-{rev}");
                    let saved = self.handoff_config_event(
                        c,
                        bridge.clone(),
                        platform,
                        false,
                        ledger::HandoffOptions::default(),
                        &key,
                        rev,
                    )?;
                    config_written = true;
                    config_revision = saved.get("revision").and_then(Value::as_u64);
                    config_note =
                        "已写入默认交接配置（交接目录 + 平台地址；自动值守默认关）".into();
                }
                None => {
                    config_note =
                        "交接目录已创建；平台地址尚未配置，保存平台后再次准备会自动写入本场交接配置"
                            .into();
                }
            }
        } else {
            config_note = "交接目录不可用，未写入交接配置".into();
        }

        let overview = self.prepare_overview_at(c, layout, secret_dir)?;
        Ok(json!({
            "ok": true,
            "contest": c,
            "scaffold": {
                "handoff_dir": bridge,
                "default_handoff_dir": default_str,
                "customized": customized,
                "dir_ok": dir_ok,
                "dir_error": dir_error,
                "created": created,
                "config_written": config_written,
                "config_revision": config_revision,
                "config_note": config_note,
            },
            "overview": overview,
        }))
    }

    /// 新建赛事 + 自动脚手架（生产入口）：只填赛事名，开始时间传 0 表示当前时间。
    pub fn prepare_contest_create(&self, name: &str, start_ms: u64) -> Result<Value> {
        let layout = current_layout();
        let secret_dir = default_secret_dir(&layout);
        self.prepare_contest_create_at(name, start_ms, &layout, &secret_dir)
    }

    /// 新建赛事 + 自动脚手架（显式布局与凭据目录）：建赛 → 创建默认交接目录/配置 → 返回总览。
    pub fn prepare_contest_create_at(
        &self,
        name: &str,
        start_ms: u64,
        layout: &Layout,
        secret_dir: &Path,
    ) -> Result<Value> {
        let name = name.trim();
        require(title_ok(name), "请填写有效的赛事名称")?;
        let start = if start_ms == 0 { now() } else { start_ms };
        require(
            (START_MIN_MS..=START_MAX_MS).contains(&start),
            "开始时间无效",
        )?;
        let id = self.contest_create(name, start)?;
        let (scaffold, scaffold_error) = match self.prepare_scaffold_at(&id, layout, secret_dir) {
            Ok(v) => (v["scaffold"].clone(), Value::Null),
            Err(e) => (Value::Null, json!(e.to_string())),
        };
        let overview = self
            .prepare_overview_at(&id, layout, secret_dir)
            .unwrap_or(Value::Null);
        Ok(json!({
            "ok": true,
            "contest": id,
            "name": name,
            "started_ms": start,
            "scaffold": scaffold,
            "scaffold_error": scaffold_error,
            "overview": overview,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    const START_MS: u64 = 1_767_000_000_000;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-prepare-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("ccb-prepare-"))
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    struct Fx {
        archive: Archive,
        layout: Layout,
        secret_dir: PathBuf,
        data_root: PathBuf,
        contest: String,
        _t: Temp,
    }

    impl Fx {
        fn new() -> Self {
            let t = Temp::new();
            let exe = t.0.join("02-Control").join("app").join("ccb-desktop.exe");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            let layout = Layout::resolve_with(&exe, None);
            let archive = Archive::init(&layout.default_workspace()).unwrap();
            let contest = archive
                .contest_create("2026-长城杯-模拟赛", START_MS)
                .unwrap();
            let secret_dir = t.0.join("secrets");
            let data_root = layout.data_root().to_path_buf();
            Self {
                archive,
                layout,
                secret_dir,
                data_root,
                contest,
                _t: t,
            }
        }
        fn overview(&self) -> Value {
            self.archive
                .prepare_overview_at(&self.contest, &self.layout, &self.secret_dir)
                .unwrap()
        }
        fn scaffold(&self) -> Value {
            self.archive
                .prepare_scaffold_at(&self.contest, &self.layout, &self.secret_dir)
                .unwrap()
        }
        fn write_settings(&self, rel: &str, value: &Value) {
            let path = self.layout.settings_dir().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
        }
        fn platform_binding(&self, kind: &str, gate_status: &str, error_kind: &str, paused: bool) {
            let gate_message = if gate_status == "failed" {
                if error_kind == "auth_expired" {
                    "平台登录凭据已过期"
                } else {
                    "连接被拒绝（测试）"
                }
            } else {
                ""
            };
            let mut bindings = serde_json::Map::new();
            bindings.insert(
                self.contest.clone(),
                json!({
                    "contest": self.contest.clone(),
                    "kind": kind,
                    "kind_mode": "manual",
                    "base_url": "http://127.0.0.1:8099",
                    "contest_url": "",
                    "contest_key": "",
                    "auto_sync": true,
                    "gate": {
                        "status": gate_status,
                        "ok": gate_status == "ok",
                        "checked_ms": now(),
                        "message": gate_message,
                        "error_kind": error_kind,
                    },
                    "paused": paused,
                    "pause_reason": if paused { "平台连通性自检未通过" } else { "" },
                    "last_sync_ms": now(),
                }),
            );
            self.write_settings(
                "platform/bindings.json",
                &json!({"schema": "ccb-platform-bindings/1", "bindings": Value::Object(bindings)}),
            );
        }
        fn write_platform_token(&self, kind: &str, contents: &str) {
            let dir = self.secret_dir.join("platform-bindings");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{}-{kind}.bin", self.contest)), contents).unwrap();
        }
        fn write_models(&self, id: &str, with_secret: bool, bound_apps: &[&str]) {
            let mut apps = serde_json::Map::new();
            for app in ["swarm", "btfly", "console"] {
                apps.insert(
                    app.to_string(),
                    if bound_apps.contains(&app) {
                        json!({"interface": id, "model": "deepseek-flash", "saved_ms": 1, "last_check": null})
                    } else {
                        json!({"interface": null, "model": null, "saved_ms": null, "last_check": null})
                    },
                );
            }
            let doc = json!({
                "schema": "ccb-models/1",
                "interfaces": [{
                    "id": id,
                    "alias": "deepseek-main",
                    "vendor": "deepseek",
                    "protocol": "openai-chat",
                    "base_url": "https://api.deepseek.com/v1",
                    "models": [{"id": "deepseek-flash"}],
                    "enabled_models": ["deepseek-flash"],
                    "created_ms": 1,
                    "updated_ms": 1,
                }],
                "apps": Value::Object(apps),
                "checks": {},
            });
            self.write_settings("models.json", &doc);
            if with_secret {
                fs::create_dir_all(&self.secret_dir).unwrap();
                fs::write(
                    self.secret_dir.join(format!("{id}.bin")),
                    b"fake-dpapi-blob",
                )
                .unwrap();
            }
        }
    }

    fn issue_ids(v: &Value) -> Vec<String> {
        v["issues"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|i| i["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn path_helpers_normalize_windows_paths() {
        let root = Path::new("D:\\CCB\\02-Control");
        assert_eq!(
            default_handoff_dir(root, "c-1"),
            root.join("handoff").join("c-1")
        );
        assert!(same_path(
            "D:\\CCB\\02-Control\\handoff\\c-1\\",
            "d:/ccb/02-control/handoff/c-1"
        ));
        assert!(!same_path("D:\\A", "D:\\AB"));
        assert!(under_root(
            Path::new("D:\\CCB\\workspace"),
            Path::new("D:\\CCB\\workspace\\inner")
        ));
        assert!(!under_root(
            Path::new("D:\\CCB\\workspace"),
            Path::new("D:\\CCB\\workspace2")
        ));
        assert_eq!(
            host_of("https://ctf.example.com/sub?x=1"),
            "ctf.example.com"
        );
        assert_eq!(host_of("http://127.0.0.1:8099/"), "127.0.0.1:8099");
    }

    #[test]
    fn scaffold_creates_default_handoff_dir_and_writes_config_once() -> Result<()> {
        let fx = Fx::new();
        let expected_dir = fx.data_root.join("handoff").join(&fx.contest);
        assert!(
            !expected_dir.exists(),
            "建赛后目录尚不存在（由准备台脚手架创建）"
        );

        // 只读聚合：不创建目录，如实报告问题清单。
        let before = fx.overview();
        assert_eq!(before["ok"], true);
        assert_eq!(before["contest"], json!(fx.contest));
        assert_eq!(before["fields"]["contest"]["value"], json!(fx.contest));
        assert_eq!(
            before["fields"]["name"]["value"],
            json!("2026-长城杯-模拟赛")
        );
        assert_eq!(before["fields"]["start"]["value_ms"], json!(START_MS));
        assert_eq!(before["fields"]["handoff"]["configured"], false);
        assert_eq!(before["fields"]["handoff"]["exists"], false);
        assert_eq!(
            Path::new(before["dirs"]["handoff"].as_str().unwrap()),
            expected_dir.as_path()
        );
        let handoff_text = before["dirs"]["handoff"].as_str().unwrap().to_string();
        assert!(
            handoff_text.ends_with(&format!("02-Control\\handoff\\{}", fx.contest)),
            "{handoff_text}"
        );
        let ids = issue_ids(&before);
        assert!(
            ids.contains(&"platform_unconfigured".to_string()),
            "{ids:?}"
        );
        assert!(ids.contains(&"model_unconfigured".to_string()), "{ids:?}");
        assert!(ids.contains(&"handoff_unconfigured".to_string()), "{ids:?}");
        assert_eq!(before["status"], "needs_attention");
        assert!(!expected_dir.exists(), "overview 必须只读，不创建目录");

        // 平台绑定（门禁通过 + 凭据文件存在）后：一键脚手架创建目录并写入默认交接配置。
        fx.platform_binding("ctfd", "ok", "", false);
        fx.write_platform_token("ctfd", "TOP-SECRET-PLATFORM-TOKEN");
        let done = fx.scaffold();
        assert_eq!(done["scaffold"]["dir_ok"], true);
        assert_eq!(done["scaffold"]["config_written"], true);
        assert_eq!(done["scaffold"]["customized"], false);
        assert!(expected_dir.join("inbox").is_dir());
        assert!(expected_dir.join("outbox").is_dir());
        let ov = &done["overview"];
        assert_eq!(ov["fields"]["handoff"]["configured"], true);
        assert_eq!(ov["fields"]["handoff"]["exists"], true);
        assert_eq!(ov["fields"]["handoff"]["inbox"], true);
        assert_eq!(ov["fields"]["handoff"]["outbox"], true);
        assert_eq!(ov["fields"]["handoff"]["customized"], false);
        assert_eq!(ov["fields"]["handoff"]["auto"], false);
        assert_eq!(ov["fields"]["platform"]["gate_status"], "ok");
        assert_eq!(ov["fields"]["platform"]["token_saved"], true);
        assert_eq!(ov["fields"]["platform"]["token_state"], "saved");
        assert_eq!(
            ov["fields"]["platform"]["base_url"],
            "http://127.0.0.1:8099"
        );
        let ids = issue_ids(ov);
        assert!(!ids.iter().any(|i| i.starts_with("handoff_")), "{ids:?}");
        assert!(!ids.iter().any(|i| i.starts_with("platform_")), "{ids:?}");
        assert!(ids.contains(&"model_unconfigured".to_string()), "{ids:?}");
        assert!(ov.to_string().find("TOP-SECRET-PLATFORM-TOKEN").is_none());

        // 事件账写入且旧数据不变：开始时间保持，交接配置自动生成（自动值守默认关）。
        let summary = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary["started_ms"], json!(START_MS));
        assert_eq!(
            summary["handoff_config"]["bridge"],
            json!(expected_dir.to_string_lossy())
        );
        assert_eq!(
            summary["handoff_config"]["platform"],
            json!("http://127.0.0.1:8099")
        );
        assert_eq!(summary["handoff_config"]["auto"], json!(false));
        assert_eq!(summary["event_revision"], json!(2));

        // 幂等：再次脚手架不重复写事件、不改配置。
        let again = fx.scaffold();
        assert_eq!(again["scaffold"]["config_written"], false);
        assert_eq!(again["scaffold"]["created"], json!([]));
        let summary2 = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary2["event_revision"], json!(2));
        assert_eq!(
            summary2["handoff_config"]["bridge"],
            json!(expected_dir.to_string_lossy())
        );
        assert_eq!(fx.archive.list()?.as_array().unwrap().len(), 0);
        Ok(())
    }

    #[test]
    fn scaffold_preserves_custom_bridge_and_heals_missing_dirs() -> Result<()> {
        let fx = Fx::new();
        let custom = fx.data_root.parent().unwrap().join("custom-handoff");
        let custom_str = custom.to_string_lossy().into_owned();
        fs::create_dir_all(&custom).unwrap();
        fs::write(custom.join("keep.txt"), b"old data").unwrap();
        fx.archive.handoff_config(
            &fx.contest,
            &custom_str,
            "http://127.0.0.1:8099",
            "false",
            "customcfg",
            1,
        )?;

        let before = fx.overview();
        assert_eq!(before["fields"]["handoff"]["customized"], true);
        assert_eq!(before["fields"]["handoff"]["configured"], true);
        assert_eq!(before["fields"]["handoff"]["exists"], true);
        assert_eq!(before["fields"]["handoff"]["inbox"], false);
        assert!(issue_ids(&before).contains(&"handoff_dir_missing".to_string()));

        let done = fx.scaffold();
        assert_eq!(done["scaffold"]["customized"], true);
        assert_eq!(done["scaffold"]["config_written"], false);
        // 旧文件保留、不移动；只补建 inbox/outbox；自定义交接目录保持不变。
        assert_eq!(fs::read(custom.join("keep.txt"))?, b"old data");
        assert!(custom.join("inbox").is_dir());
        assert!(custom.join("outbox").is_dir());
        let ov = &done["overview"];
        assert_eq!(ov["fields"]["handoff"]["path"], json!(custom_str));
        assert_eq!(ov["fields"]["handoff"]["inbox"], true);
        let ids = issue_ids(ov);
        assert!(!ids.iter().any(|i| i.starts_with("handoff_")), "{ids:?}");
        // 默认目录没有被悄悄建出来、也没有覆盖旧配置。
        assert!(!fx.data_root.join("handoff").join(&fx.contest).exists());
        let summary = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary["handoff_config"]["bridge"], json!(custom_str));
        assert_eq!(summary["event_revision"], json!(2));

        // 目录被删：只读聚合如实报缺失，脚手架自愈（不重写事件）。
        fs::remove_dir_all(custom.join("inbox"))?;
        let missing = fx.overview();
        assert_eq!(missing["fields"]["handoff"]["inbox"], false);
        assert!(issue_ids(&missing).contains(&"handoff_dir_missing".to_string()));
        assert!(
            !custom.join("inbox").exists(),
            "overview 只读，不在打开时自动补建"
        );
        let healed = fx.scaffold();
        assert!(custom.join("inbox").is_dir());
        assert_eq!(healed["overview"]["fields"]["handoff"]["inbox"], true);
        assert!(!issue_ids(&healed["overview"]).contains(&"handoff_dir_missing".to_string()));
        let summary2 = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary2["event_revision"], json!(2));
        Ok(())
    }

    #[test]
    fn scaffold_without_platform_creates_dir_then_writes_config_after_binding() -> Result<()> {
        let fx = Fx::new();
        let dir = fx.data_root.join("handoff").join(&fx.contest);
        let first = fx.scaffold();
        assert_eq!(first["scaffold"]["dir_ok"], true);
        assert_eq!(first["scaffold"]["config_written"], false);
        assert!(
            first["scaffold"]["config_note"]
                .as_str()
                .unwrap()
                .contains("平台地址")
        );
        assert!(dir.join("inbox").is_dir() && dir.join("outbox").is_dir());
        let ov = &first["overview"];
        assert_eq!(ov["fields"]["handoff"]["configured"], false);
        assert_eq!(ov["fields"]["handoff"]["exists"], true);
        let ids = issue_ids(ov);
        assert!(ids.contains(&"handoff_unconfigured".to_string()));
        assert!(ids.contains(&"platform_unconfigured".to_string()));
        let summary = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary["event_revision"], json!(1));
        assert!(summary["handoff_config"].is_null());

        // 保存平台绑定后再准备：自动补写交接配置（同一默认目录，不重建目录）。
        fx.platform_binding("ctfd", "unchecked", "", false);
        fx.write_platform_token("ctfd", "TOP-SECRET-PLATFORM-TOKEN");
        let second = fx.scaffold();
        assert_eq!(second["scaffold"]["config_written"], true);
        assert_eq!(second["scaffold"]["created"], json!([]));
        assert_eq!(second["overview"]["fields"]["handoff"]["configured"], true);
        assert_eq!(second["overview"]["fields"]["handoff"]["auto"], false);
        let summary = ledger::summary(&fx.archive.base(&fx.contest))?;
        assert_eq!(summary["event_revision"], json!(2));
        assert_eq!(
            summary["handoff_config"]["bridge"],
            json!(dir.to_string_lossy())
        );
        assert_eq!(
            summary["handoff_config"]["platform"],
            json!("http://127.0.0.1:8099")
        );
        let ids = issue_ids(&second["overview"]);
        assert!(ids.contains(&"platform_unchecked".to_string()), "{ids:?}");
        assert!(!ids.iter().any(|i| i.starts_with("handoff_")), "{ids:?}");
        Ok(())
    }

    #[test]
    fn overview_reports_platform_issue_states_and_never_echoes_secrets() -> Result<()> {
        let fx = Fx::new();
        let secret = "login:match_TOP-SECRET-TOKEN-123";

        // 未配置
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["configured"], false);
        assert_eq!(ov["fields"]["platform"]["state"], "muted");
        let ids = issue_ids(&ov);
        assert!(
            ids.contains(&"platform_unconfigured".to_string()),
            "{ids:?}"
        );

        // 已绑定、无凭据
        fx.platform_binding("ctfd", "unchecked", "", false);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["configured"], true);
        assert_eq!(ov["fields"]["platform"]["token_state"], "missing");
        assert_eq!(ov["fields"]["platform"]["token_label"], "未保存");
        let ids = issue_ids(&ov);
        assert!(
            ids.contains(&"platform_token_missing".to_string()),
            "{ids:?}"
        );
        assert!(!ids.contains(&"platform_unchecked".to_string()), "{ids:?}");

        // 已绑定、有凭据、未自检
        fx.write_platform_token("ctfd", secret);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["token_saved"], true);
        assert_eq!(ov["fields"]["platform"]["token_state"], "saved");
        assert_eq!(ov["fields"]["platform"]["token_label"], "已保存（不回显）");
        let ids = issue_ids(&ov);
        assert!(ids.contains(&"platform_unchecked".to_string()), "{ids:?}");
        assert!(
            !ids.contains(&"platform_token_missing".to_string()),
            "{ids:?}"
        );
        assert!(ov.to_string().find(secret).is_none(), "不得回显凭据明文");

        // 门禁通过
        fx.platform_binding("ctfd", "ok", "", false);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["state"], "ok");
        assert_eq!(ov["fields"]["platform"]["gate_status"], "ok");
        assert_eq!(
            ov["fields"]["platform"]["gate_label"],
            "平台已连通 · 自动同步可用"
        );
        assert!(!issue_ids(&ov).iter().any(|i| i.starts_with("platform_")));

        // 凭据过期（failed + auth_expired）→ 阻塞
        fx.platform_binding("ctfd", "failed", "auth_expired", true);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["token_state"], "expired");
        assert_eq!(ov["fields"]["platform"]["state"], "bad");
        assert_eq!(ov["status"], "blocked");
        let ids = issue_ids(&ov);
        assert!(
            ids.contains(&"platform_token_expired".to_string()),
            "{ids:?}"
        );
        assert!(!ids.contains(&"platform_failed".to_string()), "{ids:?}");
        assert_eq!(ov["issues"][0]["severity"], "error");

        // 门禁失败（非凭据问题）
        fx.platform_binding("ctfd", "failed", "network", true);
        let ov = fx.overview();
        let ids = issue_ids(&ov);
        assert!(ids.contains(&"platform_failed".to_string()), "{ids:?}");
        let failed = ov["issues"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "platform_failed")
            .unwrap();
        assert_eq!(failed["severity"], "error");
        assert!(failed["why"].as_str().unwrap().contains("连接被拒绝"));

        // 春秋待验证
        fx.platform_binding("chunqiu", "unverified", "", false);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["platform"]["gate_status"], "unverified");
        assert_eq!(ov["fields"]["platform"]["kind_label"], "春秋");
        let ids = issue_ids(&ov);
        assert!(ids.contains(&"platform_unverified".to_string()), "{ids:?}");
        Ok(())
    }

    #[test]
    fn overview_models_and_ready_status() -> Result<()> {
        let fx = Fx::new();
        // 平台 + 交接就绪
        fx.platform_binding("ctfd", "ok", "", false);
        fx.write_platform_token("ctfd", "TOP-SECRET-PLATFORM-TOKEN");
        fx.scaffold();

        // 没有 models.json → 模型未配置
        let ov = fx.overview();
        assert_eq!(ov["fields"]["model"]["configured"], false);
        assert_eq!(ov["fields"]["model"]["interfaces"], 0);
        let ids = issue_ids(&ov);
        assert_eq!(ids, vec!["model_unconfigured".to_string()]);
        assert_eq!(ov["status"], "needs_attention");

        // 有接口但没 Key
        fx.write_models("int-1", false, &[]);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["model"]["interfaces"], 1);
        assert_eq!(ov["fields"]["model"]["interfaces_with_key"], 0);
        assert_eq!(ov["fields"]["model"]["key_saved"], false);
        assert_eq!(issue_ids(&ov), vec!["model_unconfigured".to_string()]);

        // 有 Key 但未绑定角色
        let model_secret = "sk-live-TOP-SECRET-MODEL-KEY";
        fx.write_models("int-1", true, &[]);
        fs::write(fx.secret_dir.join("int-1.bin"), model_secret.as_bytes()).unwrap();
        let ov = fx.overview();
        assert_eq!(ov["fields"]["model"]["configured"], true);
        assert_eq!(ov["fields"]["model"]["interfaces_with_key"], 1);
        assert_eq!(ov["fields"]["model"]["key_saved"], true);
        assert_eq!(ov["fields"]["model"]["vendors"], json!(["DeepSeek"]));
        assert_eq!(ov["fields"]["model"]["apps_bound"], 0);
        assert_eq!(issue_ids(&ov), vec!["model_unassigned".to_string()]);
        assert!(
            ov.to_string().find(model_secret).is_none(),
            "不得回显模型 Key"
        );

        // 三角色都绑定 → 全部就绪
        fx.write_models("int-1", true, &["swarm", "btfly", "console"]);
        let ov = fx.overview();
        assert_eq!(ov["fields"]["model"]["apps_bound"], 3);
        assert!(issue_ids(&ov).is_empty(), "{:?}", issue_ids(&ov));
        assert_eq!(ov["status"], "ready");
        assert_eq!(ov["ready"], true);
        assert_eq!(ov["issue_count"], 0);
        assert_eq!(ov["fields"]["handoff"]["state"], "ok");
        assert_eq!(ov["fields"]["platform"]["state"], "ok");
        let text = ov.to_string();
        assert!(text.find("TOP-SECRET").is_none());
        assert!(text.find(model_secret).is_none());
        Ok(())
    }

    #[test]
    fn prepare_contest_create_builds_contest_and_handoff_scaffold() -> Result<()> {
        let fx = Fx::new();
        let start_ms = 1_768_000_000_000u64;
        let created = fx.archive.prepare_contest_create_at(
            "  2026-测试赛-二号  ",
            start_ms,
            &fx.layout,
            &fx.secret_dir,
        )?;
        let id = created["contest"].as_str().unwrap().to_string();
        assert!(id.starts_with("c-"), "{id}");
        assert_eq!(created["name"], "2026-测试赛-二号");
        assert_eq!(created["started_ms"], json!(start_ms));
        assert_eq!(created["scaffold_error"], Value::Null);
        let ov = &created["overview"];
        assert_eq!(ov["contest"], json!(id));
        assert_eq!(ov["fields"]["name"]["value"], "2026-测试赛-二号");
        assert_eq!(ov["fields"]["start"]["value_ms"], json!(start_ms));
        assert_eq!(ov["fields"]["handoff"]["exists"], true);
        assert_eq!(ov["fields"]["handoff"]["configured"], false);
        let dir = fx.data_root.join("handoff").join(&id);
        assert!(dir.join("inbox").is_dir());
        assert!(dir.join("outbox").is_dir());
        let ids = issue_ids(ov);
        assert!(ids.contains(&"handoff_unconfigured".to_string()), "{ids:?}");
        assert!(
            ids.contains(&"platform_unconfigured".to_string()),
            "{ids:?}"
        );
        // 旧赛事不受影响（仍是同一个默认目录、仍然没有交接配置）。
        assert_eq!(
            fx.archive
                .prepare_overview_at(&fx.contest, &fx.layout, &fx.secret_dir)?
                .pointer("/fields/handoff/configured"),
            Some(&json!(false))
        );

        // 开始时间缺省（0）→ 当前时间；非法名称/时间直接拒绝且不建赛事。
        let before = now();
        let auto =
            fx.archive
                .prepare_contest_create_at("自动时间赛事", 0, &fx.layout, &fx.secret_dir)?;
        let after = now();
        let started = auto["started_ms"].as_u64().unwrap();
        assert!(started >= before && started <= after, "{started}");
        assert!(
            fx.archive
                .prepare_contest_create_at("  ", 0, &fx.layout, &fx.secret_dir)
                .is_err()
        );
        assert!(
            fx.archive
                .prepare_contest_create_at("坏时间", 1, &fx.layout, &fx.secret_dir)
                .is_err()
        );
        assert!(
            fx.archive
                .prepare_contest_create_at("坏时间", u64::MAX, &fx.layout, &fx.secret_dir)
                .is_err()
        );
        Ok(())
    }
}
