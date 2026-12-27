//! 关于页更新接口：GitHub Releases 检查、下载、SHA-256 校验与安装启动。
//!
//! 发布约定（详见 docs/UPDATER.md）：
//! - Release tag 使用 `v<版本号>`，例如 `v2026.12.28.2`；
//! - 资产提供 Windows 安装包 `CTF-Astionax中枢-Setup-<版本>.exe` 或便携 zip；
//! - 推荐同时上传 `<资产文件名>.sha256`（或 `SHA256SUMS`），用于安装前校验。

use ccb_win_platform::{download_to_file, http};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::AppHandle;

type R<T> = Result<T, String>;

const RELEASE_PREFIX: &str = "https://github.com/ZC-kf/CTF-Astionax/releases/";
const API_LATEST: &str = "https://api.github.com/repos/ZC-kf/CTF-Astionax/releases/latest";
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect()
}

fn version_gt(candidate: &str, current: &str) -> bool {
    let mut a = version_parts(candidate);
    let mut b = version_parts(current);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn parse_checksum(text: &str, filename: &str) -> Option<String> {
    let wanted = filename.to_ascii_lowercase();
    let mut fallback = None;
    for line in text.lines() {
        // 兼容 `SHA256 (file) = <hash>` 形式。
        if line.contains('=') {
            let tail = line.rsplit('=').next().unwrap_or("").trim();
            if is_hex64(tail) && line.to_ascii_lowercase().contains(&wanted) {
                return Some(tail.to_ascii_lowercase());
            }
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        if let Some(hash) = parts.iter().find(|p| is_hex64(p)) {
            let hash = hash.to_ascii_lowercase();
            if parts.len() == 1 {
                fallback = Some(hash);
                continue;
            }
            let named = parts.iter().any(|p| {
                let p = p
                    .trim_matches(['(', ')'])
                    .trim_start_matches('*')
                    .trim_start_matches("./");
                let p = p.rsplit(['/', '\\']).next().unwrap_or(p);
                p.to_ascii_lowercase() == wanted
            });
            if named {
                return Some(hash);
            }
        }
    }
    fallback
}

fn sha256_file(path: &Path) -> R<String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取更新文件：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn sidecar_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("update");
    dest.with_file_name(format!("{name}.sha256"))
}

fn validate_release_url(url: &str) -> R<String> {
    let url = url.trim();
    if !url.starts_with(RELEASE_PREFIX)
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.len() > 4096
    {
        return Err("更新地址不在本项目的 GitHub Releases 地址范围内".into());
    }
    Ok(url.to_string())
}

fn sanitize_filename(name: &str) -> R<String> {
    let name = name.trim();
    let lower = name.to_ascii_lowercase();
    let allowed_ext = lower.ends_with(".exe") || lower.ends_with(".zip");
    if name.is_empty()
        || name.len() > 140
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !allowed_ext
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-()（）".contains(c))
    {
        return Err("更新包文件名不合法".into());
    }
    Ok(name.to_string())
}

fn sanitize_version(version: &str) -> R<String> {
    let v = version.trim().trim_start_matches(['v', 'V']);
    if v.is_empty()
        || v.len() > 48
        || !v
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        || v.contains("..")
    {
        return Err("更新版本号不合法".into());
    }
    Ok(v.to_string())
}

fn updates_root() -> R<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "未找到 LOCALAPPDATA，无法保存更新包".to_string())?;
    Ok(base.join("CCB-ZC").join("updates"))
}

fn asset_rank(name: &str) -> i32 {
    let l = name.to_ascii_lowercase();
    if l.contains("sha256") || l.contains("checksum") || l.ends_with(".sig") || l.ends_with(".txt")
    {
        return -1;
    }
    if l.ends_with(".exe") {
        if l.contains("setup") || l.contains("installer") {
            100
        } else {
            80
        }
    } else if l.ends_with(".zip") {
        if l.contains("windows")
            || l.contains("win64")
            || l.contains("win-x64")
            || l.contains("x64")
        {
            60
        } else {
            50
        }
    } else {
        -1
    }
}

fn asset_list(rel: &Value) -> Vec<Value> {
    rel.get("assets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let name = text(a, "name");
                    if asset_rank(&name) < 0 {
                        return None;
                    }
                    Some(json!({
                        "name": name,
                        "size": a.get("size").and_then(Value::as_u64).unwrap_or(0),
                        "download_url": text(a, "browser_download_url"),
                    }))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn checksum_url_for(rel: &Value, asset_name: &str) -> Option<String> {
    let assets = rel.get("assets")?.as_array()?;
    let exact = format!("{asset_name}.sha256").to_ascii_lowercase();
    let stem = asset_name
        .rsplit_once('.')
        .map(|(a, _)| a)
        .unwrap_or(asset_name);
    let stem_sha = format!("{stem}.sha256").to_ascii_lowercase();
    for a in assets {
        let name = text(a, "name");
        let lower = name.to_ascii_lowercase();
        if lower == exact || lower == stem_sha {
            return Some(text(a, "browser_download_url"));
        }
    }
    for a in assets {
        let name = text(a, "name");
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "sha256sums" | "sha256sums.txt" | "checksums.txt" | "checksums.sha256" | "checksum.txt"
        ) {
            return Some(text(a, "browser_download_url"));
        }
    }
    None
}

fn release_payload(current: &str, rel: &Value, now: u64) -> Value {
    let tag = text(rel, "tag_name");
    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    let assets = asset_list(rel);
    let recommended_name = rel
        .get("assets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let name = text(a, "name");
            let rank = asset_rank(&name);
            (rank >= 0).then_some((rank, name))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, name)| name);
    let recommended = recommended_name.as_ref().and_then(|name| {
        let asset = assets
            .iter()
            .find(|a| a.get("name").and_then(Value::as_str) == Some(name.as_str()))?;
        let mut out = asset.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.insert(
                "checksum_url".into(),
                checksum_url_for(rel, name)
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
        }
        Some(out)
    });
    let newer = version_gt(&latest, current);
    json!({
        "ok": true,
        "state": if newer { "update_available" } else { "latest" },
        "current": current,
        "latest": latest,
        "tag": tag,
        "name": text(rel, "name"),
        "notes": text(rel, "body"),
        "html_url": text(rel, "html_url"),
        "published_at": text(rel, "published_at"),
        "assets": assets,
        "recommended": recommended,
        "checked_ms": now,
    })
}

fn fetch_latest() -> R<Option<Value>> {
    let reply = http(
        "GET",
        API_LATEST,
        &[
            ("Accept", "application/vnd.github+json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
            ("User-Agent", "CTF-Astionax-Updater"),
        ],
        None,
        20_000,
    )
    .map_err(|e| format!("无法连接 GitHub Releases：{e}"))?;
    if reply.status == 404 {
        return Ok(None);
    }
    if reply.status == 403 || reply.status == 429 {
        return Err(format!(
            "GitHub API 暂时限制了更新查询（HTTP {}），请稍后重试或打开发布页",
            reply.status
        ));
    }
    if reply.status != 200 {
        return Err(format!("GitHub Releases 返回 HTTP {}", reply.status));
    }
    let value: Value = serde_json::from_slice(&reply.body)
        .map_err(|e| format!("GitHub Releases 响应格式异常：{e}"))?;
    Ok(Some(value))
}

fn update_check_blocking(current: &str) -> R<Value> {
    let now = now_ms();
    match fetch_latest()? {
        None => Ok(json!({
            "ok": true,
            "state": "no_release",
            "current": current,
            "latest": null,
            "checked_ms": now,
            "message": "GitHub 仓库暂未发布 Release 版本",
        })),
        Some(rel) => Ok(release_payload(current, &rel, now)),
    }
}

fn update_download_blocking(
    url: &str,
    name: &str,
    version: &str,
    checksum_url: Option<&str>,
) -> R<Value> {
    let url = validate_release_url(url)?;
    let name = sanitize_filename(name)?;
    let version = sanitize_version(version)?;
    let dir = updates_root()?.join(&version);
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建更新缓存目录：{e}"))?;
    let dest = dir.join(&name);
    let sidecar = sidecar_path(&dest);
    let _ = fs::remove_file(&sidecar);
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    let reply = download_to_file(
        "GET",
        &url,
        &[
            ("User-Agent", "CTF-Astionax-Updater"),
            ("Accept", "application/octet-stream"),
        ],
        &dest,
        MAX_DOWNLOAD_BYTES,
        180_000,
    )
    .map_err(|e| format!("下载更新包失败：{e}"))?;
    if reply.status != 200 {
        let _ = fs::remove_file(&dest);
        return Err(format!("下载更新包失败：GitHub 返回 HTTP {}", reply.status));
    }
    let digest = match sha256_file(&dest) {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&dest);
            return Err(e);
        }
    };
    let mut verified = false;
    if let Some(cu) = checksum_url.map(str::trim).filter(|s| !s.is_empty()) {
        let cu = validate_release_url(cu)?;
        let cr = http(
            "GET",
            &cu,
            &[
                ("Accept", "application/octet-stream"),
                ("User-Agent", "CTF-Astionax-Updater"),
            ],
            None,
            20_000,
        )
        .map_err(|e| format!("下载 SHA-256 校验文件失败：{e}"))?;
        if cr.status != 200 {
            let _ = fs::remove_file(&dest);
            return Err(format!("SHA-256 校验文件返回 HTTP {}", cr.status));
        }
        let body = String::from_utf8_lossy(&cr.body);
        let expected = parse_checksum(&body, &name)
            .ok_or_else(|| "SHA-256 校验文件中未找到当前更新包的摘要".to_string())?;
        if !expected.eq_ignore_ascii_case(&digest) {
            let _ = fs::remove_file(&dest);
            return Err("SHA-256 校验失败，已删除下载的更新包".into());
        }
        verified = true;
    }
    if verified {
        let line = format!("{digest}  {name}\n");
        if let Err(e) = fs::write(&sidecar, line) {
            let _ = fs::remove_file(&dest);
            return Err(format!("无法写入更新校验记录：{e}"));
        }
    }
    Ok(json!({
        "ok": true,
        "path": dest.to_string_lossy(),
        "name": name,
        "version": version,
        "bytes": reply.bytes,
        "sha256": digest,
        "verified": verified,
        "downloaded_ms": now_ms(),
    }))
}

fn validate_downloaded(path: &str) -> R<PathBuf> {
    let root = updates_root()?;
    let canonical_root = fs::canonicalize(&root).map_err(|e| format!("更新缓存目录不可用：{e}"))?;
    let p = fs::canonicalize(path).map_err(|e| format!("更新包不存在：{e}"))?;
    if !p.starts_with(&canonical_root) || !p.is_file() {
        return Err("只允许运行由本程序下载到更新缓存目录的安装包".into());
    }
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "exe" && ext != "zip" {
        return Err("更新包类型不受支持（仅支持 .exe 安装包或 .zip 便携包）".into());
    }
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "更新包文件名不合法".to_string())?;
    let sidecar = sidecar_path(&p);
    let manifest = fs::read_to_string(&sidecar)
        .map_err(|_| "更新包没有通过 SHA-256 校验记录，已拒绝自动安装".to_string())?;
    let expected = parse_checksum(&manifest, name)
        .ok_or_else(|| "更新包校验记录格式不正确，已拒绝自动安装".to_string())?;
    let actual = sha256_file(&p)?;
    if !expected.eq_ignore_ascii_case(&actual) {
        return Err("更新包校验记录不匹配，已拒绝自动安装".into());
    }
    Ok(p)
}

#[tauri::command]
pub async fn update_check(current: String) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || update_check_blocking(&current))
        .await
        .map_err(|e| format!("更新检查任务失败：{e}"))?
}

#[tauri::command]
pub async fn update_download(
    url: String,
    name: String,
    version: String,
    checksum_url: Option<String>,
) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        update_download_blocking(&url, &name, &version, checksum_url.as_deref())
    })
    .await
    .map_err(|e| format!("更新下载任务失败：{e}"))?
}

/// 启动已校验的 .exe 安装包（随后退出当前进程），或为 .zip 便携包打开所在文件夹。
#[tauri::command]
pub fn update_install(app: AppHandle, path: String) -> R<Value> {
    let p = validate_downloaded(&path)?;
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "exe" {
        std::process::Command::new(&p)
            .spawn()
            .map_err(|e| format!("无法启动更新安装程序：{e}"))?;
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(900));
            handle.exit(0);
        });
        Ok(json!({
            "ok": true,
            "kind": "installer",
            "launched": true,
            "path": p.to_string_lossy(),
        }))
    } else {
        let folder = p.parent().unwrap_or(Path::new(".")).to_path_buf();
        std::process::Command::new("explorer")
            .arg(format!("/select,\"{}\"", p.display()))
            .spawn()
            .map_err(|e| format!("无法打开更新包所在文件夹：{e}"))?;
        Ok(json!({
            "ok": true,
            "kind": "archive",
            "launched": false,
            "path": p.to_string_lossy(),
            "folder": folder.to_string_lossy(),
        }))
    }
}

/// 在系统默认浏览器打开发布页（仅允许本项目 GitHub Releases 地址）。
#[tauri::command]
pub fn update_open_release(url: String) -> R<Value> {
    let url = validate_release_url(&url)?;
    crate::obs::shell_execute_open(Path::new(&url))?;
    Ok(json!({"ok": true, "opened": url}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_dotted_versions() {
        assert!(version_gt("v2026.12.28.2", "2026.12.28.1"));
        assert!(!version_gt("2026.12.28.1", "2026.12.28.1"));
        assert!(!version_gt("2026.12.28", "2026.12.28.1"));
        assert!(version_gt("2027.1.0", "2026.12.28.10"));
    }

    #[test]
    fn parses_sha256_manifest_formats() {
        let h = "a".repeat(64);
        assert_eq!(
            parse_checksum(&format!("{h}  file.exe\n"), "file.exe"),
            Some(h.clone())
        );
        assert_eq!(
            parse_checksum(&format!("{h} *file.exe\n"), "file.exe"),
            Some(h.clone())
        );
        assert_eq!(
            parse_checksum(&format!("{h}\n"), "other.exe"),
            Some(h.clone())
        );
        assert_eq!(
            parse_checksum(&format!("SHA256 (file.exe) = {h}\n"), "file.exe"),
            Some(h)
        );
        assert_eq!(
            parse_checksum(&format!("{}  other.exe\n", "b".repeat(64)), "file.exe"),
            None
        );
    }

    #[test]
    fn ranks_windows_setup_assets() {
        let rel = json!({
            "tag_name": "v2026.12.28.2",
            "name": "v2026.12.28.2",
            "body": "notes",
            "html_url": "https://github.com/ZC-kf/CTF-Astionax/releases/tag/v2026.12.28.2",
            "assets": [
                {"name": "CTF-Astionax中枢-2026.12.28.2-source.zip", "size": 100, "browser_download_url": "https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.2/source.zip"},
                {"name": "CTF-Astionax中枢-Setup-2026.12.28.2.exe", "size": 200, "browser_download_url": "https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.2/setup.exe"},
                {"name": "CTF-Astionax中枢-Setup-2026.12.28.2.exe.sha256", "size": 64, "browser_download_url": "https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.2/setup.exe.sha256"}
            ]
        });
        let out = release_payload("2026.12.28.1", &rel, 1);
        assert_eq!(out["state"], "update_available");
        assert_eq!(out["latest"], "2026.12.28.2");
        assert_eq!(
            out["recommended"]["name"],
            "CTF-Astionax中枢-Setup-2026.12.28.2.exe"
        );
        assert_eq!(
            out["recommended"]["checksum_url"],
            "https://github.com/ZC-kf/CTF-Astionax/releases/download/v2026.12.28.2/setup.exe.sha256"
        );
        let current = release_payload("2026.12.28.2", &rel, 1);
        assert_eq!(current["state"], "latest");
    }

    #[test]
    fn validates_release_urls_and_names() {
        assert!(
            validate_release_url(
                "https://github.com/ZC-kf/CTF-Astionax/releases/download/v1/a.exe"
            )
            .is_ok()
        );
        assert!(
            validate_release_url("https://github.com/other/repo/releases/download/v1/a.exe")
                .is_err()
        );
        assert!(
            validate_release_url("http://github.com/ZC-kf/CTF-Astionax/releases/download/v1/a.exe")
                .is_err()
        );
        assert!(sanitize_filename("CTF-Astionax中枢-Setup-1.0.exe").is_ok());
        assert!(sanitize_filename("../evil.exe").is_err());
        assert!(sanitize_filename("evil.bat").is_err());
        assert!(sanitize_version("v2026.12.28.2").is_ok());
        assert!(sanitize_version("../../x").is_err());
    }
}
