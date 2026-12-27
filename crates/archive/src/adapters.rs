//! 适配矩阵：服务商 × 两端的本地登记（不联网、不做真实账户验证）。
//!
//! 存储于 `<data_root>/settings/adapters.json`，默认矩阵全部 `unverified`，
//! 仅当 `adapters-record` 写入后才覆盖对应 `(vendor, protocol, product)`。
use crate::{
    Result,
    files::{atomic, now},
};
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const ADAPTERS_SCHEMA: &str = "ccb-adapters/1";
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
const PRODUCTS: [&str; 2] = ["swarm", "btfly"];
const PROTOCOLS: [&str; 7] = [
    "openai-chat",
    "responses",
    "anthropic-messages",
    "google",
    "native",
    "custom",
    "unknown",
];
const STATUSES: [&str; 4] = ["supported", "partial", "unsupported", "unverified"];
const CAPABILITIES: [&str; 7] = [
    "models",
    "text",
    "stream",
    "vision",
    "context",
    "structured",
    "usage",
];
const CCB_DESKTOP_VERSION: &str = "0.1.0";
const BTFLY_VERSION: &str = "1.3.1";
const MAX_DETAIL: usize = 500;

fn app_version_for(product: &str) -> &'static str {
    match product {
        "btfly" => BTFLY_VERSION,
        _ => CCB_DESKTOP_VERSION,
    }
}

/// 未登记矩阵的默认协议（与界面单元格预填保持一致）。
fn default_protocol_for(vendor: &str) -> &'static str {
    match vendor {
        "anthropic" => "anthropic-messages",
        "google" => "google",
        "bedrock" => "native",
        _ => "openai-chat",
    }
}

fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

fn adapters_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join("adapters.json")
}

fn default_store() -> Value {
    json!({"schema": ADAPTERS_SCHEMA, "entries": []})
}

fn read_store(layout: &Layout) -> Value {
    if let Ok(text) = fs::read_to_string(adapters_path(layout))
        && let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&text)
        && map.get("schema").and_then(Value::as_str) == Some(ADAPTERS_SCHEMA)
    {
        map.insert("schema".to_string(), json!(ADAPTERS_SCHEMA));
        if !map.get("entries").is_some_and(Value::is_array) {
            map.insert("entries".to_string(), json!([]));
        }
        return Value::Object(map);
    }
    default_store()
}

fn write_store(layout: &Layout, store: &Value) -> Result<()> {
    let dir = layout.settings_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建配置目录 {}：{e}", plain(&dir)))?;
    let bytes = serde_json::to_vec_pretty(store)?;
    atomic(&adapters_path(layout), &bytes)?;
    Ok(())
}

fn default_capabilities() -> Map<String, Value> {
    let mut caps = Map::new();
    for cap in CAPABILITIES {
        caps.insert(cap.to_string(), json!("unverified"));
    }
    caps
}

fn default_entry(vendor: &str, product: &str) -> Value {
    json!({
        "vendor": vendor,
        "protocol": default_protocol_for(vendor),
        "product": product,
        "app_version": app_version_for(product),
        "capabilities": Value::Object(default_capabilities()),
        "status": "unverified",
        "checked_ms": Value::Null,
        "source": Value::Null,
        "detail": "未验证",
    })
}

fn record_valid(rec: &Value, vendor: &str, product: &str) -> bool {
    rec.get("vendor").and_then(Value::as_str) == Some(vendor)
        && rec.get("product").and_then(Value::as_str) == Some(product)
        && rec
            .get("protocol")
            .and_then(Value::as_str)
            .is_some_and(|p| PROTOCOLS.contains(&p))
        && rec
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| STATUSES.contains(&s))
}

fn merged_entry(vendor: &str, product: &str, rec: Option<&Value>) -> Value {
    let mut base = default_entry(vendor, product);
    let Some(rec) = rec else {
        return base;
    };
    let Some(obj) = base.as_object_mut() else {
        return base;
    };
    for key in [
        "protocol",
        "app_version",
        "status",
        "checked_ms",
        "source",
        "detail",
    ] {
        if let Some(value) = rec.get(key) {
            obj.insert(key.to_string(), value.clone());
        }
    }
    let mut caps = default_capabilities();
    if let Some(stored) = rec.get("capabilities").and_then(Value::as_object) {
        for cap in CAPABILITIES {
            if let Some(value) = stored.get(cap).and_then(Value::as_str)
                && STATUSES.contains(&value)
            {
                caps.insert(cap.to_string(), json!(value));
            }
        }
    }
    obj.insert("capabilities".to_string(), Value::Object(caps));
    base
}

/// `adapters-*` 入口（由 `local-request` 转发）。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    request_at(&layout, op, args)
}

/// 按 op 分发；`layout` 由调用方注入，测试只写临时目录。
pub fn request_at(layout: &Layout, op: &str, args: &[String]) -> Result<Value> {
    match op {
        "adapters-info" => {
            expect_args(args, op, 0)?;
            adapters_info_at(layout)
        }
        "adapters-record" => {
            expect_args(args, op, 1)?;
            adapters_record_at(layout, &args[0])
        }
        _ => Err("无此适配矩阵命令".into()),
    }
}

fn expect_args(args: &[String], op: &str, n: usize) -> Result<()> {
    if args.len() != n {
        return Err(format!("{op} 参数数量错误").into());
    }
    Ok(())
}

fn adapters_info_at(layout: &Layout) -> Result<Value> {
    let store = read_store(layout);
    let records = store["entries"].as_array().cloned().unwrap_or_default();
    let mut entries = Vec::new();
    for vendor in VENDORS {
        for product in PRODUCTS {
            let mut best: Option<&Value> = None;
            for rec in &records {
                if !record_valid(rec, vendor, product) {
                    continue;
                }
                let stamp = rec.get("checked_ms").and_then(Value::as_u64).unwrap_or(0);
                let better = best.is_none_or(|current| {
                    stamp
                        >= current
                            .get("checked_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                });
                if better {
                    best = Some(rec);
                }
            }
            entries.push(merged_entry(vendor, product, best));
        }
    }
    Ok(json!({
        "schema": ADAPTERS_SCHEMA,
        "vendors": VENDORS,
        "products": PRODUCTS,
        "capabilities": CAPABILITIES,
        "statuses": STATUSES,
        "entries": entries,
        "records": records,
        "app_versions": {
            "ccb-desktop": CCB_DESKTOP_VERSION,
            "swarm": CCB_DESKTOP_VERSION,
            "btfly": BTFLY_VERSION,
        },
        "app_versions_detail": "ccb-desktop 版本取常量 0.1.0（未调用 --version 探测）；BTFLy 版本取常量 1.3.1；蜂群端沿用 ccb-desktop 常量",
    }))
}

fn require_enum<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    allowed: &[&str],
    message: &str,
) -> Result<&'a str> {
    let value = match obj.get(key) {
        Some(Value::String(text)) => text.trim(),
        _ => return Err(format!("{key} 字段格式错误").into()),
    };
    if !allowed.contains(&value) {
        return Err(message.to_string().into());
    }
    Ok(value)
}

fn parse_detail(obj: &Map<String, Value>) -> Result<String> {
    let detail = match obj.get("detail") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_string(),
        _ => return Err("detail 字段格式错误".into()),
    };
    if detail.chars().any(char::is_control) {
        return Err("detail 不能包含控制字符".into());
    }
    if detail.chars().count() > MAX_DETAIL {
        return Err(format!("detail 过长（最多 {MAX_DETAIL} 字符）").into());
    }
    Ok(detail)
}

fn parse_source(obj: &Map<String, Value>) -> Result<&'static str> {
    match obj.get("source") {
        None | Some(Value::Null) => Ok("manual"),
        Some(Value::String(text)) => match text.trim() {
            "local-mock" => Ok("local-mock"),
            "manual" => Ok("manual"),
            _ => Err("source 必须是 local-mock 或 manual".into()),
        },
        Some(_) => Err("source 字段格式错误".into()),
    }
}

fn parse_capabilities(obj: &Map<String, Value>) -> Result<Map<String, Value>> {
    let mut caps = default_capabilities();
    let Some(value) = obj.get("capabilities") else {
        return Ok(caps);
    };
    if value.is_null() {
        return Ok(caps);
    }
    let Some(stored) = value.as_object() else {
        return Err("capabilities 字段格式错误".into());
    };
    for (key, value) in stored {
        if !CAPABILITIES.contains(&key.as_str()) {
            return Err(format!("未知能力项：{key}").into());
        }
        let Some(level) = value.as_str() else {
            return Err("capabilities 取值必须是 supported|partial|unsupported|unverified".into());
        };
        if !STATUSES.contains(&level) {
            return Err("capabilities 取值必须是 supported|partial|unsupported|unverified".into());
        }
        caps.insert(key.clone(), json!(level));
    }
    Ok(caps)
}

fn parse_app_version(obj: &Map<String, Value>, product: &str) -> Result<String> {
    match obj.get("app_version") {
        None | Some(Value::Null) => Ok(app_version_for(product).to_string()),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(app_version_for(product).to_string());
            }
            if trimmed.chars().any(char::is_control) || trimmed.chars().count() > 60 {
                return Err("app_version 字段格式错误".into());
            }
            Ok(trimmed.to_string())
        }
        Some(_) => Err("app_version 字段格式错误".into()),
    }
}

fn adapters_record_at(layout: &Layout, raw: &str) -> Result<Value> {
    let input: Value =
        serde_json::from_str(raw).map_err(|_| "适配记录参数不是有效的 JSON".to_string())?;
    let Some(obj) = input.as_object() else {
        return Err("适配记录参数必须是 JSON 对象".into());
    };
    let vendor = require_enum(obj, "vendor", &VENDORS, "不支持的服务商")?;
    let protocol = require_enum(obj, "protocol", &PROTOCOLS, "不支持的协议")?;
    let product = require_enum(obj, "product", &PRODUCTS, "不支持的应用")?;
    let status = require_enum(obj, "status", &STATUSES, "不支持的适配状态")?;
    let source = parse_source(obj)?;
    let detail = parse_detail(obj)?;
    let app_version = parse_app_version(obj, product)?;
    let capabilities = parse_capabilities(obj)?;
    let checked_ms = now();

    let entry = json!({
        "vendor": vendor,
        "protocol": protocol,
        "product": product,
        "app_version": app_version,
        "capabilities": Value::Object(capabilities),
        "status": status,
        "checked_ms": checked_ms,
        "source": source,
        "detail": detail,
    });

    let mut store = read_store(layout);
    let existing = store["entries"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::with_capacity(existing.len() + 1);
    let mut replaced = false;
    for item in existing {
        let same = item.get("vendor").and_then(Value::as_str) == Some(vendor)
            && item.get("protocol").and_then(Value::as_str) == Some(protocol)
            && item.get("product").and_then(Value::as_str) == Some(product);
        if same {
            if !replaced {
                out.push(entry.clone());
                replaced = true;
            }
        } else {
            out.push(item);
        }
    }
    if !replaced {
        out.push(entry.clone());
    }
    store["schema"] = json!(ADAPTERS_SCHEMA);
    store["entries"] = Value::Array(out);
    write_store(layout, &store)?;
    Ok(json!({"ok": true, "entry": entry}))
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
                "ccb-adapters-{}-{}-{}",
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
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ccb-adapters-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn layout() -> (Temp, Layout) {
        let temp = Temp::new();
        let exe = temp
            .0
            .join("02-Control")
            .join("app")
            .join("ccb-desktop.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let layout = Layout::resolve_with(&exe, None);
        assert_eq!(layout.install_root(), temp.0.as_path());
        (temp, layout)
    }

    fn op(layout: &Layout, op: &str, args: &[&str]) -> Result<Value> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        request_at(layout, op, &owned)
    }

    fn matrix_entry<'a>(info: &'a Value, vendor: &str, product: &str) -> &'a Value {
        info["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| {
                e["vendor"].as_str() == Some(vendor) && e["product"].as_str() == Some(product)
            })
            .unwrap()
    }

    #[test]
    fn info_defaults_all_unverified() {
        let (_temp, layout) = layout();
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(info["schema"], ADAPTERS_SCHEMA);
        assert_eq!(info["vendors"].as_array().unwrap().len(), VENDORS.len());
        assert_eq!(info["products"], json!(["swarm", "btfly"]));
        let entries = info["entries"].as_array().unwrap();
        assert_eq!(entries.len(), VENDORS.len() * 2);
        for entry in entries {
            assert_eq!(entry["status"], "unverified");
            assert_eq!(entry["detail"], "未验证");
            let vendor = entry["vendor"].as_str().unwrap();
            assert_eq!(entry["protocol"], default_protocol_for(vendor));
            for cap in CAPABILITIES {
                assert_eq!(entry["capabilities"][cap], "unverified");
            }
            let expected_version = if entry["product"] == "btfly" {
                BTFLY_VERSION
            } else {
                CCB_DESKTOP_VERSION
            };
            assert_eq!(entry["app_version"], expected_version);
        }
        assert_eq!(info["records"], json!([]));
        assert_eq!(info["app_versions"]["ccb-desktop"], "0.1.0");
        assert_eq!(info["app_versions"]["btfly"], "1.3.1");
        assert!(
            info["app_versions_detail"]
                .as_str()
                .unwrap()
                .contains("常量")
        );
        assert!(!adapters_path(&layout).exists());
    }

    #[test]
    fn record_overwrites_persists_and_validates() {
        let (_temp, layout) = layout();
        let entry = json!({
            "vendor": "deepseek",
            "protocol": "openai-chat",
            "product": "swarm",
            "status": "supported",
            "capabilities": {
                "models": "supported",
                "text": "supported",
                "stream": "partial",
                "vision": "unsupported"
            },
            "detail": "local-mock 核对"
        });
        let saved = op(&layout, "adapters-record", &[&entry.to_string()]).unwrap();
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["entry"]["vendor"], "deepseek");
        assert_eq!(saved["entry"]["product"], "swarm");
        assert_eq!(saved["entry"]["protocol"], "openai-chat");
        assert_eq!(saved["entry"]["status"], "supported");
        assert_eq!(saved["entry"]["source"], "manual");
        assert_eq!(saved["entry"]["app_version"], "0.1.0");
        assert_eq!(saved["entry"]["capabilities"]["models"], "supported");
        assert_eq!(saved["entry"]["capabilities"]["vision"], "unsupported");
        assert_eq!(saved["entry"]["capabilities"]["usage"], "unverified");
        assert!(saved["entry"]["checked_ms"].is_u64());
        assert!(adapters_path(&layout).is_file());

        let info = op(&layout, "adapters-info", &[]).unwrap();
        let cell = matrix_entry(&info, "deepseek", "swarm");
        assert_eq!(cell["status"], "supported");
        assert_eq!(cell["detail"], "local-mock 核对");
        assert_eq!(cell["capabilities"]["stream"], "partial");
        assert_eq!(
            matrix_entry(&info, "deepseek", "btfly")["status"],
            "unverified"
        );
        assert_eq!(
            matrix_entry(&info, "openai", "swarm")["status"],
            "unverified"
        );
        assert_eq!(info["records"].as_array().unwrap().len(), 1);

        // 同 (vendor,protocol,product) 覆盖
        let mut updated = entry.clone();
        updated["status"] = json!("partial");
        updated["detail"] = json!("再次核对");
        updated["source"] = json!("local-mock");
        updated.as_object_mut().unwrap().remove("app_version");
        op(&layout, "adapters-record", &[&updated.to_string()]).unwrap();
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(adapters_path(&layout)).unwrap()).unwrap();
        assert_eq!(stored["schema"], ADAPTERS_SCHEMA);
        assert_eq!(stored["entries"].as_array().unwrap().len(), 1);
        assert_eq!(stored["entries"][0]["status"], "partial");
        assert_eq!(stored["entries"][0]["source"], "local-mock");
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(
            matrix_entry(&info, "deepseek", "swarm")["status"],
            "partial"
        );

        // 不同 protocol → 新记录；矩阵按最新 checked_ms 覆盖
        let mut alt = entry.clone();
        alt["protocol"] = json!("responses");
        alt["status"] = json!("unsupported");
        alt["detail"] = json!("另一协议");
        let alt_saved = op(&layout, "adapters-record", &[&alt.to_string()]).unwrap();
        assert!(
            alt_saved["entry"]["checked_ms"].as_u64().unwrap()
                >= saved["entry"]["checked_ms"].as_u64().unwrap()
        );
        let stored: Value =
            serde_json::from_str(&fs::read_to_string(adapters_path(&layout)).unwrap()).unwrap();
        assert_eq!(stored["entries"].as_array().unwrap().len(), 2);
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(info["records"].as_array().unwrap().len(), 2);
        assert_eq!(
            matrix_entry(&info, "deepseek", "swarm")["status"],
            "unsupported"
        );

        // 枚举校验
        let mut bad = entry.clone();
        bad["vendor"] = json!("unknown-vendor");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["protocol"] = json!("grpc");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["product"] = json!("other");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["status"] = json!("verified");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["capabilities"]["models"] = json!("ok");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["capabilities"]["audio"] = json!("supported");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["source"] = json!("real");
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["detail"] = json!("x".repeat(MAX_DETAIL + 1));
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        let mut bad = entry.clone();
        bad["vendor"] = json!(1);
        assert!(op(&layout, "adapters-record", &[&bad.to_string()]).is_err());
        assert!(op(&layout, "adapters-record", &["not json"]).is_err());
        assert!(op(&layout, "adapters-record", &["[]"]).is_err());
        assert!(op(&layout, "adapters-record", &[]).is_err());
        assert!(op(&layout, "adapters-info", &["x"]).is_err());
        assert!(op(&layout, "adapters-unknown", &[]).is_err());

        // 失败的记录不改变已存储内容
        let stored_after: Value =
            serde_json::from_str(&fs::read_to_string(adapters_path(&layout)).unwrap()).unwrap();
        assert_eq!(stored_after["entries"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn info_applies_corrupt_and_unknown_records_safely() {
        let (_temp, layout) = layout();
        let path = adapters_path(&layout);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not json").unwrap();
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(info["entries"].as_array().unwrap().len(), VENDORS.len() * 2);
        assert_eq!(
            matrix_entry(&info, "openai", "swarm")["status"],
            "unverified"
        );

        // 未知 schema → 仍按默认矩阵处理
        fs::write(&path, json!({"schema": "other", "entries": []}).to_string()).unwrap();
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(
            matrix_entry(&info, "openai", "swarm")["status"],
            "unverified"
        );

        // 非法条目被忽略；合法条目可覆盖
        let corrupt = json!({
            "schema": ADAPTERS_SCHEMA,
            "entries": [
                {"vendor": "nope", "protocol": "openai-chat", "product": "swarm", "status": "supported"},
                {"vendor": "openai", "protocol": "bad-proto", "product": "swarm", "status": "supported"},
                {"vendor": "google", "protocol": "google", "product": "btfly", "status": "partial", "checked_ms": 5, "capabilities": {"text": "supported"}}
            ]
        });
        fs::write(&path, corrupt.to_string()).unwrap();
        let info = op(&layout, "adapters-info", &[]).unwrap();
        assert_eq!(
            matrix_entry(&info, "openai", "swarm")["status"],
            "unverified"
        );
        let google = matrix_entry(&info, "google", "btfly");
        assert_eq!(google["status"], "partial");
        assert_eq!(google["capabilities"]["text"], "supported");
        assert_eq!(google["capabilities"]["vision"], "unverified");
    }
}
