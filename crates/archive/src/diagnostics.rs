//! 脱敏诊断包与组件状态卡（`.37` / C18 / C25 / C36）。
//!
//! - `diagnostics-status`：只读汇总组件状态卡（平台连接、蜂群、BTFly、录制/OBS、存储、后台/版本）。
//! - `diagnostics-export`：生成脱敏诊断 ZIP（`diagnostics.json`、`status-cards.json`、`summary.txt`）。
//!
//! 安全边界：只读本机配置/报告/安装目录与文件存在性，不读取或输出凭据、API Key、token、cookie；
//! 不含题面、日志正文、用户名与绝对路径（统一替换为 `<ROOT>` / `<HOME>` / `<WORKSPACE>`）。
//! 不使用压缩库：ZIP 以 stored + 标准 CRC32 手写，Windows 资源管理器与 Expand-Archive 可打开。
use crate::{
    Result,
    files::{check_file, digest, now, write_new},
    storage,
};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const STATUS_SCHEMA: &str = "astionax-diagnostics-status/1";
const EXPORT_SCHEMA: &str = "astionax-diagnostics/1";
const CARDS_SCHEMA: &str = "astionax-diagnostics-cards/1";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_SMALL_JSON: u64 = 2 * 1024 * 1024;
const FREE_FAIL_BYTES: u64 = 512 * 1024 * 1024;
const FREE_WARN_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const NOTES: &str = "只读汇总，不含题面、日志正文、凭据、API Key、Token、Cookie、用户名或绝对路径；无证据的组件标记为 unknown。";

/// `local-request` 入口：生产路径按当前可执行文件解析布局。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    request_at(&layout, &default_secret_dir(&layout), op, args)
}

fn default_secret_dir(layout: &Layout) -> PathBuf {
    crate::models::default_secret_dir()
        .unwrap_or_else(|_| layout.cache_dir().join("secrets-unavailable"))
}

/// 按 op 分发；布局与凭据目录由调用方注入，测试不触碰真实用户目录。
pub(crate) fn request_at(
    layout: &Layout,
    secret_dir: &Path,
    op: &str,
    args: &[String],
) -> Result<Value> {
    match op {
        "diagnostics-status" => {
            expect_args(args, op, 0)?;
            Ok(status_at(layout, secret_dir, now()))
        }
        "diagnostics-export" => {
            if args.len() > 1 {
                return Err(format!("{op} 参数数量错误").into());
            }
            if let Some(raw) = args.first() {
                let value: Value = serde_json::from_str(raw)
                    .map_err(|_| "诊断导出参数不是有效的 JSON".to_string())?;
                match value.as_object() {
                    Some(obj) if obj.is_empty() => {}
                    _ => return Err("diagnostics-export 仅支持空对象参数 {}".into()),
                }
            }
            export_at(layout, secret_dir, now())
        }
        _ => Err("无此诊断命令".into()),
    }
}

fn expect_args(args: &[String], op: &str, n: usize) -> Result<()> {
    if args.len() != n {
        return Err(format!("{op} 参数数量错误").into());
    }
    Ok(())
}

fn path_text(path: impl AsRef<Path>) -> String {
    let text = path.as_ref().to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

// ---------------------------------------------------------------------------
// 脱敏
// ---------------------------------------------------------------------------

struct Redactor {
    rules: Vec<(String, &'static str)>,
    usernames: Vec<String>,
}

fn replace_ascii_ci(haystack: &str, needle_lower: &str, placeholder: &str) -> String {
    if needle_lower.is_empty() {
        return haystack.to_string();
    }
    let lower = haystack.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut start = 0usize;
    let mut search = 0usize;
    while let Some(rel) = lower[search..].find(needle_lower) {
        let idx = search + rel;
        out.push_str(&haystack[start..idx]);
        out.push_str(placeholder);
        start = idx + needle_lower.len();
        search = start;
    }
    out.push_str(&haystack[start..]);
    out
}

fn path_boundary(chars: &[(usize, char)], i: usize) -> bool {
    match i.checked_sub(1).and_then(|j| chars.get(j)) {
        None => true,
        Some((_, c)) => !(c.is_alphanumeric() || matches!(c, '_' | '\\' | '/' | '.' | ':' | '-')),
    }
}

fn is_path_char(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(
            c,
            '"' | '\''
                | '<'
                | '>'
                | '|'
                | '*'
                | '?'
                | ','
                | ';'
                | ')'
                | '('
                | ']'
                | '['
                | '，'
                | '；'
                | '。'
                | '、'
        )
}

/// 找出文本中形如 `X:\...`、`X:/...`、`\\server\...`、`/home/...`、`/Users/...` 的绝对路径区间。
fn abs_path_at(chars: &[(usize, char)], i: usize) -> Option<(usize, &'static str)> {
    if !path_boundary(chars, i) {
        return None;
    }
    let rest: String = chars[i..].iter().take(12).map(|(_, c)| *c).collect();
    let lower = rest.to_ascii_lowercase();
    let c = chars[i].1;
    let is_drive = c.is_ascii_alphabetic()
        && lower.as_bytes().get(1) == Some(&b':')
        && matches!(lower.as_bytes().get(2), Some(b'\\' | b'/'));
    let is_unc = c == '\\' && lower.as_bytes().get(1) == Some(&b'\\');
    let is_unix_home = c == '/'
        && (lower.starts_with("/users/")
            || lower.starts_with("/home/")
            || lower.starts_with("/root/"));
    if !is_drive && !is_unc && !is_unix_home {
        return None;
    }
    let mut j = i;
    while j < chars.len() && is_path_char(chars[j].1) {
        j += 1;
    }
    let placeholder = if is_unix_home { "<HOME>" } else { "<ROOT>" };
    Some((j, placeholder))
}

fn scrub_paths(text: &str) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some((end, placeholder)) = abs_path_at(&chars, i) {
            out.push_str(placeholder);
            i = end;
        } else {
            out.push(chars[i].1);
            i += 1;
        }
    }
    out
}

fn has_absolute_path(text: &str) -> bool {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    (0..chars.len()).any(|i| abs_path_at(&chars, i).is_some())
}

impl Redactor {
    fn new(layout: &Layout) -> Self {
        let mut paths: Vec<(PathBuf, &'static str)> = Vec::new();
        if let Some(ws) = storage::configured_workspace(layout) {
            paths.push((ws.clone(), "<WORKSPACE>"));
            if let Ok(canon) = fs::canonicalize(&ws) {
                paths.push((canon, "<WORKSPACE>"));
            }
        }
        for (p, placeholder) in [
            (layout.install_root().to_path_buf(), "<ROOT>"),
            (layout.base_root().to_path_buf(), "<ROOT>"),
            (layout.data_root().to_path_buf(), "<ROOT>"),
            (layout.workspace_dir().to_path_buf(), "<WORKSPACE>"),
            (layout.default_workspace().to_path_buf(), "<WORKSPACE>"),
            (layout.settings_dir().to_path_buf(), "<ROOT>/settings"),
            (layout.recordings_dir().to_path_buf(), "<ROOT>/recordings"),
            (layout.exports_dir().to_path_buf(), "<ROOT>/exports"),
            (layout.backups_dir().to_path_buf(), "<ROOT>/backups"),
            (layout.logs_dir().to_path_buf(), "<ROOT>/logs"),
            (layout.cache_dir().to_path_buf(), "<ROOT>/cache"),
        ] {
            paths.push((p, placeholder));
        }
        let mut rules: Vec<(String, &'static str)> = Vec::new();
        for (p, placeholder) in paths {
            let text = path_text(&p);
            let trimmed = text.trim_end_matches(['\\', '/']);
            if trimmed.len() >= 3 {
                rules.push((trimmed.to_ascii_lowercase(), placeholder));
            }
            if text.len() >= 3 && text != trimmed {
                rules.push((text.to_ascii_lowercase(), placeholder));
            }
        }
        let mut homes: Vec<PathBuf> = Vec::new();
        for key in ["USERPROFILE", "HOME"] {
            if let Some(v) = std::env::var_os(key)
                && !v.is_empty()
            {
                homes.push(PathBuf::from(v));
            }
        }
        if let (Some(drive), Some(path)) =
            (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
            && !drive.is_empty()
            && !path.is_empty()
        {
            let mut joined = PathBuf::from(drive);
            joined.push(path);
            homes.push(joined);
        }
        for home in homes {
            let text = path_text(&home);
            let trimmed = text.trim_end_matches(['\\', '/']);
            if trimmed.len() >= 3 {
                rules.push((trimmed.to_ascii_lowercase(), "<HOME>"));
            }
            if let Ok(canon) = fs::canonicalize(&home) {
                let canon_text = path_text(&canon);
                let canon_trimmed = canon_text.trim_end_matches(['\\', '/']);
                if canon_trimmed.len() >= 3 {
                    rules.push((canon_trimmed.to_ascii_lowercase(), "<HOME>"));
                }
            }
        }
        rules.sort_by_key(|rule| std::cmp::Reverse(rule.0.len()));
        rules.dedup_by(|a, b| a.0 == b.0);
        let mut usernames: Vec<String> = Vec::new();
        for key in ["USERNAME", "USER", "LOGNAME"] {
            if let Ok(v) = std::env::var(key) {
                let name = v.trim().to_ascii_lowercase();
                if name.len() >= 3 && !usernames.contains(&name) {
                    usernames.push(name);
                }
            }
        }
        Self { rules, usernames }
    }

    fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for (needle, placeholder) in &self.rules {
            out = replace_ascii_ci(&out, needle, placeholder);
        }
        out = scrub_paths(&out);
        for name in &self.usernames {
            out = replace_ascii_ci(&out, name, "<USER>");
        }
        out
    }

    fn redact_value(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                let cleaned = self.redact(text);
                if cleaned != *text {
                    *text = cleaned;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.redact_value(item);
                }
            }
            Value::Object(map) => {
                for item in map.values_mut() {
                    self.redact_value(item);
                }
            }
            _ => {}
        }
    }

    /// 脱敏失败即关闭：发现任何已知路径、用户名或绝对路径模式都视为泄漏。
    fn leaks(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        if self.rules.iter().any(|(needle, _)| lower.contains(needle)) {
            return true;
        }
        if self.usernames.iter().any(|name| lower.contains(name)) {
            return true;
        }
        has_absolute_path(text)
    }
}

// ---------------------------------------------------------------------------
// 状态卡
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn card(
    id: &str,
    label: &str,
    state: &str,
    source: &str,
    last_success_ms: Option<u64>,
    last_error_ms: Option<u64>,
    detail: String,
    evidence: Value,
) -> Value {
    json!({
        "id": id,
        "label": label,
        "state": state,
        "source": source,
        "last_success_ms": last_success_ms,
        "last_error_ms": last_error_ms,
        "detail": detail,
        "evidence": evidence,
    })
}

fn read_small_json(path: &Path) -> Option<Value> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SMALL_JSON {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn status_at(layout: &Layout, secret_dir: &Path, generated_ms: u64) -> Value {
    let redactor = Redactor::new(layout);
    let mut cards = vec![
        platform_card(layout),
        swarm_card(layout, secret_dir),
        btfly_card(layout, secret_dir),
        recording_card(layout),
        storage_card(layout, generated_ms),
        backend_card(layout, generated_ms),
    ];
    for item in &mut cards {
        redactor.redact_value(item);
    }
    let mut ok = 0u64;
    let mut warn = 0u64;
    let mut fail = 0u64;
    let mut unknown = 0u64;
    for item in &cards {
        match item["state"].as_str() {
            Some("ok") => ok += 1,
            Some("warn") => warn += 1,
            Some("fail") => fail += 1,
            _ => unknown += 1,
        }
    }
    let mut status = json!({
        "schema": STATUS_SCHEMA,
        "generated_ms": generated_ms,
        "version": APP_VERSION,
        "redacted": true,
        "notes": NOTES,
        "summary": {"ok": ok, "warn": warn, "fail": fail, "unknown": unknown},
        "cards": cards,
    });
    redactor.redact_value(&mut status);
    status
}

fn platform_card(layout: &Layout) -> Value {
    let settings = layout.settings_dir();
    let global = read_small_json(&settings.join("platform.json"))
        .filter(|v| v.get("schema").and_then(Value::as_str) == Some("ccb-platform/1"));
    let bindings = read_small_json(&settings.join("platform").join("bindings.json"))
        .filter(|v| v.get("schema").and_then(Value::as_str) == Some("ccb-platform-bindings/1"))
        .and_then(|v| v.get("bindings").and_then(Value::as_object).cloned())
        .unwrap_or_default();
    let global_kind = global
        .as_ref()
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .is_some();
    if bindings.is_empty() {
        if global_kind {
            return card(
                "platform",
                "平台连接",
                "unknown",
                "settings/platform.json",
                None,
                None,
                "平台配置存在，尚无赛事绑定或连通性自检记录".into(),
                json!({"configured": true, "bindings": 0}),
            );
        }
        return card(
            "platform",
            "平台连接",
            "warn",
            "settings/platform.json",
            None,
            None,
            "尚未配置平台（无 platform.json 与平台绑定）".into(),
            json!({"configured": false, "bindings": 0}),
        );
    }
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut paused = 0usize;
    let mut unchecked = 0usize;
    let mut last_ok: Option<u64> = None;
    let mut last_err: Option<u64> = None;
    let mut kinds_known = false;
    for binding in bindings.values() {
        let kind = binding
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(kind, "ctfd" | "chunqiu") || binding.get("base_url").is_some() {
            kinds_known = true;
        }
        let is_paused = binding
            .get("paused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let gate = binding.get("gate");
        let gate_status = gate
            .and_then(|g| g.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let checked = gate
            .and_then(|g| g.get("checked_ms"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);
        if is_paused {
            paused += 1;
            if let Some(ms) = checked {
                last_err = Some(last_err.map_or(ms, |cur| cur.max(ms)));
            }
        } else if gate_status == "failed" {
            failed += 1;
            if let Some(ms) = checked {
                last_err = Some(last_err.map_or(ms, |cur| cur.max(ms)));
            }
        } else if gate_status == "ok" && kind != "chunqiu" {
            ok += 1;
            if let Some(ms) = checked {
                last_ok = Some(last_ok.map_or(ms, |cur| cur.max(ms)));
            }
        } else {
            unchecked += 1;
        }
    }
    let total = bindings.len();
    let evidence = json!({
        "configured": global_kind || kinds_known,
        "bindings": total,
        "ok": ok,
        "failed": failed,
        "paused": paused,
        "unchecked": unchecked,
    });
    if failed + paused > 0 {
        let detail = format!(
            "{total} 个平台绑定中 {} 个异常（失败 {failed}，暂停 {paused}），另有 {unchecked} 个待自检",
            failed + paused
        );
        card(
            "platform",
            "平台连接",
            "fail",
            "settings/platform/bindings.json",
            None,
            last_err,
            detail,
            evidence,
        )
    } else if ok > 0 && unchecked == 0 {
        card(
            "platform",
            "平台连接",
            "ok",
            "settings/platform/bindings.json",
            last_ok,
            None,
            format!("{ok} 个赛事平台自检通过"),
            evidence,
        )
    } else if ok > 0 {
        card(
            "platform",
            "平台连接",
            "warn",
            "settings/platform/bindings.json",
            last_ok,
            None,
            format!("{total} 个平台绑定中 {ok} 个已通过，{unchecked} 个待自检或未验证"),
            evidence,
        )
    } else {
        card(
            "platform",
            "平台连接",
            "unknown",
            "settings/platform/bindings.json",
            None,
            None,
            format!("{total} 个平台绑定尚无自检通过记录（{unchecked} 个待自检或未验证）"),
            evidence,
        )
    }
}

fn models_info_for(layout: &Layout, secret_dir: &Path) -> Option<Value> {
    crate::models::request_at(layout, secret_dir, "models-info", &[]).ok()
}

fn env_flags(models: Option<&Value>, app: &str) -> (Option<bool>, Option<bool>) {
    let Some(file) = models.and_then(|m| m.get("files")) else {
        return (None, None);
    };
    let key = match app {
        "swarm" => "swarm_env",
        _ => "btfly_env",
    };
    let Some(entry) = file.get(key) else {
        return (None, None);
    };
    (
        entry.get("exists").and_then(Value::as_bool),
        entry.get("has_model_config").and_then(Value::as_bool),
    )
}

fn app_status(models: Option<&Value>, app: &str) -> (String, Option<u64>) {
    let status = models
        .and_then(|m| m.get("apps"))
        .and_then(|a| a.get(app))
        .and_then(|a| a.get("status"));
    let Some(status) = status else {
        return (String::new(), None);
    };
    (
        status
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        status.get("checked_ms").and_then(Value::as_u64),
    )
}

#[allow(clippy::too_many_arguments)]
fn component_model_card(
    id: &str,
    label: &str,
    installed: bool,
    missing_detail: &str,
    executable: bool,
    exe_detail: &str,
    source: &str,
    extra_evidence: Value,
    models: Option<&Value>,
    app: &str,
) -> Value {
    let (env_exists, file_config) = env_flags(models, app);
    let (status_state, checked_ms) = app_status(models, app);
    let model_written = match file_config {
        Some(v) => Some(v),
        None => match status_state.as_str() {
            "verified" | "saved" => Some(true),
            "unconfigured" => Some(false),
            _ => None,
        },
    };
    let mut evidence = json!({
        "installed": installed,
        "executable": executable,
        "env_exists": env_exists,
        "model_config_written": model_written,
        "models_status": if status_state.is_empty() { Value::Null } else { json!(status_state) },
    });
    if let (Some(obj), Some(extra)) = (evidence.as_object_mut(), extra_evidence.as_object()) {
        for (key, value) in extra {
            obj.insert(key.clone(), value.clone());
        }
    }
    if !installed {
        return card(
            id,
            label,
            "warn",
            source,
            None,
            None,
            missing_detail.to_string(),
            evidence,
        );
    }
    if !executable {
        return card(
            id,
            label,
            "fail",
            source,
            None,
            None,
            exe_detail.to_string(),
            evidence,
        );
    }
    let (state, detail, last_ok, last_err) = if model_written == Some(true) {
        match status_state.as_str() {
            "verified" => (
                "ok",
                "已安装，模型配置已写入，最近连接检查通过",
                checked_ms,
                None,
            ),
            "failed" => (
                "warn",
                "已安装，模型配置已写入，但最近连接检查失败",
                None,
                checked_ms,
            ),
            "saved" => ("ok", "已安装，模型配置已写入（尚未做连接检查）", None, None),
            "changed" => (
                "warn",
                "已安装，模型配置已写入，但配置在外部变更，待重新保存",
                None,
                None,
            ),
            _ => ("ok", "已安装，模型配置已写入", None, None),
        }
    } else if model_written == Some(false) {
        ("warn", "已安装，模型配置尚未写入", None, None)
    } else {
        ("unknown", "已安装，无法读取模型配置状态", None, None)
    };
    card(
        id,
        label,
        state,
        source,
        last_ok,
        last_err,
        detail.into(),
        evidence,
    )
}

fn swarm_card(layout: &Layout, secret_dir: &Path) -> Value {
    let ext = layout.install_root().join("01-Swarm").join("extension");
    let dir_exists = ext.is_dir();
    let exe = ext.join(".venv").join("Scripts").join("python.exe");
    let executable = exe.is_file() && fs::File::open(&exe).is_ok();
    let models = models_info_for(layout, secret_dir);
    component_model_card(
        "swarm",
        "蜂群",
        dir_exists,
        "未安装：缺少 01-Swarm/extension 目录",
        executable,
        "已存在 01-Swarm/extension，但未找到可读的 .venv/Scripts/python.exe",
        "01-Swarm/extension",
        json!({}),
        models.as_ref(),
        "swarm",
    )
}

fn btfly_card(layout: &Layout, secret_dir: &Path) -> Value {
    let root = layout.install_root();
    let app_dir = root.join("03-BTFly").join("application");
    let dir_exists = app_dir.is_dir();
    let exe = app_dir.join("CTF-BTFly.exe");
    let executable = exe.is_file() && fs::File::open(&exe).is_ok();
    let config_dir = root.join("03-BTFly").join("config").is_dir();
    let models = models_info_for(layout, secret_dir);
    component_model_card(
        "btfly",
        "BTFly",
        dir_exists,
        "未安装：缺少 03-BTFly/application 目录",
        executable,
        "已存在 03-BTFly/application，但 CTF-BTFly.exe 缺失或不可读",
        "03-BTFly/application",
        json!({"config_dir": config_dir}),
        models.as_ref(),
        "btfly",
    )
}

fn recording_card(layout: &Layout) -> Value {
    let report = crate::health::request_at(layout, "env-report", &[]).unwrap_or(Value::Null);
    let report_state = report
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let checked_ms = report.get("checked_at_ms").and_then(Value::as_u64);
    let issues = report
        .get("issues")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let relevant: Vec<Value> = issues
        .iter()
        .filter(|item| {
            let hay = format!(
                "{} {} {}",
                item.get("name").and_then(Value::as_str).unwrap_or(""),
                item.get("detail").and_then(Value::as_str).unwrap_or(""),
                item.get("fix").and_then(Value::as_str).unwrap_or("")
            )
            .to_ascii_lowercase();
            hay.contains("obs")
                || hay.contains("录制")
                || hay.contains("录屏")
                || hay.contains("recording")
        })
        .map(|item| {
            json!({
                "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
                "status": item.get("status").and_then(Value::as_str).unwrap_or(""),
                "detail": item.get("detail").and_then(Value::as_str).unwrap_or(""),
            })
        })
        .collect();
    let evidence = json!({
        "report_state": report_state,
        "checked_ms": checked_ms,
        "related_items": relevant,
    });
    if !relevant.is_empty() {
        let failed = relevant.iter().any(|item| {
            item["status"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("FAIL"))
        });
        let warned = relevant.iter().any(|item| {
            item["status"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("WARN"))
        });
        let names: Vec<String> = relevant
            .iter()
            .take(3)
            .map(|item| {
                let name = item["name"].as_str().unwrap_or("未命名检查项");
                truncate_chars(name, 60)
            })
            .collect();
        let state = if failed {
            "fail"
        } else if warned {
            "warn"
        } else {
            "ok"
        };
        let detail = format!(
            "环境检查含 {} 项录制/OBS 相关项：{}",
            relevant.len(),
            names.join("；")
        );
        return card(
            "recording",
            "录制 / OBS",
            state,
            "health:env-report",
            (state == "ok").then_some(checked_ms).flatten(),
            (state != "ok").then_some(checked_ms).flatten(),
            detail,
            evidence,
        );
    }
    let detail = match report_state.as_str() {
        "ok" => "环境检查已通过，但报告未包含 OBS/录制专项检查项".to_string(),
        "warn" => "环境检查有提示项，但未包含 OBS/录制专项检查项".to_string(),
        "fail" => "环境检查有失败项，但未包含 OBS/录制专项检查项".to_string(),
        "missing" => "无录制/OBS 状态证据（尚未运行环境检查）".to_string(),
        "stale" => "无录制/OBS 状态证据（环境检查报告已过期）".to_string(),
        "corrupt" => "无录制/OBS 状态证据（环境检查报告损坏）".to_string(),
        "other_root" => "无录制/OBS 状态证据（报告来自旧安装位置）".to_string(),
        _ => "无录制/OBS 状态证据（无法读取环境检查报告）".to_string(),
    };
    card(
        "recording",
        "录制 / OBS",
        "unknown",
        "health:env-report",
        None,
        None,
        detail,
        evidence,
    )
}

fn bytes_mib(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

fn storage_card(layout: &Layout, checked_ms: u64) -> Value {
    let free_bytes = ccb_win_platform::available_bytes(layout.data_root()).ok();
    let workspace = storage::configured_workspace(layout);
    let workspace_present = workspace.as_deref().is_some_and(|p| p.is_dir());
    let (workspace_files, workspace_bytes) = match workspace.as_deref() {
        Some(p) if workspace_present => {
            let (files, bytes) = storage::tree_stats(p);
            (Some(files), Some(bytes))
        }
        _ => (None, None),
    };
    let evidence = json!({
        "free_bytes": free_bytes,
        "workspace_configured": workspace.is_some(),
        "workspace_present": workspace_present,
        "workspace_bytes": workspace_bytes,
        "workspace_files": workspace_files,
    });
    let (state, detail) = match free_bytes {
        None => ("unknown", "无法读取数据目录所在磁盘的可用空间".to_string()),
        Some(free) if free < FREE_FAIL_BYTES => {
            ("fail", format!("磁盘可用空间不足：{} MiB", bytes_mib(free)))
        }
        Some(free) if free < FREE_WARN_BYTES => {
            ("warn", format!("磁盘可用空间偏低：{} MiB", bytes_mib(free)))
        }
        Some(_) if workspace.is_none() => ("warn", "尚未选择工作区".to_string()),
        Some(_) if !workspace_present => ("warn", "已配置的工作区目录不存在".to_string()),
        Some(free) => (
            "ok",
            format!(
                "可用空间 {} MiB；工作区已关联（{} 字节 / {} 个文件）",
                bytes_mib(free),
                workspace_bytes.unwrap_or(0),
                workspace_files.unwrap_or(0)
            ),
        ),
    };
    let last_success = (state == "ok").then_some(checked_ms);
    let last_error = (state == "fail").then_some(checked_ms);
    card(
        "storage",
        "存储",
        state,
        "storage-info",
        last_success,
        last_error,
        detail,
        evidence,
    )
}

fn backend_card(layout: &Layout, checked_ms: u64) -> Value {
    let root = layout.install_root();
    let install_state = read_small_json(&root.join("04-Setup").join("install-state.json"));
    let install_version = install_state
        .as_ref()
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let layout_kind = if install_state.is_some() {
        "installed"
    } else {
        "dev"
    };
    let layout_label = if layout_kind == "installed" {
        "安装版"
    } else {
        "开发版"
    };
    let version_label = install_version.as_deref().unwrap_or("未记录");
    let evidence = json!({
        "version": APP_VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "layout": layout_kind,
        "install_version": install_version,
        "layout_redirected": layout.redirected(),
    });
    card(
        "backend",
        "后台与版本",
        "ok",
        "archive-backend",
        Some(checked_ms),
        None,
        format!("归档后台可响应；程序版本 {APP_VERSION}；{layout_label}；安装版本 {version_label}"),
        evidence,
    )
}

// ---------------------------------------------------------------------------
// 诊断导出（脱敏 ZIP）
// ---------------------------------------------------------------------------

fn utc_stamp(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{ms} ms"),
            |v| v.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        )
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.replace(['\r', '\n', '\t'], " ");
    truncate_chars(flat.trim(), max)
}

fn summary_text(generated_ms: u64, meta: &Value, cards: &Value, summary: &Value) -> String {
    let mut out = String::new();
    out.push_str("Astionax 诊断摘要（脱敏）\n");
    out.push_str(&format!("生成时间: {}\n", utc_stamp(generated_ms)));
    out.push_str(&format!("程序版本: {APP_VERSION}\n"));
    out.push_str(&format!(
        "系统: {} / {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!(
        "工作区关联: {}\n",
        if meta["workspace_linked"].as_bool() == Some(true) {
            "是"
        } else {
            "否"
        }
    ));
    out.push_str(
        "说明: 本摘要不含题面、日志正文、凭据、API Key、Token、Cookie、用户名或绝对路径。\n",
    );
    out.push_str(&format!(
        "组件汇总: 正常 {} · 提示 {} · 失败 {} · 未知 {}\n\n",
        summary["ok"].as_u64().unwrap_or(0),
        summary["warn"].as_u64().unwrap_or(0),
        summary["fail"].as_u64().unwrap_or(0),
        summary["unknown"].as_u64().unwrap_or(0)
    ));
    if let Some(list) = cards.as_array() {
        for item in list {
            let state = item["state"].as_str().unwrap_or("unknown");
            let label = match state {
                "ok" => "正常",
                "warn" => "提示",
                "fail" => "失败",
                _ => "未知",
            };
            out.push_str(&format!(
                "[{label}] {}（{}）: {}\n",
                one_line(item["label"].as_str().unwrap_or(""), 40),
                one_line(item["id"].as_str().unwrap_or(""), 24),
                one_line(item["detail"].as_str().unwrap_or(""), 400)
            ));
            out.push_str(&format!(
                "    来源: {}\n",
                one_line(item["source"].as_str().unwrap_or(""), 80)
            ));
            if let Some(ms) = item["last_success_ms"].as_u64() {
                out.push_str(&format!("    最近成功: {}\n", utc_stamp(ms)));
            }
            if let Some(ms) = item["last_error_ms"].as_u64() {
                out.push_str(&format!("    最近异常: {}\n", utc_stamp(ms)));
            }
        }
    }
    out
}

fn export_at(layout: &Layout, secret_dir: &Path, generated_ms: u64) -> Result<Value> {
    let redactor = Redactor::new(layout);
    let status = status_at(layout, secret_dir, generated_ms);
    let cards = status.get("cards").cloned().unwrap_or_else(|| json!([]));
    let summary = status.get("summary").cloned().unwrap_or(Value::Null);
    let workspace_linked = storage::configured_workspace(layout).is_some();
    let meta = json!({
        "app": "astionax-control",
        "schema": EXPORT_SCHEMA,
        "generated_ms": generated_ms,
        "version": APP_VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "workspace_linked": workspace_linked,
        "redacted": true,
        "notes": NOTES,
    });
    let diagnostics = json!({
        "schema": EXPORT_SCHEMA,
        "generated_ms": generated_ms,
        "version": APP_VERSION,
        "meta": meta,
        "status": status,
    });
    let cards_doc = json!({
        "schema": CARDS_SCHEMA,
        "generated_ms": generated_ms,
        "version": APP_VERSION,
        "summary": summary,
        "cards": cards,
    });
    let mut diagnostics_text = serde_json::to_string_pretty(&diagnostics)?;
    diagnostics_text.push('\n');
    let mut cards_text = serde_json::to_string_pretty(&cards_doc)?;
    cards_text.push('\n');
    let summary_text = summary_text(generated_ms, &diagnostics["meta"], &cards, &summary);
    let entries: Vec<(&str, Vec<u8>)> = vec![
        ("diagnostics.json", diagnostics_text.into_bytes()),
        ("status-cards.json", cards_text.into_bytes()),
        ("summary.txt", summary_text.into_bytes()),
    ];
    for (name, data) in &entries {
        let text = String::from_utf8_lossy(data);
        if redactor.leaks(&text) {
            return Err(format!("诊断包条目 {name} 脱敏校验未通过，已中止导出").into());
        }
    }
    let zip = build_zip(&entries, generated_ms)?;
    let count = verify_zip(&zip)?;
    if count != entries.len() {
        return Err("诊断 ZIP 结构校验失败".into());
    }
    let zip_sha = digest(&zip);
    let dir = layout.exports_dir();
    fs::create_dir_all(&dir)?;
    let stamp = chrono::DateTime::from_timestamp_millis(generated_ms as i64)
        .ok_or("无法生成诊断包时间戳")?
        .format("%Y%m%d-%H%M%S")
        .to_string();
    let mut name = format!("astionax-diagnostics-{stamp}.zip");
    let mut suffix = 1u32;
    while dir.join(&name).try_exists()? {
        name = format!("astionax-diagnostics-{stamp}-{suffix}.zip");
        suffix += 1;
        if suffix > 999 {
            return Err("诊断包文件名冲突过多".into());
        }
    }
    let final_path = dir.join(&name);
    let tmp = dir.join(format!(
        ".{name}.{}.{}.partial",
        std::process::id(),
        generated_ms
    ));
    let write_result = (|| -> Result<()> {
        write_new(&tmp, &zip)?;
        check_file(&tmp, &zip_sha, zip.len() as u64)?;
        fs::rename(&tmp, &final_path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result?;
    let entry_rows: Vec<Value> = entries
        .iter()
        .map(|(name, data)| json!({"name": name, "bytes": data.len(), "sha256": digest(data)}))
        .collect();
    Ok(json!({
        "ok": true,
        "path": path_text(&final_path),
        "bytes": zip.len(),
        "sha256": zip_sha,
        "entries": entries.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        "entry_bytes": entry_rows,
        "generated_ms": generated_ms,
    }))
}

// ---------------------------------------------------------------------------
// 手写 stored ZIP + CRC32（不引入 zip 依赖）
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

fn dos_datetime(ms: u64) -> (u16, u16) {
    let total_secs = ms / 1000;
    let days = (total_secs / 86_400) as i64;
    let sod = total_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let year = year.clamp(1980, 2107) as u16;
    let month = month.clamp(1, 12) as u16;
    let day = day.clamp(1, 31) as u16;
    let hour = ((sod / 3600) as u16).min(23);
    let minute = (((sod % 3600) / 60) as u16).min(59);
    let second = (((sod % 60) / 2) as u16).min(29);
    let date = ((year - 1980) << 9) | (month << 5) | day;
    let time = (hour << 11) | (minute << 5) | second;
    (time, date)
}

fn build_zip(entries: &[(&str, Vec<u8>)], generated_ms: u64) -> Result<Vec<u8>> {
    let (time, date) = dos_datetime(generated_ms);
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let mut records: Vec<(&[u8], u32, u32, u32)> = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        if name_bytes.is_empty()
            || !name.is_ascii()
            || name_bytes.len() > usize::from(u16::MAX)
            || data.len() > u32::MAX as usize
        {
            return Err("诊断 ZIP 条目名称或大小无效".into());
        }
        let crc = crc32(data);
        let size = data.len() as u32;
        let offset = u32::try_from(out.len()).map_err(|_| "诊断 ZIP 超过 4 GiB")?;
        push_u32(&mut out, 0x0403_4b50);
        push_u16(&mut out, 20);
        push_u16(&mut out, 0x0800);
        push_u16(&mut out, 0);
        push_u16(&mut out, time);
        push_u16(&mut out, date);
        push_u32(&mut out, crc);
        push_u32(&mut out, size);
        push_u32(&mut out, size);
        push_u16(&mut out, name_bytes.len() as u16);
        push_u16(&mut out, 0);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
        records.push((name_bytes, crc, size, offset));
    }
    let cd_offset = u32::try_from(out.len()).map_err(|_| "诊断 ZIP 超过 4 GiB")?;
    for (name_bytes, crc, size, offset) in &records {
        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 20);
        push_u16(&mut central, 20);
        push_u16(&mut central, 0x0800);
        push_u16(&mut central, 0);
        push_u16(&mut central, time);
        push_u16(&mut central, date);
        push_u32(&mut central, *crc);
        push_u32(&mut central, *size);
        push_u32(&mut central, *size);
        push_u16(&mut central, name_bytes.len() as u16);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u32(&mut central, 0);
        push_u32(&mut central, *offset);
        central.extend_from_slice(name_bytes);
    }
    let cd_size = u32::try_from(central.len()).map_err(|_| "诊断 ZIP 目录过大")?;
    out.extend_from_slice(&central);
    push_u32(&mut out, 0x0605_4b50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, records.len() as u16);
    push_u16(&mut out, records.len() as u16);
    push_u32(&mut out, cd_size);
    push_u32(&mut out, cd_offset);
    push_u16(&mut out, 0);
    Ok(out)
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// 结构自检：核对本地文件头、中央目录、EOCD 与每条 CRC。
fn verify_zip(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < 22 {
        return Err("诊断 ZIP 过短".into());
    }
    let eocd_pos = (0..=bytes.len() - 22)
        .rev()
        .find(|&i| read_u32(bytes, i) == Some(0x0605_4b50))
        .ok_or("诊断 ZIP 缺少中央目录结束记录")?;
    let count = usize::from(read_u16(bytes, eocd_pos + 10).ok_or("诊断 ZIP EOCD 损坏")?);
    let cd_size = read_u32(bytes, eocd_pos + 12).ok_or("诊断 ZIP EOCD 损坏")? as usize;
    let cd_offset = read_u32(bytes, eocd_pos + 16).ok_or("诊断 ZIP EOCD 损坏")? as usize;
    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > eocd_pos)
    {
        return Err("诊断 ZIP 中央目录越界".into());
    }
    let mut pos = cd_offset;
    let mut verified = 0usize;
    for _ in 0..count {
        if read_u32(bytes, pos) != Some(0x0201_4b50) {
            return Err("诊断 ZIP 中央目录签名错误".into());
        }
        let flags = read_u16(bytes, pos + 8).ok_or("诊断 ZIP 中央目录损坏")?;
        let method = read_u16(bytes, pos + 10).ok_or("诊断 ZIP 中央目录损坏")?;
        let crc = read_u32(bytes, pos + 16).ok_or("诊断 ZIP 中央目录损坏")?;
        let comp = read_u32(bytes, pos + 20).ok_or("诊断 ZIP 中央目录损坏")? as usize;
        let uncomp = read_u32(bytes, pos + 24).ok_or("诊断 ZIP 中央目录损坏")? as usize;
        let name_len = usize::from(read_u16(bytes, pos + 28).ok_or("诊断 ZIP 中央目录损坏")?);
        let extra_len = usize::from(read_u16(bytes, pos + 30).ok_or("诊断 ZIP 中央目录损坏")?);
        let comment_len = usize::from(read_u16(bytes, pos + 32).ok_or("诊断 ZIP 中央目录损坏")?);
        let local_offset = read_u32(bytes, pos + 42).ok_or("诊断 ZIP 中央目录损坏")? as usize;
        let name = bytes
            .get(pos + 46..pos + 46 + name_len)
            .ok_or("诊断 ZIP 名称越界")?;
        if flags & 0x0800 == 0 || method != 0 || comp != uncomp {
            return Err("诊断 ZIP 条目未标记 UTF-8 或不是 stored 存储".into());
        }
        if read_u32(bytes, local_offset) != Some(0x0403_4b50) {
            return Err("诊断 ZIP 本地文件头签名错误".into());
        }
        let local_crc = read_u32(bytes, local_offset + 14).ok_or("诊断 ZIP 本地头损坏")?;
        let local_comp = read_u32(bytes, local_offset + 18).ok_or("诊断 ZIP 本地头损坏")? as usize;
        let local_uncomp =
            read_u32(bytes, local_offset + 22).ok_or("诊断 ZIP 本地头损坏")? as usize;
        let local_name_len =
            usize::from(read_u16(bytes, local_offset + 26).ok_or("诊断 ZIP 本地头损坏")?);
        let local_extra_len =
            usize::from(read_u16(bytes, local_offset + 28).ok_or("诊断 ZIP 本地头损坏")?);
        let local_name = bytes
            .get(local_offset + 30..local_offset + 30 + local_name_len)
            .ok_or("诊断 ZIP 本地名称越界")?;
        if local_name != name || local_crc != crc || local_comp != comp || local_uncomp != uncomp {
            return Err("诊断 ZIP 本地文件头与中央目录不一致".into());
        }
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data = bytes
            .get(data_start..data_start + comp)
            .ok_or("诊断 ZIP 数据越界")?;
        if crc32(data) != crc {
            return Err("诊断 ZIP CRC 校验失败".into());
        }
        pos += 46 + name_len + extra_len + comment_len;
        verified += 1;
    }
    if verified != count {
        return Err("诊断 ZIP 条目数不一致".into());
    }
    if pos != cd_offset + cd_size {
        return Err("诊断 ZIP 中央目录长度不一致".into());
    }
    Ok(verified)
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
                "ccb-diag-{}-{}-{}",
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
                    .starts_with("ccb-diag-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn layout_for(root: &Path) -> Layout {
        Layout::resolve_with(&root.join("app").join("ccb-desktop.exe"), None)
    }

    fn write(path: &Path, data: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, data).unwrap();
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn extract_zip(zip: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let eocd = (0..=zip.len() - 22)
            .rev()
            .find(|&i| read_u32(zip, i) == Some(0x0605_4b50))
            .unwrap();
        let count = usize::from(read_u16(zip, eocd + 10).unwrap());
        let mut pos = read_u32(zip, eocd + 16).unwrap() as usize;
        for _ in 0..count {
            let name_len = usize::from(read_u16(zip, pos + 28).unwrap());
            let extra_len = usize::from(read_u16(zip, pos + 30).unwrap());
            let comment_len = usize::from(read_u16(zip, pos + 32).unwrap());
            let comp = read_u32(zip, pos + 20).unwrap() as usize;
            let local_offset = read_u32(zip, pos + 42).unwrap() as usize;
            let name = String::from_utf8(zip[pos + 46..pos + 46 + name_len].to_vec()).unwrap();
            let local_name_len = usize::from(read_u16(zip, local_offset + 26).unwrap());
            let local_extra_len = usize::from(read_u16(zip, local_offset + 28).unwrap());
            let start = local_offset + 30 + local_name_len + local_extra_len;
            out.push((name, zip[start..start + comp].to_vec()));
            pos += 46 + name_len + extra_len + comment_len;
        }
        out
    }

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn dos_timestamp_encodes_utc_calendar() {
        // 2026-12-26 22:00:00 UTC = 1798322400000 ms
        let (time, date) = dos_datetime(1_798_322_400_000);
        assert_eq!(date >> 9, 46, "2026 - 1980");
        assert_eq!((date >> 5) & 0x0F, 12);
        assert_eq!(date & 0x1F, 26);
        assert_eq!(time >> 11, 22);
        assert_eq!((time >> 5) & 0x3F, 0);
        assert_eq!(time & 0x1F, 0);
    }

    #[test]
    fn zip_structure_crc_and_extraction_are_standard() {
        let entries: Vec<(&str, Vec<u8>)> = vec![
            ("a.txt", b"hello diagnostics".to_vec()),
            ("nested/b.json", br#"{"ok":true}"#.to_vec()),
            ("empty.txt", Vec::new()),
        ];
        let generated_ms = 1_798_322_400_000;
        let zip = build_zip(&entries, generated_ms).unwrap();
        assert_eq!(&zip[..4], &[0x50, 0x4b, 0x03, 0x04], "本地文件头签名");
        assert_eq!(verify_zip(&zip).unwrap(), 3);
        // 中央目录签名位于数据之后
        assert!(zip.windows(4).any(|w| w == [0x50, 0x4b, 0x01, 0x02]));
        // EOCD 结尾
        assert_eq!(
            &zip[zip.len() - 22..zip.len() - 18],
            &[0x50, 0x4b, 0x05, 0x06]
        );
        let extracted = extract_zip(&zip);
        assert_eq!(extracted.len(), 3);
        for ((name, data), entry) in entries.iter().zip(extracted.iter()) {
            assert_eq!(entry.0, *name);
            assert_eq!(entry.1, *data);
        }
        // 损坏数据字节后 CRC 自检必须失败
        let mut bad = zip.clone();
        let idx = bad
            .windows(5)
            .position(|w| w == b"hello")
            .expect("finding payload bytes");
        bad[idx] ^= 0xFF;
        assert!(verify_zip(&bad).is_err());
        // 使用标准 zipfile 读取（若本机有 python）
        let dir = Temp::new();
        let path = dir.path().join("probe.zip");
        fs::write(&path, &zip).unwrap();
        let script = "import sys, zipfile\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nnames=z.namelist()\nassert names==['a.txt','nested/b.json','empty.txt'], names\nassert z.read('a.txt')==b'hello diagnostics'\nprint('zipfile-ok', names)\n";
        let mut checked = false;
        for program in ["python", "python3", "py"] {
            let mut cmd = std::process::Command::new(program);
            if program == "py" {
                cmd.arg("-3");
            }
            cmd.arg("-c").arg(script).arg(&path);
            if let Ok(output) = cmd.output()
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                assert!(text.contains("zipfile-ok"), "{text}");
                println!("python zipfile 验证通过: {text}");
                checked = true;
                break;
            }
        }
        if !checked {
            println!("未找到 python，跳过 python zipfile 交叉验证（Rust 结构校验已通过）");
        }
    }

    fn seed_layout(root: &Path) -> Layout {
        let layout = layout_for(root);
        let ws = layout.default_workspace();
        let ws_id = "0123456789abcdef0123456789abcdef";
        write(
            &ws.join(".ccb"),
            format!("CCB-LOCAL-ARCHIVE-2\n{ws_id}\n").as_bytes(),
        );
        write(&ws.join(".lock"), b"");
        let prefs = json!({
            "schema": "ccb-preferences/1",
            "workspace": path_text(&ws),
            "workspace_id": ws_id,
            "last_contest": null,
            "recordings_dir": null,
            "exports_dir": null,
            "backups_dir": null,
            "migration": null,
            "updated_ms": 1,
        });
        write(
            &layout.settings_dir().join("preferences.json"),
            serde_json::to_string_pretty(&prefs).unwrap().as_bytes(),
        );
        // 工作区里放入敏感样例文件，验证导出不包含其内容/路径
        write(
            &ws.join("logs/secret.log"),
            b"API_KEY=sk-planted-secret-1234567890 token=planted-token-cookie",
        );
        write(
            &layout.settings_dir().join("models.json"),
            br#"{"schema":"ccb-models/1","interfaces":[{"id":"if1","alias":"aa","vendor":"openai","base_url":"https://api.deepseek.com/v1"}],"apps":{"swarm":{"interface":"if1","model":"m","saved_ms":1,"last_check":{"ok":true,"interface":"if1","model":"m","checked_ms":100}}},"checks":{}}"#,
        );
        write(
            &layout.settings_dir().join("platform").join("bindings.json"),
            br#"{"schema":"ccb-platform-bindings/1","bindings":{"c1":{"kind":"ctfd","paused":false,"base_url":"https://ctf.example.invalid","gate":{"status":"ok","checked_ms":123456789}},"c2":{"kind":"ctfd","paused":false,"base_url":"https://ctf2.example.invalid","gate":{"status":"failed","checked_ms":223456789,"message":"HTTP 429"}}}}"#,
        );
        write(
            &layout
                .install_root()
                .join("04-Setup/checker/last-report.json"),
            format!(
                r#"{{"schema":"ccb-check-report/1","checked_at":"2026-12-26T10:00:00Z","full":true,"root":"{}","summary":{{"pass":3,"warn":1,"fail":0}},"items":[{{"name":"OBS 安装","status":"WARN","detail":"OBS WebSocket 未启用","fix":"开启本机 WebSocket"}},{{"name":"磁盘","status":"PASS","detail":"ok","fix":""}}]}}"#,
                path_text(layout.install_root()).replace('\\', "\\\\")
            )
            .as_bytes(),
        );
        write(&layout.cache_dir().join("marker.txt"), b"cache");
        layout
    }

    #[test]
    fn status_cards_report_components_without_faking_evidence() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let secret_dir = t.path().join("secret-none");
        let value = request_at(&layout, &secret_dir, "diagnostics-status", &[]).unwrap();
        assert_eq!(value["schema"], json!(STATUS_SCHEMA));
        assert_eq!(value["redacted"], json!(true));
        let cards = value["cards"].as_array().unwrap();
        let ids: Vec<&str> = cards.iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            vec![
                "platform",
                "swarm",
                "btfly",
                "recording",
                "storage",
                "backend"
            ]
        );
        for item in cards {
            for key in [
                "id",
                "label",
                "state",
                "source",
                "last_success_ms",
                "last_error_ms",
                "detail",
                "evidence",
            ] {
                assert!(item.get(key).is_some(), "缺少字段 {key}: {item}");
            }
            let state = item["state"].as_str().unwrap();
            assert!(matches!(state, "ok" | "warn" | "fail" | "unknown"));
        }
        // 空布局：未安装/未配置为 warn；无环境报告时录制为 unknown 且不伪造时间
        let find = |id: &str| cards.iter().find(|c| c["id"] == json!(id)).unwrap();
        assert_eq!(find("platform")["state"], "warn");
        assert_eq!(find("swarm")["state"], "warn");
        assert_eq!(find("btfly")["state"], "warn");
        assert_eq!(find("recording")["state"], "unknown");
        assert!(find("recording")["last_success_ms"].is_null());
        assert!(find("recording")["last_error_ms"].is_null());
        assert_eq!(find("storage")["state"], "warn", "未选工作区");
        assert_eq!(find("backend")["state"], "ok");
        assert_eq!(find("backend")["evidence"]["version"], json!(APP_VERSION));
        let text = serde_json::to_string(&value).unwrap();
        assert!(!text.contains(&path_text(layout.data_root())));
        assert!(!has_absolute_path(&text), "{text}");
        // 参数校验
        assert!(request_at(&layout, &secret_dir, "diagnostics-status", &args(&["x"])).is_err());
        assert!(request_at(&layout, &secret_dir, "unknown-op", &[]).is_err());
    }

    #[test]
    fn status_cards_follow_real_configuration_and_environment_report() {
        let t = Temp::new();
        let layout = seed_layout(t.path());
        let secret_dir = t.path().join("secret-none");
        // 蜂群/BTFly 可执行文件
        write(
            &layout
                .install_root()
                .join("01-Swarm/extension/.venv/Scripts/python.exe"),
            b"stub",
        );
        write(
            &layout.install_root().join("01-Swarm/extension/.env"),
            b"OPENAI_API_KEY=sk-planted-secret-1234567890\n",
        );
        write(
            &layout
                .install_root()
                .join("03-BTFly/application/CTF-BTFly.exe"),
            b"stub",
        );
        let value = request_at(&layout, &secret_dir, "diagnostics-status", &[]).unwrap();
        let cards = value["cards"].as_array().unwrap();
        let find = |id: &str| cards.iter().find(|c| c["id"] == json!(id)).unwrap();
        let platform = find("platform");
        assert_eq!(platform["state"], "fail", "存在失败绑定: {platform}");
        assert_eq!(platform["evidence"]["bindings"], 2);
        assert_eq!(platform["evidence"]["ok"], 1);
        assert_eq!(platform["evidence"]["failed"], 1);
        assert_eq!(platform["last_error_ms"], 223456789);

        let swarm = find("swarm");
        assert_eq!(swarm["state"], "ok", "{swarm}");
        assert_eq!(swarm["evidence"]["installed"], true);
        assert_eq!(swarm["evidence"]["executable"], true);
        assert_eq!(swarm["evidence"]["model_config_written"], true);
        assert_eq!(swarm["last_success_ms"], 100);

        let btfly = find("btfly");
        assert_eq!(btfly["state"], "warn", "模型配置未写: {btfly}");
        assert_eq!(btfly["evidence"]["model_config_written"], false);

        let recording = find("recording");
        assert_eq!(recording["state"], "warn", "{recording}");
        assert_eq!(recording["evidence"]["report_state"], "warn");
        assert_eq!(
            recording["evidence"]["related_items"][0]["name"],
            json!("OBS 安装")
        );
        assert!(recording["last_error_ms"].is_u64());

        let storage = find("storage");
        assert_eq!(storage["state"], "ok", "{storage}");
        assert_eq!(storage["evidence"]["workspace_configured"], true);
        assert_eq!(storage["evidence"]["workspace_present"], true);
        assert!(storage["evidence"]["workspace_bytes"].as_u64().unwrap() > 0);

        // 全程不含凭据、用户名、绝对路径
        let text = serde_json::to_string(&value).unwrap();
        assert!(!text.contains("sk-planted-secret"));
        assert!(!text.contains("planted-token-cookie"));
        assert!(!text.contains(&path_text(layout.data_root())));
        assert!(!has_absolute_path(&text), "{text}");
    }

    #[test]
    fn export_writes_sanitized_standard_zip_atomically() -> Result<()> {
        let t = Temp::new();
        let layout = seed_layout(t.path());
        let secret_dir = t.path().join("secret-none");
        let out = request_at(&layout, &secret_dir, "diagnostics-export", &args(&[]))?;
        assert_eq!(out["ok"], json!(true));
        assert_eq!(
            out["entries"],
            json!(["diagnostics.json", "status-cards.json", "summary.txt"])
        );
        let path = PathBuf::from(out["path"].as_str().unwrap());
        assert_eq!(path.parent(), Some(layout.exports_dir().as_path()));
        let file_name = path.file_name().unwrap().to_string_lossy().to_string();
        assert!(file_name.starts_with("astionax-diagnostics-"));
        assert!(file_name.ends_with(".zip"));
        let bytes = fs::read(&path)?;
        assert_eq!(bytes.len() as u64, out["bytes"].as_u64().unwrap());
        assert_eq!(digest(&bytes), out["sha256"].as_str().unwrap());
        assert_eq!(verify_zip(&bytes)?, 3);
        let entries = extract_zip(&bytes);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec!["diagnostics.json", "status-cards.json", "summary.txt"]
        );

        let diagnostics: Value = serde_json::from_slice(&entries[0].1)?;
        assert_eq!(diagnostics["schema"], json!(EXPORT_SCHEMA));
        assert_eq!(diagnostics["version"], json!(APP_VERSION));
        assert_eq!(diagnostics["meta"]["redacted"], json!(true));
        assert_eq!(diagnostics["meta"]["workspace_linked"], json!(true));
        assert!(diagnostics["status"]["cards"].is_array());
        let cards: Value = serde_json::from_slice(&entries[1].1)?;
        assert_eq!(cards["schema"], json!(CARDS_SCHEMA));
        assert_eq!(cards["cards"].as_array().unwrap().len(), 6);
        let summary = String::from_utf8(entries[2].1.clone())?;
        assert!(summary.contains("Astionax 诊断摘要（脱敏）"));
        assert!(summary.contains("OBS 安装"));
        assert!(summary.contains("平台连接"));

        // 不含题面/日志/凭据/用户名/绝对路径
        for (name, data) in &entries {
            let text = String::from_utf8_lossy(data);
            assert!(!text.contains("sk-planted-secret"), "{name}");
            assert!(!text.contains("planted-token-cookie"), "{name}");
            assert!(!text.contains("API_KEY="), "{name}");
            assert!(!text.contains(&path_text(layout.data_root())), "{name}");
            assert!(
                !text.contains(&path_text(layout.default_workspace())),
                "{name}"
            );
            assert!(!has_absolute_path(&text), "{name}: {text}");
            for key in ["USERPROFILE", "USERNAME"] {
                if let Ok(v) = std::env::var(key)
                    && v.len() >= 3
                {
                    assert!(
                        !text.to_ascii_lowercase().contains(&v.to_ascii_lowercase()),
                        "{name} 泄漏 {key}"
                    );
                }
            }
        }
        // 再次导出：文件名不覆盖（时间戳相同则追加序号）
        let out2 = request_at(&layout, &secret_dir, "diagnostics-export", &args(&["{}"]))?;
        assert_ne!(out2["path"], out["path"]);
        assert!(PathBuf::from(out2["path"].as_str().unwrap()).is_file());
        // 参数校验
        assert!(
            request_at(
                &layout,
                &secret_dir,
                "diagnostics-export",
                &args(&["{\"x\":1}"])
            )
            .is_err()
        );
        assert!(
            request_at(
                &layout,
                &secret_dir,
                "diagnostics-export",
                &args(&["not-json"])
            )
            .is_err()
        );
        assert!(
            request_at(
                &layout,
                &secret_dir,
                "diagnostics-export",
                &args(&["{}", "{}"])
            )
            .is_err()
        );

        // 让 python zipfile 读取真实导出文件（若可用）
        let script = "import sys, zipfile\nz=zipfile.ZipFile(sys.argv[1])\nbad=z.testzip()\nassert bad is None, bad\nprint('zipfile-ok', z.namelist(), 'crc', [hex(i.CRC) for i in z.infolist()])\n";
        let mut checked = false;
        for program in ["python", "python3", "py"] {
            let mut cmd = std::process::Command::new(program);
            if program == "py" {
                cmd.arg("-3");
            }
            cmd.arg("-c").arg(script).arg(&path);
            if let Ok(output) = cmd.output()
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                assert!(text.contains("zipfile-ok"), "{text}");
                println!("导出 ZIP python zipfile 验证通过: {text}");
                checked = true;
                break;
            }
        }
        if !checked {
            println!("未找到 python，跳过真实导出 ZIP 的 python zipfile 交叉验证");
        }
        Ok(())
    }

    #[test]
    fn redactor_replaces_paths_and_home_with_placeholders() {
        let t = Temp::new();
        let layout = seed_layout(t.path());
        let redactor = Redactor::new(&layout);
        let root = path_text(layout.install_root());
        let sample = format!(
            "err at {root}\\01-Swarm\\x.py and C:\\Users\\SomeUser\\file.txt and /home/bob/notes.md; ok",
        );
        let cleaned = redactor.redact(&sample);
        assert!(!cleaned.contains(&root), "{cleaned}");
        assert!(!has_absolute_path(&cleaned), "{cleaned}");
        assert!(cleaned.contains("<ROOT>"), "{cleaned}");
        assert!(cleaned.contains("<HOME>"), "{cleaned}");
        assert!(!redactor.leaks(&cleaned), "{cleaned}");
        assert!(redactor.leaks(&sample));
        assert!(!redactor.leaks("普通文本 <ROOT>/settings <HOME> <WORKSPACE>"));
    }
}
