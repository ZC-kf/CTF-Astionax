//! 本机数据位置、偏好与迁移存储操作，供 `archive-host local-request <op>` 调用。
use crate::{
    Archive, Result,
    files::{atomic, now, stream},
};
use ccb_domain::layout::{Layout, remove_pointer, write_pointer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf, Prefix},
    time::UNIX_EPOCH,
};

const PREFS_SCHEMA: &str = "ccb-preferences/1";
const MARK2: &str = "CCB-LOCAL-ARCHIVE-2\n";
const LEGACY_MARK: &[u8] = b"CCB-LOCAL-ARCHIVE-1\n";
const MIGRATION_MARGIN: u64 = 64 * 1024 * 1024;
const MAX_BACKUPS: usize = 10;
/// 备份目录摘要的规模上限：超过则放弃摘要（返回 None），避免扫描无关的大目录。
const DIGEST_MAX_FILES: usize = 20_000;
const DIGEST_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// `local-request` 入口：按 op 分发并校验参数个数。
pub fn local_request(op: &str, args: &[String]) -> Result<Value> {
    match op {
        "boot-resolve" => {
            if args.len() > 1 {
                return Err("参数数量错误".into());
            }
            let recording = parse_flag(args.first().map(String::as_str).unwrap_or("0"))?;
            boot_resolve_at(&current_layout(), recording)
        }
        "storage-info" => {
            expect_args(args, "storage-info", 0)?;
            storage_info_at(&current_layout())
        }
        "storage-set-dir" => {
            expect_args(args, "storage-set-dir", 2)?;
            storage_set_dir_at(&current_layout(), &args[0], &args[1])
        }
        "storage-reset" => {
            expect_args(args, "storage-reset", 0)?;
            storage_reset_at(&current_layout())
        }
        "migrate-preview" => {
            expect_args(args, "migrate-preview", 1)?;
            migrate_preview_at(&current_layout(), &args[0])
        }
        "migrate-run" => {
            expect_args(args, "migrate-run", 2)?;
            let recording = parse_flag(&args[1])?;
            migrate_run_at(&current_layout(), &args[0], recording)
        }
        "cache-clean" => {
            expect_args(args, "cache-clean", 0)?;
            cache_clean_at(&current_layout())
        }
        "fs-browse" => {
            if args.len() > 1 {
                return Err("fs-browse 参数数量错误".into());
            }
            fs_browse(args.first().map(String::as_str).unwrap_or(""))
        }
        "fs-mkdir" => {
            expect_args(args, "fs-mkdir", 2)?;
            fs_mkdir(&args[0], &args[1])
        }
        "prefs-set-workspace" => {
            expect_args(args, "prefs-set-workspace", 2)?;
            prefs_set_workspace_at(&current_layout(), &args[0], &args[1])
        }
        "prefs-last-contest" => {
            expect_args(args, "prefs-last-contest", 1)?;
            prefs_last_contest_at(&current_layout(), &args[0])
        }
        "models-info"
        | "models-save-interface"
        | "models-delete-interface"
        | "models-set-secret"
        | "models-clear-secret"
        | "models-preview-apply"
        | "models-apply"
        | "models-binding-set"
        | "models-binding-apply"
        | "models-undo"
        | "models-status"
        | "models-check"
        | "models-duplicates"
        | "models-merge"
        | "models-check-draft"
        | "models-clear-app"
        | "models-balance"
        | "models-probe-batch"
        | "billing-overview"
        | "console-ai" => crate::models::request(op, args),
        "adapters-info" | "adapters-record" => crate::adapters::request(op, args),
        "env-report" | "env-run" | "runtime-status" => crate::health::request(op, args),
        "diagnostics-status" | "diagnostics-export" => crate::diagnostics::request(op, args),
        "knowledge-status" | "knowledge-search" | "knowledge-read" => {
            crate::knowledge::request(op, args)
        }
        "web-search" => crate::websearch::request(op, args),
        "solved-list" => crate::solved::request(op, args),
        "sandbox-status" | "sandbox-prepare" => crate::sandbox::request(op, args),
        _ => Err("无此本机存储命令".into()),
    }
}

fn expect_args(args: &[String], op: &str, n: usize) -> Result<()> {
    if args.len() != n {
        return Err(format!("{op} 参数数量错误").into());
    }
    Ok(())
}

fn parse_flag(value: &str) -> Result<bool> {
    match value {
        "1" => Ok(true),
        "0" | "" => Ok(false),
        _ => Err("录像状态参数无效".into()),
    }
}

fn current_layout() -> Layout {
    let exe = std::env::current_exe().unwrap_or_default();
    Layout::resolve(&exe)
}

// ---------------------------------------------------------------------------
// 偏好文件
// ---------------------------------------------------------------------------

fn default_prefs() -> Value {
    json!({
        "schema": PREFS_SCHEMA,
        "workspace": null,
        "workspace_id": null,
        "last_contest": null,
        "recordings_dir": null,
        "exports_dir": null,
        "backups_dir": null,
        "migration": null,
        "updated_ms": 0,
    })
}

fn prefs_path(data_root: &Path) -> PathBuf {
    data_root.join("settings").join("preferences.json")
}

fn read_prefs(data_root: &Path) -> Value {
    if let Ok(text) = fs::read_to_string(prefs_path(data_root))
        && let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(&text)
        && map.get("schema").and_then(Value::as_str) == Some(PREFS_SCHEMA)
    {
        if let Some(defaults) = default_prefs().as_object() {
            for (key, value) in defaults {
                map.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        return Value::Object(map);
    }
    default_prefs()
}

fn write_prefs_at(data_root: &Path, prefs: &mut Value) -> Result<()> {
    if !prefs.is_object() {
        *prefs = default_prefs();
    }
    prefs["schema"] = json!(PREFS_SCHEMA);
    prefs["updated_ms"] = json!(now());
    let dir = data_root.join("settings");
    fs::create_dir_all(&dir)?;
    let bytes = serde_json::to_vec_pretty(prefs)?;
    atomic(&prefs_path(data_root), &bytes)?;
    Ok(())
}

fn pref_str(prefs: &Value, key: &str) -> Option<String> {
    prefs
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn effective_dir(prefs: &Value, key: &str, default: PathBuf) -> PathBuf {
    pref_str(prefs, key).map(PathBuf::from).unwrap_or(default)
}

fn prefs_set_workspace_at(layout: &Layout, root: &str, id: &str) -> Result<Value> {
    let root_path = Path::new(root);
    if root.is_empty() || !root_path.is_absolute() {
        return Err("工作区路径必须是绝对路径".into());
    }
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("工作区编号错误".into());
    }
    let mut prefs = read_prefs(layout.data_root());
    prefs["workspace"] = json!(root);
    prefs["workspace_id"] = json!(id);
    write_prefs_at(layout.data_root(), &mut prefs)?;
    Ok(json!({"ok": true}))
}

fn prefs_last_contest_at(layout: &Layout, contest: &str) -> Result<Value> {
    if contest.is_empty() || contest.len() > 200 || contest.chars().any(char::is_control) {
        return Err("赛事编号无效".into());
    }
    let mut prefs = read_prefs(layout.data_root());
    prefs["last_contest"] = json!(contest);
    write_prefs_at(layout.data_root(), &mut prefs)?;
    Ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------
// 路径与目录辅助
// ---------------------------------------------------------------------------

/// 尽量规范化路径：存在则 canonicalize，不存在则规范化最近的已存在祖先并补回尾部。
fn canonical_ish(path: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(c) = fs::canonicalize(parent) {
            let mut out = c;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        cur = parent.to_path_buf();
    }
    path.to_path_buf()
}

fn path_key(path: &Path) -> Vec<String> {
    canonical_ish(path)
        .components()
        .map(|c| {
            c.as_os_str()
                .to_string_lossy()
                .replace('/', "\\")
                .to_lowercase()
        })
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

fn is_within(child: &Path, parent: &Path) -> bool {
    let c = path_key(child);
    let p = path_key(parent);
    !p.is_empty() && c.len() >= p.len() && c[..p.len()] == p[..]
}

/// 展示与落盘用的普通路径文本：去掉 Windows canonicalize 产生的 `\\?\` 前缀。
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

/// 计算 `path` 相对于 `root` 的相对路径（按规范化后的分量比较）。
fn relative_to(path: &Path, root: &Path) -> Option<PathBuf> {
    let pk = path_key(path);
    let rk = path_key(root);
    if pk.len() <= rk.len() || pk[..rk.len()] != rk[..] {
        return None;
    }
    let normalized = canonical_ish(path);
    let comps: Vec<_> = normalized.components().collect();
    if comps.len() <= rk.len() {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in &comps[rk.len()..] {
        out.push(comp.as_os_str());
    }
    Some(out)
}

fn require_local_disk(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || !matches!(
            path.components().next(),
            Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
    {
        return Err("请使用本机磁盘绝对路径".into());
    }
    Ok(())
}

enum Marker {
    Mark2(String),
    Legacy,
    Invalid,
}

fn read_marker(workspace: &Path) -> Marker {
    let Ok(bytes) = fs::read(workspace.join(".ccb")) else {
        return Marker::Invalid;
    };
    if bytes == LEGACY_MARK {
        return Marker::Legacy;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Marker::Invalid;
    };
    let Some(id) = text
        .strip_prefix(MARK2)
        .and_then(|rest| rest.strip_suffix('\n'))
    else {
        return Marker::Invalid;
    };
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Marker::Mark2(id.to_owned())
    } else {
        Marker::Invalid
    }
}

fn dir_modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn count_contests(workspace: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(workspace.join("contests")) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name().to_string_lossy().starts_with("c-")
                && e.file_type().map(|t| t.is_dir()).unwrap_or(false)
        })
        .count() as u64
}

pub(crate) fn configured_workspace(layout: &Layout) -> Option<PathBuf> {
    let prefs = read_prefs(layout.data_root());
    pref_str(&prefs, "workspace").map(PathBuf::from)
}

pub(crate) fn tree_stats(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if meta.is_file() {
        return (1, meta.len());
    }
    if !meta.is_dir() {
        return (0, 0);
    }
    let mut files = 0u64;
    let mut bytes = 0u64;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let (f, b) = tree_stats(&entry.path());
            files += f;
            bytes += b;
        }
    }
    (files, bytes)
}

fn init_default_workspace(
    layout: &Layout,
    default_workspace: &Path,
    notices: Vec<String>,
) -> Result<Value> {
    let archive = match Archive::init(default_workspace) {
        Ok(a) => a,
        Err(e) => {
            return Ok(boot_error(
                "not-writable",
                Some(default_workspace),
                format!(
                    "无法初始化默认工作区 {}：{e}。请检查目录权限或现有内容。",
                    default_workspace.display()
                ),
                default_workspace,
            ));
        }
    };
    let id = archive.workspace_id().map(str::to_owned);
    drop(archive);
    let Some(id) = id else {
        return Ok(boot_error(
            "invalid",
            Some(default_workspace),
            format!(
                "默认工作区初始化后未生成编号：{}",
                default_workspace.display()
            ),
            default_workspace,
        ));
    };
    let ws_canon =
        fs::canonicalize(default_workspace).unwrap_or_else(|_| default_workspace.to_path_buf());
    let ws_text = plain(&ws_canon);
    let mut prefs = read_prefs(layout.data_root());
    prefs["workspace"] = json!(ws_text);
    prefs["workspace_id"] = json!(id);
    write_prefs_at(layout.data_root(), &mut prefs)?;
    Ok(json!({
        "action": "open",
        "workspace": ws_text,
        "workspace_id": id,
        "created": true,
        "external": false,
        "last_contest": prefs.get("last_contest").cloned().unwrap_or(Value::Null),
        "notices": notices,
    }))
}

fn boot_error(
    reason: &str,
    path: Option<&Path>,
    message: String,
    default_workspace: &Path,
) -> Value {
    json!({
        "action": "error",
        "reason": reason,
        "path": path.map(plain),
        "message": message,
        "default_workspace": plain(default_workspace),
    })
}

// ---------------------------------------------------------------------------
// boot-resolve
// ---------------------------------------------------------------------------

fn boot_resolve_at(layout: &Layout, recording: bool) -> Result<Value> {
    let default_workspace = layout.default_workspace();
    let dirs = [
        layout.data_root().to_path_buf(),
        layout.settings_dir(),
        layout.workspace_dir(),
        layout.recordings_dir(),
        layout.exports_dir(),
        layout.backups_dir(),
        layout.logs_dir(),
        layout.cache_dir(),
    ];
    for dir in &dirs {
        if let Err(e) = fs::create_dir_all(dir) {
            return Ok(boot_error(
                "not-writable",
                Some(dir),
                format!("无法创建数据目录 {}：{e}", dir.display()),
                &default_workspace,
            ));
        }
    }

    let mut notices: Vec<String> = Vec::new();
    let mut layout = layout.clone();
    let mut prefs = read_prefs(layout.data_root());

    // 待执行的迁移：录制中保持；否则立即尝试，失败不阻断启动。
    let pending_migration = prefs
        .get("migration")
        .filter(|v| v.is_object())
        .and_then(|m| {
            let state = m.get("state").and_then(Value::as_str)?;
            matches!(state, "pending" | "deferred")
                .then(|| m.get("target").and_then(Value::as_str).map(str::to_owned))
        });
    if let Some(target) = pending_migration {
        if recording {
            notices.push("当前正在录制，数据迁移已延后到录制结束后再执行。".to_string());
        } else {
            let outcome = match target.as_deref() {
                Some(t) if !t.is_empty() => migrate_run_at(&layout, t, false),
                _ => Err("待执行的迁移目标无效".into()),
            };
            match outcome {
                Ok(v) if v.get("state").and_then(Value::as_str) == Some("done") => {
                    layout = Layout::from_base(layout.base_root());
                    prefs = read_prefs(layout.data_root());
                    notices.push(format!(
                        "数据已迁移到新的保存位置：{}",
                        layout.data_root().display()
                    ));
                }
                Ok(_) => {
                    notices.push("数据迁移已延后。".to_string());
                }
                Err(e) => {
                    if let Some(obj) = prefs.get_mut("migration").and_then(Value::as_object_mut) {
                        obj.insert("state".to_string(), json!("pending"));
                    }
                    let _ = write_prefs_at(layout.data_root(), &mut prefs);
                    notices.push(format!("数据迁移失败：{e}。已继续使用当前数据位置。"));
                }
            }
        }
    }

    // 1) 偏好中记录了工作区
    if let Some(ws_text) = pref_str(&prefs, "workspace") {
        let ws_path = PathBuf::from(&ws_text);
        if !ws_path.is_absolute() || !ws_path.is_dir() {
            return Ok(boot_error(
                "missing",
                Some(&ws_path),
                format!("上次使用的工作区目录不存在：{}", ws_path.display()),
                &default_workspace,
            ));
        }
        let ws_canon = fs::canonicalize(&ws_path).unwrap_or_else(|_| ws_path.clone());
        match read_marker(&ws_canon) {
            Marker::Mark2(id) => {
                if let Some(previous) = pref_str(&prefs, "workspace_id")
                    && previous != id
                {
                    return Ok(boot_error(
                        "identity",
                        Some(&ws_canon),
                        format!(
                            "工作区编号与上次记录不一致，不自动合并：{}（上次 {previous}，当前 {id}）",
                            ws_canon.display()
                        ),
                        &default_workspace,
                    ));
                }
                let canonical_text = plain(&ws_canon);
                prefs["workspace"] = json!(canonical_text);
                prefs["workspace_id"] = json!(id);
                write_prefs_at(layout.data_root(), &mut prefs)?;
                let external = !is_within(&ws_canon, layout.data_root());
                let last_contest = prefs.get("last_contest").cloned().unwrap_or(Value::Null);
                return Ok(json!({
                    "action": "open",
                    "workspace": canonical_text,
                    "workspace_id": id,
                    "created": false,
                    "external": external,
                    "last_contest": last_contest,
                    "notices": notices,
                }));
            }
            Marker::Legacy => {
                return Ok(boot_error(
                    "legacy",
                    Some(&ws_canon),
                    format!(
                        "上次使用的工作区是旧版档案，不会自动打开或合并：{}",
                        ws_canon.display()
                    ),
                    &default_workspace,
                ));
            }
            Marker::Invalid => {
                return Ok(boot_error(
                    "invalid",
                    Some(&ws_canon),
                    format!("工作区标记缺失或无法识别：{}", ws_canon.display()),
                    &default_workspace,
                ));
            }
        }
    }

    // 2) 未记录工作区：扫描 workspace/*/ 下含合法 MARK2 标记的目录
    let mut candidates: Vec<Value> = Vec::new();
    if let Ok(entries) = fs::read_dir(layout.workspace_dir()) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if !dir.is_dir() {
                continue;
            }
            if let Marker::Mark2(id) = read_marker(&dir) {
                let path = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
                candidates.push(json!({
                    "path": plain(&path),
                    "workspace_id": id,
                    "updated_ms": dir_modified_ms(&path),
                    "contests": count_contests(&path),
                }));
            }
        }
    }
    if candidates.len() >= 2 {
        return Ok(json!({
            "action": "choose",
            "reason": "multiple",
            "candidates": candidates,
            "message": "发现多份工作区档案，请选择要打开的一份。",
            "default_workspace": plain(&default_workspace),
        }));
    }

    // 3) 默认工作区
    if default_workspace.try_exists().unwrap_or(false) {
        if !default_workspace.is_dir() {
            return Ok(boot_error(
                "occupied",
                Some(&default_workspace),
                format!(
                    "默认工作区位置已被其它文件占用：{}",
                    default_workspace.display()
                ),
                &default_workspace,
            ));
        }
        match read_marker(&default_workspace) {
            Marker::Mark2(id) => {
                let ws_canon = fs::canonicalize(&default_workspace)
                    .unwrap_or_else(|_| default_workspace.clone());
                let ws_text = plain(&ws_canon);
                prefs["workspace"] = json!(ws_text);
                prefs["workspace_id"] = json!(id);
                write_prefs_at(layout.data_root(), &mut prefs)?;
                let external = !is_within(&ws_canon, layout.data_root());
                let last_contest = prefs.get("last_contest").cloned().unwrap_or(Value::Null);
                return Ok(json!({
                    "action": "open",
                    "workspace": ws_text,
                    "workspace_id": id,
                    "created": false,
                    "external": external,
                    "last_contest": last_contest,
                    "notices": notices,
                }));
            }
            Marker::Legacy => {
                return Ok(boot_error(
                    "occupied",
                    Some(&default_workspace),
                    format!(
                        "默认工作区目录内是旧版档案，不会自动打开或覆盖：{}",
                        default_workspace.display()
                    ),
                    &default_workspace,
                ));
            }
            Marker::Invalid => {
                let empty = fs::read_dir(&default_workspace)
                    .map(|mut r| r.next().is_none())
                    .unwrap_or(false);
                if empty {
                    return init_default_workspace(&layout, &default_workspace, notices);
                }
                return Ok(boot_error(
                    "occupied",
                    Some(&default_workspace),
                    format!(
                        "默认工作区目录已存在其它内容，无法自动初始化：{}",
                        default_workspace.display()
                    ),
                    &default_workspace,
                ));
            }
        }
    }
    init_default_workspace(&layout, &default_workspace, notices)
}

// ---------------------------------------------------------------------------
// storage-info / storage-set-dir / storage-reset / cache-clean
// ---------------------------------------------------------------------------

pub fn storage_info_at(layout: &Layout) -> Result<Value> {
    let prefs = read_prefs(layout.data_root());
    let recordings = effective_dir(&prefs, "recordings_dir", layout.recordings_dir());
    let exports = effective_dir(&prefs, "exports_dir", layout.exports_dir());
    let backups_dir = effective_dir(&prefs, "backups_dir", layout.backups_dir());
    let free_bytes = ccb_win_platform::available_bytes(layout.data_root()).ok();
    let backups = scan_backups(&backups_dir);
    let (cache_files, cache_bytes) = tree_stats(&layout.cache_dir());
    let workspace_path = pref_str(&prefs, "workspace").map(PathBuf::from);
    let (workspace_files, workspace_bytes) = match workspace_path.as_deref() {
        Some(p) if p.is_dir() => {
            let (files, bytes) = tree_stats(p);
            (Some(files), Some(bytes))
        }
        _ => (None, None),
    };
    Ok(json!({
        "data_root": plain(layout.data_root()),
        "install_root": plain(layout.install_root()),
        "base_root": plain(layout.base_root()),
        "redirected": layout.redirected(),
        "default_workspace": plain(&layout.default_workspace()),
        "workspace": pref_str(&prefs, "workspace").map(Value::String).unwrap_or(Value::Null),
        "workspace_id": pref_str(&prefs, "workspace_id").map(Value::String).unwrap_or(Value::Null),
        "free_bytes": free_bytes,
        "workspace_bytes": workspace_bytes,
        "workspace_files": workspace_files,
        "recordings_dir": plain(&recordings),
        "exports_dir": plain(&exports),
        "backups_dir": plain(&backups_dir),
        "custom": {
            "recordings": pref_str(&prefs, "recordings_dir").is_some(),
            "exports": pref_str(&prefs, "exports_dir").is_some(),
            "backups": pref_str(&prefs, "backups_dir").is_some(),
        },
        "backups": backups,
        "cache_bytes": cache_bytes,
        "cache_files": cache_files,
        "migration": prefs.get("migration").cloned().unwrap_or(Value::Null),
    }))
}

/// 临时或系统元数据文件不参与目录摘要，避免资源管理器/同步工具扰动摘要值。
fn digest_ignored_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".lock"
        || lower == "thumbs.db"
        || lower == "desktop.ini"
        || lower == ".ds_store"
        || lower.starts_with(".~")
        || lower.ends_with(".partial")
        || lower.ends_with(".tmp")
        || lower.ends_with(".temp")
        || lower.ends_with('~')
}

/// 备份目录的稳定摘要：按相对路径排序，拼接“相对路径 + 文件 SHA-256”。
/// 空目录返回空输入的 SHA-256；读取失败、遇到联接/符号链接或超过规模上限时返回 None（不伪造）。
fn directory_sha256(root: &Path) -> Option<String> {
    fn collect(
        base: &Path,
        dir: &Path,
        files: &mut Vec<(String, PathBuf)>,
        total: &mut u64,
    ) -> Option<()> {
        for entry in fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let name = name.to_str()?;
            if digest_ignored_name(name) {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if files.len() > DIGEST_MAX_FILES || *total > DIGEST_MAX_BYTES {
                    return None;
                }
                collect(base, &path, files, total)?;
            } else if meta.is_file() {
                if files.len() >= DIGEST_MAX_FILES {
                    return None;
                }
                *total = total.checked_add(meta.len())?;
                if *total > DIGEST_MAX_BYTES {
                    return None;
                }
                let rel = path.strip_prefix(base).ok()?.to_str()?.replace('\\', "/");
                files.push((rel, path));
            }
        }
        Some(())
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    collect(root, root, &mut files, &mut total)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (rel, path) in &files {
        let (sha, _) = stream(path, None).ok()?;
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update(sha.as_bytes());
        hasher.update(b"\n");
    }
    Some(format!("{:x}", hasher.finalize()))
}

fn scan_backups(dir: &Path) -> Vec<Value> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut rows: Vec<(u64, String, PathBuf, u64, Option<String>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let (_, bytes) = tree_stats(&path);
        let digest = directory_sha256(&path);
        rows.push((modified_ms, name, path, bytes, digest));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    rows.truncate(MAX_BACKUPS);
    rows.into_iter()
        .map(|(modified_ms, name, path, bytes, sha256)| {
            json!({
                "path": plain(&path),
                "name": name,
                "bytes": bytes,
                "modified_ms": modified_ms,
                "sha256": sha256,
            })
        })
        .collect()
}

pub fn storage_set_dir_at(layout: &Layout, kind: &str, raw: &str) -> Result<Value> {
    let key = match kind {
        "recordings" => "recordings_dir",
        "exports" => "exports_dir",
        "backups" => "backups_dir",
        _ => return Err("不支持的数据目录类型".into()),
    };
    let mut prefs = read_prefs(layout.data_root());
    if raw.is_empty() {
        prefs[key] = Value::Null;
        write_prefs_at(layout.data_root(), &mut prefs)?;
        return storage_info_at(layout);
    }
    let path = PathBuf::from(raw);
    require_local_disk(&path)?;
    if let Some(workspace) = pref_str(&prefs, "workspace") {
        let workspace = PathBuf::from(workspace);
        if is_within(&path, &workspace) || same_path(&path, &workspace) {
            return Err("不能使用当前工作区内的目录保存档案数据".into());
        }
    }
    let install_root = layout.install_root();
    for forbidden in [
        install_root.join("02-Control").join("app"),
        install_root.join("01-Swarm"),
        install_root.join("03-BTFly"),
        install_root.join("04-Setup"),
    ] {
        if is_within(&path, &forbidden) || same_path(&path, &forbidden) {
            return Err("不能用程序安装目录保存档案数据".into());
        }
    }
    if path.try_exists().unwrap_or(false) {
        if !path.is_dir() {
            return Err("指定路径已存在但不是文件夹".into());
        }
    } else {
        fs::create_dir_all(&path).map_err(|e| format!("无法创建目录 {}：{e}", path.display()))?;
    }
    let probe = path.join(format!(".ccb-write-test-{}-{}", std::process::id(), now()));
    let probe_result = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = fs::File::create_new(&probe)?;
        file.write_all(b"ccb")?;
        file.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(&probe);
    if let Err(e) = probe_result {
        return Err(format!("目录不可写：{}（{e}）", path.display()).into());
    }
    prefs[key] = json!(raw);
    write_prefs_at(layout.data_root(), &mut prefs)?;
    storage_info_at(layout)
}

fn storage_reset_at(layout: &Layout) -> Result<Value> {
    let mut prefs = read_prefs(layout.data_root());
    prefs["recordings_dir"] = Value::Null;
    prefs["exports_dir"] = Value::Null;
    prefs["backups_dir"] = Value::Null;
    write_prefs_at(layout.data_root(), &mut prefs)?;
    storage_info_at(layout)
}

fn cache_clean_at(layout: &Layout) -> Result<Value> {
    let cache = layout.cache_dir();
    let mut freed_bytes = 0u64;
    let mut removed_files = 0u64;
    if cache.is_dir() {
        clean_cache_dir(&cache, &mut freed_bytes, &mut removed_files)?;
    }
    Ok(json!({
        "freed_bytes": freed_bytes,
        "removed_files": removed_files,
    }))
}

fn clean_cache_dir(dir: &Path, freed_bytes: &mut u64, removed_files: &mut u64) -> Result<()> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("无法读取缓存目录 {}：{e}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_dir() {
            clean_cache_dir(&path, freed_bytes, removed_files)?;
            fs::remove_dir(&path)
                .map_err(|e| format!("无法清理缓存目录 {}：{e}", path.display()))?;
        } else {
            let size = meta.len();
            fs::remove_file(&path)
                .map_err(|e| format!("无法清理缓存文件 {}：{e}", path.display()))?;
            *freed_bytes = freed_bytes.saturating_add(size);
            *removed_files = removed_files.saturating_add(1);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 数据迁移
// ---------------------------------------------------------------------------

struct MigItem {
    name: &'static str,
    files: u64,
    bytes: u64,
}

struct MigPlan {
    target: PathBuf,
    problems: Vec<String>,
    items: Vec<MigItem>,
    total_files: u64,
    total_bytes: u64,
    free_bytes: Option<u64>,
    required_bytes: u64,
}

// ---------------------------------------------------------------------------
// 本机目录浏览（只读）+ 新建文件夹，供界面目录树选择器使用
// ---------------------------------------------------------------------------

const BROWSE_LIMIT: usize = 2000;

fn local_dir(raw: &str) -> Result<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入文件夹路径".into());
    }
    let given = PathBuf::from(trimmed);
    if !given.is_absolute() {
        return Err("请输入本机磁盘上的绝对路径".into());
    }
    let canonical = given
        .canonicalize()
        .map_err(|_| format!("无法访问目录：{trimmed}"))?;
    if !matches!(
        canonical.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) {
        return Err("只支持浏览本机磁盘目录".into());
    }
    if !canonical.is_dir() {
        return Err("所选路径不是文件夹".into());
    }
    Ok(canonical)
}

fn fs_browse(raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        let roots: Vec<Value> = ccb_win_platform::drive_roots()
            .into_iter()
            .map(|(path, label)| json!({ "path": path, "label": label }))
            .collect();
        let home = std::env::var("USERPROFILE")
            .ok()
            .and_then(|value| PathBuf::from(value).canonicalize().ok())
            .map(|value| plain(&value));
        return Ok(json!({
            "path": Value::Null,
            "parent": Value::Null,
            "home": home,
            "roots": roots,
            "entries": [],
            "dirs": 0,
            "files": 0,
            "truncated": false,
        }));
    }
    let target = local_dir(trimmed)?;
    let mut dirs: Vec<(String, String)> = Vec::new();
    let mut files: Vec<(String, String)> = Vec::new();
    let reader = fs::read_dir(&target).map_err(|e| format!("无法读取目录：{e}"))?;
    for entry in reader.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        if file_type.is_dir() {
            dirs.push((lower, name));
        } else if file_type.is_file() {
            files.push((lower, name));
        } else if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                dirs.push((lower, name));
            } else if meta.is_file() {
                files.push((lower, name));
            }
        }
    }
    dirs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let dirs_total = dirs.len();
    let files_total = files.len();
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut count = 0usize;
    for is_dir in [true, false] {
        let bucket = if is_dir { &dirs } else { &files };
        for (_, name) in bucket {
            if count >= BROWSE_LIMIT {
                truncated = true;
                break;
            }
            let Ok(entry) = fs::metadata(target.join(name)) else {
                continue;
            };
            let kind = if entry.is_dir() {
                "dir"
            } else if entry.is_file() {
                "file"
            } else {
                continue;
            };
            let path = plain(&target.join(name));
            let item = if kind == "dir" {
                json!({ "name": name, "path": path, "kind": "dir" })
            } else {
                json!({
                    "name": name,
                    "path": path,
                    "kind": "file",
                    "bytes": entry.len(),
                    "modified_ms": entry.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64),
                })
            };
            entries.push(item);
            count += 1;
        }
        if truncated && count >= BROWSE_LIMIT {
            break;
        }
    }
    let parent = target.parent().map(plain);
    let free_bytes = ccb_win_platform::available_bytes(&target).ok();
    Ok(json!({
        "path": plain(&target),
        "parent": parent,
        "entries": entries,
        "dirs": dirs_total,
        "files": files_total,
        "truncated": truncated,
        "free_bytes": free_bytes,
    }))
}

fn fs_mkdir(parent_raw: &str, name_raw: &str) -> Result<Value> {
    let parent = local_dir(parent_raw)?;
    let name = name_raw.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err("请输入有效的文件夹名称".into());
    }
    if name.chars().count() > 120 {
        return Err("文件夹名称过长".into());
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return Err("文件夹名称不能包含 < > : \" / \\ | ? * 等字符".into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("文件夹名称不能以句点或空格结尾".into());
    }
    let target = parent.join(name);
    if target.exists() {
        return Err("同名文件或文件夹已存在".into());
    }
    fs::create_dir(&target).map_err(|e| format!("新建文件夹失败：{e}"))?;
    Ok(json!({ "ok": true, "path": plain(&target), "parent": plain(&parent) }))
}

#[cfg(test)]
thread_local!(static FREE_OVERRIDE: std::cell::Cell<Option<Option<u64>>> = const { std::cell::Cell::new(None) });
#[cfg(test)]
thread_local!(static FAIL_VERIFY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

fn migration_sources(layout: &Layout, prefs: &Value) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("workspace", layout.workspace_dir()),
        (
            "recordings",
            effective_dir(prefs, "recordings_dir", layout.recordings_dir()),
        ),
        (
            "exports",
            effective_dir(prefs, "exports_dir", layout.exports_dir()),
        ),
        (
            "backups",
            effective_dir(prefs, "backups_dir", layout.backups_dir()),
        ),
        ("settings", layout.settings_dir()),
        ("logs", layout.logs_dir()),
    ]
}

fn nearest_available_bytes(target: &Path) -> Option<u64> {
    let mut cur = if target.is_dir() {
        target.to_path_buf()
    } else {
        target.parent()?.to_path_buf()
    };
    loop {
        if cur.is_dir()
            && let Ok(free) = ccb_win_platform::available_bytes(&cur)
        {
            return Some(free);
        }
        let parent = cur.parent()?.to_path_buf();
        if parent == cur {
            return None;
        }
        cur = parent;
    }
}

fn plan_free_bytes(target: &Path) -> Option<u64> {
    #[cfg(test)]
    if let Some(value) = FREE_OVERRIDE.with(|c| c.get()) {
        return value;
    }
    nearest_available_bytes(target)
}

fn migration_plan(layout: &Layout, target_str: &str, prefs: &Value) -> MigPlan {
    let mut problems: Vec<String> = Vec::new();
    let target = PathBuf::from(target_str);
    let absolute_local = require_local_disk(&target).is_ok();
    if !absolute_local {
        problems.push("目标必须是本机磁盘上的绝对路径".to_string());
    }

    let sources = migration_sources(layout, prefs);
    let mut items = Vec::new();
    let mut total_files = 0u64;
    let mut total_bytes = 0u64;
    for (name, src) in &sources {
        let (files, bytes) = tree_stats(src);
        total_files = total_files.saturating_add(files);
        total_bytes = total_bytes.saturating_add(bytes);
        items.push(MigItem { name, files, bytes });
    }
    let required_bytes = total_bytes.saturating_add(MIGRATION_MARGIN);
    let mut free_bytes = None;

    if absolute_local {
        let data_root = layout.data_root();
        if same_path(&target, data_root) {
            problems.push("目标目录与当前数据目录相同".to_string());
        } else if is_within(&target, data_root) || is_within(data_root, &target) {
            problems.push("目标目录不能与当前数据目录互为父子目录".to_string());
        }
        match target.parent() {
            Some(parent) if parent.is_dir() => {
                free_bytes = plan_free_bytes(&target);
            }
            _ => problems.push("目标目录的上级目录不存在".to_string()),
        }
        if free_bytes.is_none() {
            free_bytes = plan_free_bytes(&target);
        }
        if target.try_exists().unwrap_or(false) {
            if !target.is_dir() {
                problems.push("目标路径已存在且不是目录".to_string());
            } else if same_path(&target, layout.base_root()) {
                // 恢复默认位置：允许目标已有程序目录与旧数据；旧工作区编号不同或来源不明时拒绝覆盖。
                let old_ws = target.join("workspace").join("default");
                match read_marker(&old_ws) {
                    Marker::Mark2(existing) => {
                        if let Some(current) = pref_str(prefs, "workspace_id")
                            && !existing.eq_ignore_ascii_case(&current)
                        {
                            problems.push(format!(
                                "默认位置已有另一份工作区（编号 {existing}），不能覆盖"
                            ));
                        }
                    }
                    Marker::Legacy => {
                        problems.push("默认位置已有旧版工作区，不会覆盖".to_string());
                    }
                    Marker::Invalid => {
                        if old_ws.is_dir()
                            && fs::read_dir(&old_ws)
                                .map(|mut r| r.next().is_some())
                                .unwrap_or(false)
                        {
                            problems.push(
                                "默认位置的工作区目录非空且不是本系统工作区，不能覆盖".to_string(),
                            );
                        }
                    }
                }
            } else {
                let empty = fs::read_dir(&target)
                    .map(|mut r| r.next().is_none())
                    .unwrap_or(false);
                if !empty {
                    problems.push("目标目录非空".to_string());
                }
            }
        }
        if let Some(free) = free_bytes
            && free < required_bytes
        {
            problems.push(format!(
                "可用空间不足：需要 {required_bytes} 字节，可用 {free} 字节"
            ));
        }
    }

    MigPlan {
        target,
        problems,
        items,
        total_files,
        total_bytes,
        free_bytes,
        required_bytes,
    }
}

fn migrate_preview_at(layout: &Layout, target_str: &str) -> Result<Value> {
    let prefs = read_prefs(layout.data_root());
    let plan = migration_plan(layout, target_str, &prefs);
    let items: Vec<Value> = plan
        .items
        .iter()
        .map(|item| json!({"name": item.name, "files": item.files, "bytes": item.bytes}))
        .collect();
    Ok(json!({
        "ok": plan.problems.is_empty(),
        "problems": plan.problems,
        "target": target_str,
        "items": items,
        "total_files": plan.total_files,
        "total_bytes": plan.total_bytes,
        "free_bytes": plan.free_bytes,
        "required_bytes": plan.required_bytes,
    }))
}

fn migrate_run_at(layout: &Layout, target_str: &str, recording: bool) -> Result<Value> {
    let prefs = read_prefs(layout.data_root());
    let plan = migration_plan(layout, target_str, &prefs);
    if !plan.problems.is_empty() {
        return Err(format!("无法迁移：{}", plan.problems.join("；")).into());
    }
    let target = plan.target;
    if recording {
        let mut deferred = prefs;
        deferred["migration"] = json!({
            "target": target_str,
            "requested_ms": now(),
            "state": "deferred",
        });
        write_prefs_at(layout.data_root(), &mut deferred)?;
        return Ok(json!({"state": "deferred"}));
    }

    // 复制前重新读取偏好，确保目录与最新状态一致。
    let prefs_now = read_prefs(layout.data_root());
    let sources = migration_sources(layout, &prefs_now);
    let restore_default = same_path(&target, layout.base_root());
    if restore_default {
        // 恢复默认位置：把该处旧数据改名保留（不删除），避免新旧文件混杂。
        let stamp = now();
        for name in ["workspace", "recordings", "exports", "backups", "logs"] {
            let old = target.join(name);
            if old.try_exists().unwrap_or(false) {
                let aside = target.join(format!("{name}.ccb-prev-{stamp}"));
                fs::rename(&old, &aside).map_err(|e| {
                    format!(
                        "无法保留默认位置的旧数据 {}：{e}。原数据未改动。",
                        old.display()
                    )
                })?;
            }
        }
    } else if target.try_exists().unwrap_or(false) {
        let empty_dir = target.is_dir()
            && fs::read_dir(&target)
                .map(|mut r| r.next().is_none())
                .unwrap_or(false);
        if !empty_dir {
            return Err("无法迁移：目标目录非空".into());
        }
    }
    fs::create_dir_all(&target)
        .map_err(|e| format!("无法创建目标目录 {}：{e}。原数据未改动。", target.display()))?;

    let mut copied: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut files = 0u64;
    let mut bytes = 0u64;
    for (name, src) in &sources {
        if !src.is_dir() {
            continue;
        }
        let dst = target.join(name);
        let skip_location = *name == "settings";
        if let Err(e) = copy_tree(
            src,
            &dst,
            skip_location,
            &mut copied,
            &mut files,
            &mut bytes,
        ) {
            return Err(format!("迁移失败：{e}。原数据未改动，目标副本已保留供排查。").into());
        }
    }
    if let Err(e) = verify_copied(&copied) {
        return Err(format!("迁移校验失败：{e}。原数据未改动，目标副本已保留供排查。").into());
    }
    if let Err(e) = verify_workspace_copy(layout, &prefs_now, &target) {
        return Err(format!("迁移校验失败：{e}。原数据未改动，目标副本已保留供排查。").into());
    }

    // 校验全部通过后才更新目标偏好与指针。
    let old_root = layout.data_root().to_path_buf();
    let mut target_prefs = read_prefs(&target);
    let mut workspace_value: Option<String> = None;
    if let Some(ws_text) = pref_str(&target_prefs, "workspace") {
        let ws_path = PathBuf::from(&ws_text);
        let mapped = if is_within(&ws_path, &old_root) {
            relative_to(&ws_path, &old_root).map(|rel| target.join(rel))
        } else {
            None
        };
        match mapped {
            Some(new_path) => {
                let text = plain(&new_path);
                target_prefs["workspace"] = json!(text);
                workspace_value = Some(text);
            }
            None => {
                workspace_value = Some(ws_text);
            }
        }
    }
    target_prefs["migration"] = Value::Null;
    if let Err(e) = write_prefs_at(&target, &mut target_prefs) {
        return Err(format!("迁移失败：{e}。原数据未改动，目标副本已保留供排查。").into());
    }

    let base = layout.base_root();
    let pointer_result = if same_path(&target, base) {
        remove_pointer(base).map_err(|e| e.to_string())
    } else {
        write_pointer(base, &target).map_err(|e| e.to_string())
    };
    if let Err(e) = pointer_result {
        return Err(format!(
            "迁移失败：无法更新数据位置指针：{e}。原数据未改动，目标副本已保留供排查。"
        )
        .into());
    }

    Ok(json!({
        "state": "done",
        "from": plain(&old_root),
        "target": plain(&target),
        "files": files,
        "bytes": bytes,
        "workspace": workspace_value,
    }))
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    skip_location: bool,
    copied: &mut Vec<(PathBuf, PathBuf)>,
    files: &mut u64,
    bytes: &mut u64,
) -> Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Err(format!("拒绝复制符号链接：{}", src.display()).into());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        let mut entries: Vec<_> = fs::read_dir(src)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            if skip_location && name == "location.json" {
                continue;
            }
            copy_tree(&entry.path(), &dst.join(&name), false, copied, files, bytes)?;
        }
    } else if meta.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
        let size = fs::metadata(dst)?.len();
        *files = files.saturating_add(1);
        *bytes = bytes.saturating_add(size);
        copied.push((src.to_path_buf(), dst.to_path_buf()));
    } else {
        return Err(format!("不支持的文件类型：{}", src.display()).into());
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), size))
}

fn verify_copied(copied: &[(PathBuf, PathBuf)]) -> Result<()> {
    #[cfg(test)]
    if FAIL_VERIFY.with(|c| c.get()) {
        return Err("模拟迁移校验失败".into());
    }
    for (src, dst) in copied {
        let (src_hash, src_size) = hash_file(src)?;
        let (dst_hash, dst_size) = hash_file(dst)?;
        if src_hash != dst_hash || src_size != dst_size {
            return Err(format!("复制文件校验不一致：{}", dst.display()).into());
        }
    }
    Ok(())
}

fn verify_workspace_copy(layout: &Layout, prefs: &Value, target: &Path) -> Result<()> {
    let data_root = layout.data_root();
    let mut candidates: Vec<(PathBuf, Option<String>)> = Vec::new();
    if let Some(ws_text) = pref_str(prefs, "workspace") {
        let ws = PathBuf::from(ws_text);
        if is_within(&ws, data_root)
            && let Some(rel) = relative_to(&ws, data_root)
        {
            let copied = target.join(rel);
            if copied.is_dir() {
                let expected = match read_marker(&ws) {
                    Marker::Mark2(id) => Some(id),
                    _ => None,
                };
                candidates.push((copied, expected));
            }
        }
    }
    let default_rel = Path::new("workspace").join("default");
    let copied_default = target.join(&default_rel);
    if copied_default.is_dir() {
        let source_default = data_root.join(&default_rel);
        let expected = match read_marker(&source_default) {
            Marker::Mark2(id) => Some(id),
            _ => None,
        };
        candidates.push((copied_default, expected));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for (copied, expected) in candidates {
        if seen.iter().any(|p| same_path(p, &copied)) {
            continue;
        }
        seen.push(copied.clone());
        let archive = Archive::open(&copied)
            .map_err(|e| format!("迁移后的工作区无法打开（{}）：{e}", copied.display()))?;
        let actual = archive.workspace_id().map(str::to_owned);
        drop(archive);
        match expected {
            Some(id) => {
                if actual.as_deref() != Some(id.as_str()) {
                    return Err(format!(
                        "迁移后的工作区编号与原档案不一致（{}）",
                        copied.display()
                    )
                    .into());
                }
            }
            None => {
                if actual.is_none() {
                    return Err(
                        format!("迁移后的工作区缺少稳定编号（{}）", copied.display()).into(),
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccb_domain::layout::read_pointer;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-storage-{}-{}-{}",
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
                    .starts_with("ccb-storage-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    /// 以 `root` 作为数据根构造布局（可执行文件位于 `root/app`）。
    fn layout_for(root: &Path) -> Layout {
        Layout::resolve_with(&root.join("app").join("ccb-desktop.exe"), None)
    }

    fn write(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn boot_resolve_creates_default_and_reopens_same_id() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let first = boot_resolve_at(&layout, false)?;
        assert_eq!(first["action"], "open");
        assert_eq!(first["created"], true);
        assert_eq!(first["external"], false);
        let id = first["workspace_id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 32);
        let ws = first["workspace"].as_str().unwrap().to_string();
        assert!(Path::new(&ws).join(".ccb").is_file());
        for dir in [
            layout.settings_dir(),
            layout.workspace_dir(),
            layout.recordings_dir(),
            layout.exports_dir(),
            layout.backups_dir(),
            layout.logs_dir(),
            layout.cache_dir(),
        ] {
            assert!(dir.is_dir(), "缺少目录 {}", dir.display());
        }
        let prefs = read_prefs(t.path());
        assert_eq!(prefs["workspace"], json!(ws));
        assert_eq!(prefs["workspace_id"], json!(id));

        prefs_last_contest_at(&layout, "c-demo")?;
        let second = boot_resolve_at(&layout, false)?;
        assert_eq!(second["action"], "open");
        assert_eq!(second["created"], false);
        assert_eq!(second["workspace_id"], json!(id));
        assert_eq!(second["external"], false);
        assert_eq!(second["last_contest"], "c-demo");
        assert_eq!(second["workspace"], json!(ws));
        Ok(())
    }

    #[test]
    fn boot_resolve_reports_missing_identity_occupied_and_choose() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());

        // 1) 默认目录非空但无合法标记 -> occupied
        fs::create_dir_all(layout.workspace_dir().join("default")).unwrap();
        write(
            &layout.workspace_dir().join("default").join("notes.txt"),
            b"x",
        );
        let occupied = boot_resolve_at(&layout, false)?;
        assert_eq!(occupied["action"], "error");
        assert_eq!(occupied["reason"], "occupied");
        assert_eq!(
            occupied["path"],
            layout.default_workspace().to_string_lossy().as_ref()
        );
        assert!(occupied["message"].as_str().unwrap().contains("默认工作区"));
        fs::remove_dir_all(layout.workspace_dir().join("default")).unwrap();

        // 2) 全新目录 -> 初始化
        let opened = boot_resolve_at(&layout, false)?;
        assert_eq!(opened["action"], "open");
        assert_eq!(opened["created"], true);
        let ws = opened["workspace"].as_str().unwrap().to_string();
        let id = opened["workspace_id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 32);

        // 3) 偏好中的目录不存在 -> missing
        let mut prefs = read_prefs(t.path());
        prefs["workspace"] = json!(t.path().join("gone").to_string_lossy());
        write_prefs_at(t.path(), &mut prefs)?;
        let missing = boot_resolve_at(&layout, false)?;
        assert_eq!(missing["action"], "error");
        assert_eq!(missing["reason"], "missing");

        // 4) 编号与上次记录不一致 -> identity
        let mut prefs = read_prefs(t.path());
        prefs["workspace"] = json!(ws);
        prefs["workspace_id"] = json!("0".repeat(32));
        write_prefs_at(t.path(), &mut prefs)?;
        let identity = boot_resolve_at(&layout, false)?;
        assert_eq!(identity["action"], "error");
        assert_eq!(identity["reason"], "identity");
        assert!(identity["message"].as_str().unwrap().contains("不自动合并"));

        // 5) 旧版标记 -> legacy；其它内容 -> invalid
        let legacy = t.path().join("legacy-ws");
        fs::create_dir_all(&legacy).unwrap();
        write(&legacy.join(".ccb"), LEGACY_MARK);
        let mut prefs = read_prefs(t.path());
        prefs["workspace"] = json!(legacy.to_string_lossy());
        prefs["workspace_id"] = Value::Null;
        write_prefs_at(t.path(), &mut prefs)?;
        let legacy_result = boot_resolve_at(&layout, false)?;
        assert_eq!(legacy_result["reason"], "legacy");
        write(&legacy.join(".ccb"), b"garbage");
        let invalid_result = boot_resolve_at(&layout, false)?;
        assert_eq!(invalid_result["reason"], "invalid");

        // 6) 多候选 -> choose
        let mut prefs = read_prefs(t.path());
        prefs["workspace"] = Value::Null;
        prefs["workspace_id"] = Value::Null;
        write_prefs_at(t.path(), &mut prefs)?;
        let ws_a = layout.workspace_dir().join("alpha");
        let ws_b = layout.workspace_dir().join("beta");
        fs::remove_dir_all(layout.default_workspace())?;
        let a = Archive::init(&ws_a)?;
        a.contest("c1", "赛事一")?;
        drop(a);
        let b = Archive::init(&ws_b)?;
        let b_id = b.workspace_id().unwrap().to_string();
        drop(b);
        let choose = boot_resolve_at(&layout, false)?;
        assert_eq!(choose["action"], "choose");
        assert_eq!(choose["reason"], "multiple");
        let rows = choose["candidates"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let beta = rows
            .iter()
            .find(|r| r["workspace_id"] == json!(b_id))
            .unwrap();
        assert!(beta["updated_ms"].is_u64());
        assert_eq!(beta["contests"], 0);
        let alpha = rows
            .iter()
            .find(|r| r["workspace_id"] != json!(b_id))
            .unwrap();
        assert_eq!(alpha["contests"], 1);
        assert_eq!(
            choose["default_workspace"],
            layout.default_workspace().to_string_lossy().as_ref()
        );
        Ok(())
    }

    #[test]
    fn storage_info_and_set_dir_validation_and_reset() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());
        boot_resolve_at(&layout, false)?;
        let info = storage_info_at(&layout)?;
        assert_eq!(
            info["data_root"],
            layout.data_root().to_string_lossy().as_ref()
        );
        assert_eq!(
            info["install_root"],
            layout.install_root().to_string_lossy().as_ref()
        );
        assert_eq!(
            info["base_root"],
            layout.base_root().to_string_lossy().as_ref()
        );
        assert_eq!(info["redirected"], false);
        assert_eq!(info["custom"]["recordings"], false);
        assert!(info["free_bytes"].is_u64());
        assert!(info["workspace_bytes"].is_u64());
        assert!(info["workspace_files"].is_u64());
        assert_eq!(info["migration"], Value::Null);
        let ws = info["workspace"].as_str().unwrap().to_string();

        // 工作区内被拒绝
        let err = storage_set_dir_at(
            &layout,
            "recordings",
            &Path::new(&ws).join("inside").to_string_lossy(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("工作区"));
        // 相对路径被拒绝
        assert!(storage_set_dir_at(&layout, "recordings", "relative").is_err());
        // 未知 kind
        assert!(storage_set_dir_at(&layout, "other", "C:\\x").is_err());

        // 合法目录：自动创建并写入
        let custom = t.path().join("custom 录像");
        let info = storage_set_dir_at(&layout, "recordings", custom.to_string_lossy().as_ref())?;
        assert_eq!(info["recordings_dir"], custom.to_string_lossy().as_ref());
        assert_eq!(info["custom"]["recordings"], true);
        assert!(custom.is_dir());
        assert!(read_prefs(t.path())["recordings_dir"].as_str().is_some());

        // 备份扫描：一级子目录按修改时间倒序，最多 10 个
        let backups = layout.backups_dir();
        for i in 0..12 {
            let dir = backups.join(format!("bak-{i:02}"));
            fs::create_dir_all(&dir)?;
            write(&dir.join("data.bin"), &[i as u8; 3]);
        }
        let info = storage_info_at(&layout)?;
        let rows = info["backups"].as_array().unwrap();
        assert_eq!(rows.len(), 10);
        assert!(rows.iter().all(|r| r["bytes"] == 3));
        assert!(rows.iter().all(|r| r["modified_ms"].is_u64()));

        // 清除覆盖
        let info = storage_set_dir_at(&layout, "recordings", "")?;
        assert_eq!(info["custom"]["recordings"], false);
        assert_eq!(
            info["recordings_dir"],
            layout.recordings_dir().to_string_lossy().as_ref()
        );

        // storage-reset 清除三类覆盖
        storage_set_dir_at(
            &layout,
            "exports",
            t.path().join("exp").to_string_lossy().as_ref(),
        )?;
        let reset = storage_reset_at(&layout)?;
        assert_eq!(reset["custom"]["exports"], false);
        Ok(())
    }

    #[test]
    fn backup_rows_include_stable_directory_sha256() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());
        fs::create_dir_all(layout.backups_dir())?;
        let bak = layout.backups_dir().join("bak-a");
        write(&bak.join("archive/z.txt"), b"zeta");
        write(&bak.join("archive/sub/a.bin"), b"alpha");

        let info = storage_info_at(&layout)?;
        let rows = info["backups"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        let first = rows[0]["sha256"].as_str().unwrap().to_string();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(rows[0]["name"], json!("bak-a"));
        assert!(rows[0]["bytes"].is_u64());
        assert!(rows[0]["modified_ms"].is_u64());
        assert!(rows[0]["path"].is_string());

        // 同内容、相反创建顺序（已排序合并）：摘要一致
        fs::remove_dir_all(&bak)?;
        write(&bak.join("archive/sub/a.bin"), b"alpha");
        write(&bak.join("archive/z.txt"), b"zeta");
        let again = storage_info_at(&layout)?;
        assert_eq!(again["backups"][0]["sha256"].as_str().unwrap(), first);

        // 临时/系统元数据文件被忽略：摘要不变
        write(&bak.join("archive/Thumbs.db"), b"meta");
        write(&bak.join("archive/.lock"), b"");
        write(&bak.join("archive/upload.partial"), b"partial");
        write(&bak.join("archive/note.tmp"), b"tmp");
        let ignored = storage_info_at(&layout)?;
        assert_eq!(ignored["backups"][0]["sha256"].as_str().unwrap(), first);

        // 任一文件内容变化：摘要变化；新文件：摘要变化
        write(&bak.join("archive/z.txt"), b"zeta-changed");
        let changed = storage_info_at(&layout)?;
        assert_ne!(changed["backups"][0]["sha256"].as_str().unwrap(), first);
        let second = changed["backups"][0]["sha256"]
            .as_str()
            .unwrap()
            .to_string();
        write(&bak.join("archive/extra.txt"), b"extra");
        let added = storage_info_at(&layout)?;
        assert_ne!(added["backups"][0]["sha256"].as_str().unwrap(), second);

        // 空备份目录也得到确定摘要，不伪造为缺失
        let empty = layout.backups_dir().join("bak-empty");
        fs::create_dir_all(&empty)?;
        let info = storage_info_at(&layout)?;
        let empty_row = info["backups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == json!("bak-empty"))
            .unwrap();
        let empty_sha = empty_row["sha256"].as_str().unwrap();
        assert_eq!(empty_sha.len(), 64);
        assert_eq!(
            empty_sha, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "空目录为稳定空摘要"
        );
        Ok(())
    }

    #[test]
    fn storage_set_dir_rejects_program_install_dirs() -> Result<()> {
        let t = Temp::new();
        let control = t.path().join("02-Control");
        fs::create_dir_all(control.join("app"))?;
        let install = t.path().join("01-Swarm");
        fs::create_dir_all(&install)?;
        let layout = Layout::resolve_with(&control.join("app").join("ccb-desktop.exe"), None);
        assert_eq!(layout.install_root(), t.path());
        // app 目录下
        let inside_app = control.join("app").join("data");
        let err = storage_set_dir_at(&layout, "exports", inside_app.to_string_lossy().as_ref())
            .unwrap_err();
        assert!(err.to_string().contains("安装目录"), "{err}");
        // 01-Swarm 下（不区分大小写）
        let inside_swarm = t.path().join("01-swarm").join("sub");
        let err = storage_set_dir_at(&layout, "backups", inside_swarm.to_string_lossy().as_ref())
            .unwrap_err();
        assert!(err.to_string().contains("安装目录"), "{err}");
        assert!(!inside_app.exists());
        Ok(())
    }

    #[test]
    fn cache_clean_only_touches_cache() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());
        boot_resolve_at(&layout, false)?;
        write(&layout.cache_dir().join("a.bin"), b"1234");
        write(&layout.cache_dir().join("sub").join("b.bin"), b"12");
        write(&layout.recordings_dir().join("keep.txt"), b"keep");
        write(&layout.settings_dir().join("extra.txt"), b"settings");
        let result = cache_clean_at(&layout)?;
        assert_eq!(result["removed_files"], 2);
        assert_eq!(result["freed_bytes"], 6);
        assert!(layout.cache_dir().is_dir());
        assert!(fs::read_dir(layout.cache_dir())?.next().is_none());
        assert_eq!(fs::read(layout.recordings_dir().join("keep.txt"))?, b"keep");
        assert_eq!(
            fs::read(layout.settings_dir().join("extra.txt"))?,
            b"settings"
        );
        let again = cache_clean_at(&layout)?;
        assert_eq!(again["removed_files"], 0);
        Ok(())
    }

    #[test]
    fn prefs_preserve_unknown_fields_and_validate_input() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(t.path());
        fs::create_dir_all(layout.settings_dir())?;
        let id = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
        write(
            &prefs_path(t.path()),
            br#"{"schema":"ccb-preferences/1","workspace":null,"workspace_id":null,"last_contest":null,"recordings_dir":null,"exports_dir":null,"backups_dir":null,"migration":null,"updated_ms":1,"extra_field":{"keep":true}}"#,
        );
        let root = t.path().join("ws").to_string_lossy().to_string();
        assert_eq!(
            prefs_set_workspace_at(&layout, &root, id)?,
            json!({"ok":true})
        );
        assert_eq!(prefs_last_contest_at(&layout, "c-9")?, json!({"ok":true}));
        let raw: Value = serde_json::from_str(&fs::read_to_string(prefs_path(t.path()))?)?;
        assert_eq!(raw["extra_field"], json!({"keep": true}));
        assert_eq!(raw["workspace"], json!(root));
        assert_eq!(raw["workspace_id"], json!(id));
        assert_eq!(raw["last_contest"], json!("c-9"));
        assert!(raw["updated_ms"].as_u64().unwrap() > 0);
        // 输入校验
        assert!(prefs_set_workspace_at(&layout, &root, "short").is_err());
        assert!(prefs_set_workspace_at(&layout, "relative", id).is_err());
        assert!(prefs_last_contest_at(&layout, "").is_err());
        Ok(())
    }

    #[test]
    fn migrate_preview_validates_target_and_space() -> Result<()> {
        let t = Temp::new();
        let layout = layout_for(&t.path().join("data"));
        boot_resolve_at(&layout, false)?;
        write(&layout.recordings_dir().join("r.bin"), b"12345");

        let parent = t.path().join("migrate-parent");
        fs::create_dir_all(&parent)?;
        let target = parent.join("target");
        let ok_preview = migrate_preview_at(&layout, target.to_string_lossy().as_ref())?;
        assert_eq!(ok_preview["ok"], true);
        assert_eq!(ok_preview["problems"], json!([]));
        assert_eq!(ok_preview["target"], target.to_string_lossy().as_ref());
        let items = ok_preview["items"].as_array().unwrap();
        let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "workspace",
                "recordings",
                "exports",
                "backups",
                "settings",
                "logs"
            ]
        );
        let total = ok_preview["total_bytes"].as_u64().unwrap();
        assert!(total >= 5);
        assert_eq!(
            ok_preview["required_bytes"].as_u64().unwrap(),
            total + 64 * 1024 * 1024
        );
        assert!(ok_preview["free_bytes"].is_u64());

        // 非空目标
        let non_empty = parent.join("non-empty");
        write(&non_empty.join("exists.txt"), b"x");
        let preview = migrate_preview_at(&layout, non_empty.to_string_lossy().as_ref())?;
        assert_eq!(preview["ok"], false);
        assert!(
            preview["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p == "目标目录非空")
        );

        // 与 data_root 互为父子
        let nested = layout.data_root().join("nested-target");
        let preview = migrate_preview_at(&layout, nested.to_string_lossy().as_ref())?;
        assert_eq!(preview["ok"], false);
        assert!(
            preview["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.to_string().contains("父子"))
        );
        let preview = migrate_preview_at(&layout, layout.data_root().to_string_lossy().as_ref())?;
        assert_eq!(preview["ok"], false);
        assert!(
            preview["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.to_string().contains("相同"))
        );

        // 上级目录不存在
        let missing_parent = parent.join("missing").join("target");
        let preview = migrate_preview_at(&layout, missing_parent.to_string_lossy().as_ref())?;
        assert_eq!(preview["ok"], false);
        assert!(
            preview["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.to_string().contains("上级目录"))
        );

        // 空间不足（测试注入可用空间）
        FREE_OVERRIDE.with(|c| c.set(Some(Some(1))));
        let preview = migrate_preview_at(&layout, target.to_string_lossy().as_ref());
        FREE_OVERRIDE.with(|c| c.set(None));
        let preview = preview?;
        assert_eq!(preview["ok"], false);
        assert!(
            preview["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.to_string().contains("空间不足"))
        );
        Ok(())
    }

    #[test]
    fn migrate_run_moves_copy_and_switches_pointer_keeping_source() -> Result<()> {
        let t = Temp::new();
        let base = t.path().join("base");
        fs::create_dir_all(base.join("app"))?;
        let data = t.path().join("old-data");
        write_pointer(&base, &data)?;
        let layout = Layout::resolve_with(&base.join("app").join("ccb-desktop.exe"), None);
        assert!(layout.redirected());
        let opened = boot_resolve_at(&layout, false)?;
        assert_eq!(opened["action"], "open");
        let id = opened["workspace_id"].as_str().unwrap().to_string();
        let old_ws = opened["workspace"].as_str().unwrap().to_string();
        write(
            &Path::new(&old_ws)
                .join("contests")
                .join("c-1")
                .join("note.txt"),
            b"ws",
        );
        write(&data.join("recordings").join("r.bin"), b"recording");
        write(&data.join("exports").join("e.bin"), b"export");
        write(&data.join("backups").join("b1").join("b.bin"), b"backup");
        write(&data.join("logs").join("l.log"), b"log");
        write(&data.join("cache").join("c.bin"), b"cache-only");
        // 目标 settings 不应复制旧 location.json
        write(
            &data.join("settings").join("location.json"),
            b"{\"stale\":true}",
        );

        let parent = t.path().join("new-parent");
        fs::create_dir_all(&parent)?;
        let target = parent.join("new-data");
        let result = migrate_run_at(&layout, target.to_string_lossy().as_ref(), false)?;
        assert_eq!(result["state"], "done");
        assert_eq!(
            result["from"],
            layout.data_root().to_string_lossy().as_ref()
        );
        assert_eq!(result["target"], target.to_string_lossy().as_ref());
        assert!(result["files"].as_u64().unwrap() >= 6);
        assert!(result["bytes"].as_u64().unwrap() >= 6);
        let new_ws = result["workspace"].as_str().unwrap();
        assert!(new_ws.starts_with(&target.to_string_lossy().to_string()));

        // 目标内容完整、cache 未迁、location.json 未复制
        assert!(
            target
                .join("workspace")
                .join("default")
                .join(".ccb")
                .is_file()
        );
        assert_eq!(
            fs::read(target.join("recordings").join("r.bin"))?,
            b"recording"
        );
        assert_eq!(fs::read(target.join("exports").join("e.bin"))?, b"export");
        assert_eq!(
            fs::read(target.join("backups").join("b1").join("b.bin"))?,
            b"backup"
        );
        assert_eq!(fs::read(target.join("logs").join("l.log"))?, b"log");
        assert!(!target.join("cache").exists());
        assert!(!target.join("settings").join("location.json").exists());
        // 新偏好的 workspace 前缀更新且 migration 清空
        let new_prefs = read_prefs(&target);
        assert_eq!(new_prefs["workspace"], json!(new_ws));
        assert_eq!(new_prefs["workspace_id"], json!(id));
        assert_eq!(new_prefs["migration"], Value::Null);
        assert_eq!(new_prefs["schema"], PREFS_SCHEMA);
        // 指针更新
        assert_eq!(read_pointer(&base), Some(target.clone()));
        // 源数据仍在
        assert_eq!(
            fs::read(data.join("recordings").join("r.bin"))?,
            b"recording"
        );
        assert_eq!(fs::read(data.join("cache").join("c.bin"))?, b"cache-only");
        assert!(Path::new(&old_ws).join(".ccb").is_file());

        // 重新解析布局并 boot 应打开同一工作区且不再 external
        let relocated = Layout::resolve_with(&base.join("app").join("ccb-desktop.exe"), None);
        assert_eq!(relocated.data_root(), target.as_path());
        assert!(relocated.redirected());
        let reopened = boot_resolve_at(&relocated, false)?;
        assert_eq!(reopened["action"], "open");
        assert_eq!(reopened["created"], false);
        assert_eq!(reopened["workspace_id"], json!(id));
        assert_eq!(reopened["external"], false);
        Ok(())
    }

    #[test]
    fn migrate_run_defers_while_recording_then_boot_completes() -> Result<()> {
        let t = Temp::new();
        let base = t.path().join("base");
        fs::create_dir_all(base.join("app"))?;
        let layout = Layout::resolve_with(&base.join("app").join("ccb-desktop.exe"), None);
        let opened = boot_resolve_at(&layout, false)?;
        let id = opened["workspace_id"].as_str().unwrap().to_string();
        write(&layout.recordings_dir().join("r.bin"), b"record");
        let parent = t.path().join("p");
        fs::create_dir_all(&parent)?;
        let target = parent.join("target");

        let deferred = migrate_run_at(&layout, target.to_string_lossy().as_ref(), true)?;
        assert_eq!(deferred, json!({"state": "deferred"}));
        let prefs = read_prefs(layout.data_root());
        assert_eq!(prefs["migration"]["state"], "deferred");
        assert_eq!(
            prefs["migration"]["target"],
            target.to_string_lossy().as_ref()
        );
        assert!(prefs["migration"]["requested_ms"].is_u64());
        assert_eq!(read_pointer(&base), None);

        // 录制中 boot 保持迁移并给出提示
        let still = boot_resolve_at(&layout, true)?;
        assert_eq!(still["action"], "open");
        assert!(!still["notices"].as_array().unwrap().is_empty());
        assert_eq!(
            read_prefs(layout.data_root())["migration"]["state"],
            "deferred"
        );
        assert!(!target.exists());

        // 录制结束后的 boot 自动完成迁移并重新解析数据根
        let migrated = boot_resolve_at(&layout, false)?;
        assert_eq!(migrated["action"], "open");
        assert_eq!(migrated["workspace_id"], json!(id));
        assert!(!migrated["notices"].as_array().unwrap().is_empty());
        assert_eq!(read_pointer(&base), Some(target.clone()));
        assert_eq!(
            fs::read(target.join("recordings").join("r.bin"))?,
            b"record"
        );
        assert_eq!(read_prefs(&target)["migration"], Value::Null);
        Ok(())
    }

    #[test]
    fn migrate_run_failure_keeps_pointer_and_source() -> Result<()> {
        let t = Temp::new();
        let base = t.path().join("base");
        fs::create_dir_all(base.join("app"))?;
        let layout = Layout::resolve_with(&base.join("app").join("ccb-desktop.exe"), None);
        let opened = boot_resolve_at(&layout, false)?;
        let ws = opened["workspace"].as_str().unwrap().to_string();
        write(&layout.recordings_dir().join("r.bin"), b"data");
        let pointer_before = read_pointer(&base);
        assert_eq!(pointer_before, None);
        let parent = t.path().join("p");
        fs::create_dir_all(&parent)?;

        // 校验不通过（目标非空）
        let non_empty = parent.join("non-empty");
        write(&non_empty.join("x"), b"x");
        let err = migrate_run_at(&layout, non_empty.to_string_lossy().as_ref(), false).unwrap_err();
        assert!(err.to_string().contains("目标目录非空"), "{err}");
        assert_eq!(read_pointer(&base), None);
        assert!(
            !layout
                .data_root()
                .join("settings")
                .join("location.json")
                .exists()
        );

        // 复制后校验失败
        let target = parent.join("verify-fail");
        FAIL_VERIFY.with(|c| c.set(true));
        let err = migrate_run_at(&layout, target.to_string_lossy().as_ref(), false);
        FAIL_VERIFY.with(|c| c.set(false));
        let err = err.unwrap_err();
        assert!(err.to_string().contains("原数据未改动"), "{err}");
        assert_eq!(read_pointer(&base), None);
        assert!(
            !layout
                .data_root()
                .join("settings")
                .join("location.json")
                .exists()
        );
        assert!(target.is_dir());
        // 源数据与偏好未受影响
        assert_eq!(fs::read(layout.recordings_dir().join("r.bin"))?, b"data");
        assert_eq!(read_prefs(layout.data_root())["workspace"], json!(ws));
        Ok(())
    }

    #[test]
    fn fs_browse_lists_dirs_files_and_mkdir_guards_local_paths() -> Result<()> {
        let t = Temp::new();
        let base = t.path();
        fs::create_dir_all(base.join("b-folder"))?;
        fs::write(base.join("a-file.txt"), b"hello")?;
        fs::write(base.join("z-file.txt"), b"world!")?;
        let listed = fs_browse(base.to_string_lossy().as_ref())?;
        assert_eq!(listed["path"], json!(plain(base)));
        assert_eq!(listed["dirs"], json!(1));
        assert_eq!(listed["files"], json!(2));
        assert_eq!(listed["truncated"], json!(false));
        let entries = listed["entries"].as_array().unwrap();
        // 文件夹优先，随后文件按名称排序。
        assert_eq!(entries[0]["name"], json!("b-folder"));
        assert_eq!(entries[0]["kind"], json!("dir"));
        assert_eq!(entries[1]["name"], json!("a-file.txt"));
        assert_eq!(entries[1]["kind"], json!("file"));
        assert_eq!(entries[1]["bytes"], json!(5));
        assert_eq!(entries[2]["name"], json!("z-file.txt"));
        assert_eq!(entries[2]["bytes"], json!(6));

        let roots = fs_browse("")?;
        assert!(roots["roots"].as_array().is_some_and(|v| !v.is_empty()));
        assert!(roots.get("home").is_some());

        let made = fs_mkdir(base.to_string_lossy().as_ref(), "新建目录")?;
        let new_path = made["path"].as_str().unwrap();
        assert_eq!(Path::new(new_path).file_name().unwrap(), "新建目录");
        assert!(Path::new(new_path).is_dir());
        assert!(fs_mkdir(base.to_string_lossy().as_ref(), "新建目录").is_err());
        assert!(fs_mkdir(base.to_string_lossy().as_ref(), "a/b").is_err());
        assert!(fs_mkdir(base.to_string_lossy().as_ref(), "..").is_err());
        assert!(fs_browse(r"relative\dir").is_err());
        assert!(fs_browse(base.join("a-file.txt").to_string_lossy().as_ref()).is_err());
        Ok(())
    }
}
