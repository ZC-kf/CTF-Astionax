#![allow(unsafe_code)]
//! 内嵌平台登录与会话捕获。
//!
//! 会话（以及可选的账号/密码字段）只以当前 Windows 用户的 DPAPI 密文保存在本机
//! `%LOCALAPPDATA%\CCB-ZC\connector-session.dpapi`（可用 `CCB_CONNECTOR_DIR` 覆盖目录）。
//! 任何返回值、错误文本和日志都不包含 token、cookie 或密码明文。
//!
//! 捕获通道：
//! - 注入脚本包装 fetch/XHR 读取 Authorization/Tenant，并定时读取 document.cookie 与
//!   localStorage/sessionStorage，通过 `connector_capture` 或回环信标（被 on_navigation
//!   拦截，不会真正发出网络请求）回传；
//! - 后台线程通过 WebView2 cookie 接口读取 HttpOnly cookie（如 cr_jwttoken）。
//!
//! 外部页面内容一律视为不可信：只接受 http/https 页面，只按白名单字段截断后保存候选值。

mod dpapi {
    use core::ffi::c_void;
    use std::{io, ptr};

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    fn blob(data: &[u8]) -> DataBlob {
        DataBlob {
            cb_data: data.len() as u32,
            pb_data: data.as_ptr() as *mut u8,
        }
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *const c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    fn take(out: DataBlob) -> io::Result<Vec<u8>> {
        if out.pb_data.is_null() {
            return Err(io::Error::other("会话加解密没有返回数据"));
        }
        let value =
            unsafe { std::slice::from_raw_parts(out.pb_data, out.cb_data as usize) }.to_vec();
        unsafe { LocalFree(out.pb_data as *mut c_void) };
        Ok(value)
    }

    /// 仅当前 Windows 用户可解密（CurrentUser 范围，不带额外熵）。
    pub fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
        if plain.is_empty() || plain.len() > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "会话内容长度无效",
            ));
        }
        let mut out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &blob(plain),
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                0,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        take(out)
    }

    pub fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
        if sealed.is_empty() || sealed.len() > 128 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "会话密文长度无效",
            ));
        }
        let mut out = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &blob(sealed),
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                0,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        take(out)
    }
}

use serde_json::{Map, Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

type R<T> = Result<T, String>;

const SESSION_FILE: &str = "connector-session.dpapi";
const LOGIN_LABEL: &str = "platform-login";
const WINDOW_TITLE: &str = "平台登录";
const BEACON_HOST: &str = "127.0.0.1";
const BEACON_PORT: u16 = 9;
const BEACON_PATH: &str = "/__ccb_connector_capture__";
const MAX_SESSION_FILE: u64 = 256 * 1024;
const MAX_BEACON_RAW: usize = 32 * 1024;

/// 一次性自动填表账号：只在同一来源的首次成功捕获时写入会话，随后立即清除。
static PENDING_ACCOUNT: Mutex<Option<(String, String)>> = Mutex::new(None);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ---------------------------------------------------------------------------
// DPAPI（crypt32，当前用户范围，不新增 crate）
// ---------------------------------------------------------------------------

fn connector_dir_from(
    override_dir: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = override_dir.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    local_appdata
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join("CCB-ZC"))
}

fn connector_dir() -> R<PathBuf> {
    connector_dir_from(
        std::env::var_os("CCB_CONNECTOR_DIR").as_deref(),
        std::env::var_os("LOCALAPPDATA").as_deref(),
    )
    .ok_or_else(|| "无法定位本机会话保存目录".to_string())
}

fn session_path(dir: &Path) -> PathBuf {
    dir.join(SESSION_FILE)
}

/// 尽力把会话文件 ACL 收紧到当前用户；DPAPI 当前用户加密是主要保护。
fn restrict_file_to_current_user(path: &Path) {
    let Some(user) = std::env::var("USERNAME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && !v.contains(['\\', '/', '"', ';']))
    else {
        return;
    };
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let exe = root.join("System32").join("icacls.exe");
    if !exe.is_file() {
        return;
    }
    let _ = Command::new(exe)
        .arg(path)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("{user}:F"))
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// ---------------------------------------------------------------------------
// 会话结构与落盘
// ---------------------------------------------------------------------------

#[derive(Default)]
struct StoredSession {
    saved_at_ms: u64,
    origin: String,
    token: String,
    cookies: String,
    authorization: String,
    tenant: String,
    account: String,
    /// 可选字段：保留结构兼容，当前命令不会写入密码。
    password: String,
    storage: Map<String, Value>,
}

impl StoredSession {
    fn to_value(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("saved_at_ms".into(), json!(self.saved_at_ms));
        obj.insert("origin".into(), json!(self.origin));
        obj.insert("token".into(), json!(self.token));
        if !self.cookies.is_empty() {
            obj.insert("cookies".into(), json!(self.cookies));
        }
        if !self.authorization.is_empty() {
            obj.insert("authorization".into(), json!(self.authorization));
        }
        if !self.tenant.is_empty() {
            obj.insert("tenant".into(), json!(self.tenant));
        }
        if !self.account.is_empty() {
            obj.insert("account".into(), json!(self.account));
        }
        if !self.password.is_empty() {
            obj.insert("password".into(), json!(self.password));
        }
        if !self.storage.is_empty() {
            obj.insert("storage".into(), Value::Object(self.storage.clone()));
        }
        Value::Object(obj)
    }

    fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let s = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let storage = obj
            .get("storage")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        Some(Self {
            saved_at_ms: obj.get("saved_at_ms").and_then(Value::as_u64).unwrap_or(0),
            origin: s("origin"),
            token: s("token"),
            cookies: s("cookies"),
            authorization: s("authorization"),
            tenant: s("tenant"),
            account: s("account"),
            password: s("password"),
            storage,
        })
    }

    fn has_credential(&self) -> bool {
        !self.token.is_empty() || !self.cookies.is_empty() || !self.authorization.is_empty()
    }
}

fn save_session_at(dir: &Path, session: &StoredSession) -> R<()> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建会话保存目录：{e}"))?;
    let mut plain =
        serde_json::to_vec(&session.to_value()).map_err(|_| "无法编码会话".to_string())?;
    if plain.len() > 64 * 1024 {
        plain.fill(0);
        return Err("会话内容过大".into());
    }
    let sealed = dpapi::protect(&plain);
    plain.fill(0);
    let sealed = sealed.map_err(|_| "无法加密会话".to_string())?;
    let path = session_path(dir);
    let tmp = dir.join(format!("{SESSION_FILE}.{}.tmp", std::process::id()));
    fs::write(&tmp, &sealed).map_err(|_| "无法写入会话".to_string())?;
    if fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&path);
        if let Err(e) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("无法保存会话：{e}"));
        }
    }
    restrict_file_to_current_user(&path);
    Ok(())
}

fn load_session_at(dir: &Path) -> R<Option<StoredSession>> {
    let path = session_path(dir);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法读取会话：{e}")),
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_SESSION_FILE {
        return Err("会话文件格式无效".into());
    }
    let sealed = fs::read(&path).map_err(|e| format!("无法读取会话：{e}"))?;
    let mut plain = dpapi::unprotect(&sealed).map_err(|_| "无法解密会话".to_string())?;
    let parsed = serde_json::from_slice::<Value>(&plain)
        .ok()
        .and_then(|v| StoredSession::from_value(&v));
    plain.fill(0);
    let session = parsed.ok_or_else(|| "会话数据格式无效".to_string())?;
    if session.origin.is_empty() {
        return Err("会话数据格式无效".into());
    }
    Ok(Some(session))
}

fn clear_session_at(dir: &Path) -> R<()> {
    let path = session_path(dir);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("无法清除会话：{e}")),
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("connector-session.dpapi.") && name.ends_with(".tmp") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

fn mask_account(account: &str) -> String {
    let chars: Vec<char> = account.chars().collect();
    if chars.len() <= 2 {
        return "***".into();
    }
    let head: String = chars.iter().take(2).collect();
    format!("{head}***")
}

fn session_status_at(dir: &Path) -> Value {
    match load_session_at(dir) {
        Ok(Some(s)) => {
            let mut obj = Map::new();
            obj.insert("has_session".into(), json!(true));
            obj.insert(
                "token_configured".into(),
                json!(!s.token.is_empty() || !s.authorization.is_empty()),
            );
            obj.insert("saved_at_ms".into(), json!(s.saved_at_ms));
            if !s.account.is_empty() {
                obj.insert("account_hint".into(), json!(mask_account(&s.account)));
            }
            Value::Object(obj)
        }
        _ => json!({
            "has_session": false,
            "token_configured": false,
            "saved_at_ms": 0,
        }),
    }
}

// ---------------------------------------------------------------------------
// URL / 捕获内容校验与提取
// ---------------------------------------------------------------------------

fn normalize_login_url(raw: &str) -> R<(tauri::Url, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("请填写有效的 http/https 平台网址".into());
    }
    let url = tauri::Url::parse(trimmed).map_err(|_| "平台网址格式无效".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("只支持 http/https 平台网址".into());
    }
    if url.host_str().is_none_or(|host| host.is_empty()) {
        return Err("平台网址缺少主机名".into());
    }
    let origin = origin_of(&url);
    Ok((url, origin))
}

fn origin_of(url: &tauri::Url) -> String {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    match url.port() {
        Some(port) => format!("{}://{}:{}", url.scheme(), host, port),
        None => format!("{}://{}", url.scheme(), host),
    }
}

/// 去掉控制字符并按字符数/字节数双重截断。
fn clean_clip(raw: &str, max_bytes: usize, max_chars: usize) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for c in raw.chars() {
        if c.is_control() {
            continue;
        }
        if chars >= max_chars || out.len() + c.len_utf8() > max_bytes {
            break;
        }
        out.push(c);
        chars += 1;
    }
    out
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn cookie_value(cookies: &str, name: &str) -> Option<String> {
    for part in cookies.split(';') {
        let part = part.trim();
        if let Some((key, value)) = part.split_once('=')
            && key.trim().eq_ignore_ascii_case(name)
        {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(percent_decode(value));
            }
        }
    }
    None
}

fn looks_like_jwt(raw: &str) -> bool {
    let v = raw.trim();
    v.len() >= 20
        && v.len() <= 8192
        && v.split('.').count() == 3
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '=' | '+' | '/'))
}

fn bearer_token(header: &str) -> String {
    let trimmed = header.trim();
    let value = match trimmed.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("bearer ") => trimmed[7..].trim(),
        _ => trimmed,
    };
    if looks_like_jwt(value) {
        value.to_string()
    } else {
        String::new()
    }
}

fn key_looks_relevant(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    ["token", "jwt", "auth", "tenant", "session"]
        .iter()
        .any(|needle| k.contains(needle))
}

/// 只接受白名单键名、限制条数与总长度；页面提供的其他键一律丢弃。
fn storage_entries(payload: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(map) = payload.get("storage").and_then(Value::as_object) else {
        return out;
    };
    let mut total = 0usize;
    for (key, value) in map {
        if out.len() >= 24 {
            break;
        }
        let key = clean_clip(key, 80, 80);
        if key.is_empty() || !key_looks_relevant(&key) {
            continue;
        }
        let Some(raw) = value.as_str() else {
            continue;
        };
        let value = clean_clip(raw, 8192, 8192);
        if value.is_empty() {
            continue;
        }
        if total + key.len() + value.len() > 16 * 1024 {
            break;
        }
        total += key.len() + value.len();
        out.push((key, value));
    }
    out
}

fn pick_storage_token(entries: &[(String, String)]) -> String {
    for (key, value) in entries {
        let key = key.to_ascii_lowercase();
        let strong = key == "token"
            || key == "cr_jwttoken"
            || key.contains("jwttoken")
            || key == "access_token"
            || key == "id_token"
            || key == "jwt";
        if strong && value.len() >= 8 {
            return value.clone();
        }
    }
    for (key, value) in entries {
        let key = key.to_ascii_lowercase();
        if (key.contains("token") || key.contains("jwt")) && value.len() >= 8 {
            return value.clone();
        }
    }
    String::new()
}

fn pick_storage_authorization(entries: &[(String, String)]) -> String {
    for (key, value) in entries {
        let key = key.to_ascii_lowercase();
        if (key.contains("authorization") || key == "auth_header") && !value.is_empty() {
            return value.clone();
        }
    }
    String::new()
}

fn pick_storage_tenant(entries: &[(String, String)]) -> String {
    for (key, value) in entries {
        let key = key.to_ascii_lowercase();
        if key.contains("tenant") && !value.is_empty() {
            return clean_clip(value, 256, 256);
        }
    }
    String::new()
}

/// 保存一次候选捕获。返回 `Ok(true)` 表示会话已写入。
/// 任何失败信息都不包含 payload 内容。
fn capture_payload_at(dir: &Path, payload: &Value, account_hint: Option<(&str, &str)>) -> R<bool> {
    let obj = payload
        .as_object()
        .ok_or_else(|| "捕获内容格式无效".to_string())?;
    let raw_url = obj
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| "捕获内容缺少页面网址".to_string())?;
    let (_url, origin) = normalize_login_url(raw_url)?;

    let mut existing = match load_session_at(dir) {
        Ok(Some(session)) => session,
        Ok(None) => StoredSession::default(),
        Err(_) => StoredSession::default(),
    };
    if existing.origin != origin {
        existing = StoredSession {
            origin: origin.clone(),
            ..StoredSession::default()
        };
    }

    let cookies = clean_clip(
        obj.get("cookies").and_then(Value::as_str).unwrap_or(""),
        16384,
        16384,
    );
    let auth_in = clean_clip(
        obj.get("authorization")
            .and_then(Value::as_str)
            .unwrap_or(""),
        8192,
        8192,
    );
    let token_in = clean_clip(
        obj.get("token").and_then(Value::as_str).unwrap_or(""),
        8192,
        8192,
    );
    let tenant_in = clean_clip(
        obj.get("tenant").and_then(Value::as_str).unwrap_or(""),
        256,
        256,
    );
    let storage = storage_entries(payload);

    let cookie_token = if cookies.is_empty() {
        String::new()
    } else {
        clean_clip(
            &cookie_value(&cookies, "cr_jwttoken").unwrap_or_default(),
            8192,
            8192,
        )
    };
    let storage_auth = pick_storage_authorization(&storage);
    let authorization = if !auth_in.is_empty() {
        auth_in
    } else {
        storage_auth
    };
    let auth_token = bearer_token(&authorization);
    let storage_token = pick_storage_token(&storage);
    // 优先 cr_jwttoken / 显式 token / Authorization JWT / localStorage token 字段。
    let token = [token_in, cookie_token, auth_token, storage_token]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let tenant = if !tenant_in.is_empty() {
        tenant_in
    } else {
        pick_storage_tenant(&storage)
    };

    if !token.is_empty() {
        existing.token = token;
    }
    if !cookies.is_empty() {
        existing.cookies = cookies;
    }
    if !authorization.is_empty() {
        existing.authorization = authorization;
    }
    if !tenant.is_empty() {
        existing.tenant = tenant;
    }
    if !storage.is_empty() {
        let mut map = Map::new();
        for (key, value) in storage {
            map.insert(key, Value::String(value));
        }
        existing.storage = map;
    }
    if let Some((hint_origin, account)) = account_hint
        && hint_origin == origin
    {
        let account = clean_clip(account, 256, 256);
        if !account.is_empty() {
            existing.account = account;
        }
    }
    if !existing.has_credential() {
        return Ok(false);
    }
    existing.saved_at_ms = now_ms();
    save_session_at(dir, &existing)?;
    Ok(true)
}

fn pending_account_for(origin: &str) -> Option<(String, String)> {
    match PENDING_ACCOUNT.lock() {
        Ok(guard) => guard
            .as_ref()
            .filter(|(saved_origin, _)| saved_origin == origin)
            .cloned(),
        Err(_) => None,
    }
}

fn clear_pending_account() {
    if let Ok(mut guard) = PENDING_ACCOUNT.lock() {
        *guard = None;
    }
}

fn capture_and_persist(payload: &Value) -> R<bool> {
    let dir = connector_dir()?;
    let origin = payload
        .get("url")
        .and_then(Value::as_str)
        .and_then(|raw| normalize_login_url(raw).ok())
        .map(|(_, origin)| origin);
    let pending = origin.as_deref().and_then(pending_account_for);
    let hint = pending
        .as_ref()
        .map(|(saved_origin, account)| (saved_origin.as_str(), account.as_str()));
    let saved = capture_payload_at(&dir, payload, hint)?;
    if saved && pending.is_some() {
        clear_pending_account();
    }
    Ok(saved)
}

fn is_capture_beacon(url: &tauri::Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some(BEACON_HOST)
        && url.port() == Some(BEACON_PORT)
        && url.path() == BEACON_PATH
}

fn parse_capture_beacon(url: &tauri::Url) -> Option<Value> {
    if !is_capture_beacon(url) {
        return None;
    }
    let raw = url
        .query_pairs()
        .find(|(key, _)| key == "d")
        .map(|(_, value)| value.into_owned())?;
    if raw.is_empty() || raw.len() > MAX_BEACON_RAW {
        return None;
    }
    serde_json::from_str::<Value>(&raw).ok()
}

/// 登录窗口导航策略：只允许 http/https 与初始 about:blank；拦截回环捕获信标并落盘后取消导航。
///
/// 注入脚本不再主动用 `location.href` 跳转信标（WebView2 上取消导航会让页面空白），
/// 这里保留信标解析只作为纵深防御。
fn handle_navigation(url: &tauri::Url) -> bool {
    if is_capture_beacon(url) {
        if let Some(payload) = parse_capture_beacon(url) {
            let _ = capture_and_persist(&payload);
        }
        return false;
    }
    matches!(url.scheme(), "http" | "https" | "about")
}

// ---------------------------------------------------------------------------
// 本机回环捕获接收端（不依赖远程页面 IPC 权限，不触发页面导航）
// ---------------------------------------------------------------------------

const SINK_PREFIX: &str = "/__ccb_connector_capture__/";
const SINK_MAX_HEADER: usize = 16 * 1024;
const SINK_RESPONSE: &[u8] = b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, OPTIONS\r\nAccess-Control-Allow-Headers: *\r\nContent-Length: 0\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n";

static CAPTURE_SINK: OnceLock<Option<(u16, String)>> = OnceLock::new();

fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(32);
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u64(now_ms());
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// 首次登录时启动 127.0.0.1 随机端口 + 随机路径令牌的接收线程，返回注入脚本用的投递地址。
fn capture_sink_endpoint() -> Option<String> {
    CAPTURE_SINK
        .get_or_init(|| start_capture_sink().ok())
        .as_ref()
        .map(|(port, token)| format!("http://127.0.0.1:{port}{SINK_PREFIX}{token}"))
}

fn start_capture_sink() -> std::io::Result<(u16, String)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let token = random_token();
    let worker_token = token.clone();
    thread::Builder::new()
        .name("ccb-connector-sink".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                let _ = handle_sink_connection(&mut stream, &worker_token);
            }
        })?;
    Ok((port, token))
}

fn header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|w| w == b"\r\n\r\n")
}

fn header_content_length(head: &str) -> Option<usize> {
    head.split("\r\n").skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| v.trim().parse::<usize>().ok())
            .flatten()
    })
}

/// 读取一个完整的捕获请求（POST 带 Content-Length；或 OPTIONS 预检）。
fn read_sink_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > SINK_MAX_HEADER + MAX_BEACON_RAW {
            return None;
        }
        let Some(pos) = header_end(&buf) else {
            if buf.len() > SINK_MAX_HEADER {
                return None;
            }
            continue;
        };
        if pos > SINK_MAX_HEADER {
            return None;
        }
        let head = std::str::from_utf8(&buf[..pos]).ok()?;
        if head.starts_with("OPTIONS ") {
            return Some(buf[..pos + 4].to_vec());
        }
        let len = header_content_length(head).unwrap_or(0);
        if len == 0 || len > MAX_BEACON_RAW {
            return Some(buf[..pos + 4].to_vec());
        }
        if buf.len() >= pos + 4 + len {
            return Some(buf[..pos + 4 + len].to_vec());
        }
    }
}

/// 校验路径令牌与请求体，返回候选捕获 JSON；格式不符一律丢弃。
fn parse_sink_request(raw: &[u8], token: &str) -> Option<Value> {
    if raw.len() > SINK_MAX_HEADER + MAX_BEACON_RAW {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let request_line = head.split("\r\n").next()?;
    let mut parts = request_line.split_whitespace();
    if parts.next()? != "POST" {
        return None;
    }
    let path = parts.next()?;
    if path != format!("{SINK_PREFIX}{token}") {
        return None;
    }
    let len = header_content_length(head)?;
    if len == 0 || len > MAX_BEACON_RAW {
        return None;
    }
    let bytes = body.as_bytes();
    if bytes.len() < len {
        return None;
    }
    serde_json::from_slice::<Value>(&bytes[..len]).ok()
}

fn handle_sink_connection(stream: &mut TcpStream, token: &str) -> std::io::Result<()> {
    let Some(raw) = read_sink_request(stream) else {
        let _ = stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return Ok(());
    };
    if !raw.starts_with(b"OPTIONS ")
        && let Some(payload) = parse_sink_request(&raw, token)
    {
        let _ = capture_and_persist(&payload);
    }
    stream.write_all(SINK_RESPONSE)?;
    let _ = stream.flush();
    Ok(())
}

// ---------------------------------------------------------------------------
// 注入脚本：捕获 + 可选自动填表
// ---------------------------------------------------------------------------

const CAPTURE_SCRIPT: &str = r##"(function () {
  try {
    if (!/^https?:$/.test(location.protocol)) return;
    if (window.__ccbConnectorCaptureHooked) return;
    try { Object.defineProperty(window, '__ccbConnectorCaptureHooked', { value: true }); } catch (e) { window.__ccbConnectorCaptureHooked = true; }
    var MAX_PAYLOAD = 5000;
    var MAX_COOKIES = 3000;
    var MAX_VALUE = 3000;
    var auths = [];
    var tenants = [];
    var lastSent = '';
    var sending = false;
    var SINK_URL = __CCB_SINK_URL__;
    var rawFetch = null;
    try { rawFetch = window.fetch ? window.fetch.bind(window) : null; } catch (e) { rawFetch = null; }
    var TOKEN_KEY = /(token|jwt|authorization|session|tenant)/i;

    function clip(v, n) {
      try {
        v = String(v == null ? '' : v);
        v = v.replace(/[\u0000-\u001f\u007f]/g, '');
        return v.length > n ? v.slice(0, n) : v;
      } catch (e) { return ''; }
    }
    function keep(list, value) {
      try {
        var v = clip(value, 3000);
        if (!v || v.length < 4) return;
        for (var i = 0; i < list.length; i++) { if (list[i] === v) { list.splice(i, 1); break; } }
        list.push(v);
        while (list.length > 4) list.shift();
      } catch (e) {}
    }
    function headerValue(headers, name) {
      try {
        if (!headers) return '';
        var want = String(name || '').toLowerCase();
        if (typeof headers.get === 'function') return String(headers.get(name) || '');
        if (Array.isArray(headers)) {
          for (var i = 0; i < headers.length; i++) {
            if (headers[i] && String(headers[i][0] || '').toLowerCase() === want) return String(headers[i][1] || '');
          }
          return '';
        }
        if (typeof headers === 'object') {
          for (var k in headers) {
            if (Object.prototype.hasOwnProperty.call(headers, k) && String(k).toLowerCase() === want) return String(headers[k] || '');
          }
        }
      } catch (e) {}
      return '';
    }
    function recordHeaders(headers) {
      try {
        var auth = headerValue(headers, 'authorization') || headerValue(headers, 'x-token') || headerValue(headers, 'x-auth-token') || headerValue(headers, 'x-access-token');
        if (auth) keep(auths, auth);
        var tenant = headerValue(headers, 'tenant') || headerValue(headers, 'tenant-id') || headerValue(headers, 'x-tenant') || headerValue(headers, 'x-tenant-id');
        if (tenant) keep(tenants, tenant);
      } catch (e) {}
    }
    try {
      var origFetch = window.fetch;
      if (typeof origFetch === 'function') {
        window.fetch = function (input, init) {
          try {
            var h = init && init.headers;
            if (!h && input && typeof input === 'object' && input.headers) h = input.headers;
            recordHeaders(h);
          } catch (e) {}
          return origFetch.apply(this, arguments);
        };
      }
    } catch (e) {}
    try {
      var XHR = window.XMLHttpRequest;
      if (XHR && XHR.prototype) {
        var origSet = XHR.prototype.setRequestHeader;
        if (typeof origSet === 'function') {
          XHR.prototype.setRequestHeader = function (k, v) {
            try {
              var name = String(k || '').toLowerCase();
              if (name === 'authorization' || name.indexOf('token') >= 0) keep(auths, v);
              if (name.indexOf('tenant') >= 0) keep(tenants, v);
            } catch (e) {}
            return origSet.apply(this, arguments);
          };
        }
      }
    } catch (e) {}
    function cookieOf(cookie, name) {
      try {
        var parts = String(cookie || '').split(';');
        for (var i = 0; i < parts.length; i++) {
          var part = parts[i].replace(/^\s+|\s+$/g, '');
          if (part.indexOf(name + '=') === 0) {
            var raw = part.slice(name.length + 1);
            try { return decodeURIComponent(raw); } catch (e) { return raw; }
          }
        }
      } catch (e) {}
      return '';
    }
    function readStorage(store, out) {
      try {
        if (!store) return;
        var count = 0;
        for (var i = 0; i < store.length && count < 16; i++) {
          var k = store.key(i);
          if (!k || !TOKEN_KEY.test(k)) continue;
          var v = store.getItem(k);
          if (typeof v !== 'string' || !v || v.length > 12000) continue;
          out.push([clip(k, 80), clip(v, MAX_VALUE)]);
          count++;
        }
      } catch (e) {}
    }
    function collect() {
      var cookie = '';
      try { cookie = clip(document.cookie || '', MAX_COOKIES); } catch (e) {}
      var storage = [];
      try { readStorage(window.localStorage, storage); } catch (e) {}
      try { readStorage(window.sessionStorage, storage); } catch (e) {}
      var token = cookieOf(cookie, 'cr_jwttoken');
      if (!token) {
        for (var i = storage.length - 1; i >= 0; i--) {
          var k = String(storage[i][0] || '').toLowerCase();
          if (k === 'token' || k.indexOf('jwttoken') >= 0 || k.indexOf('access_token') >= 0 || k.indexOf('jwt') >= 0) {
            var cand = storage[i][1];
            if (cand && String(cand).length >= 12) { token = cand; break; }
          }
        }
      }
      var payload = {
        url: clip(location.href, 1800),
        cookies: cookie,
        token: clip(token, 3000),
        authorization: clip(auths.length ? auths[auths.length - 1] : '', 3000),
        tenant: clip(tenants.length ? tenants[tenants.length - 1] : '', 200),
        storage: {}
      };
      var total = 0;
      for (var j = 0; j < storage.length && j < 16; j++) {
        var key = clip(storage[j][0], 80);
        var val = clip(storage[j][1], MAX_VALUE);
        if (!key || !val) continue;
        if (total + key.length + val.length > 2000) break;
        if (/tenant/i.test(key) && !payload.tenant) payload.tenant = clip(val, 200);
        payload.storage[key] = val;
        total += key.length + val.length;
      }
      return payload;
    }
    function postSink(text) {
      try {
        if (typeof SINK_URL === 'string' && SINK_URL && typeof rawFetch === 'function') {
          var pending = rawFetch(SINK_URL, {
            method: 'POST',
            mode: 'no-cors',
            headers: { 'Content-Type': 'text/plain;charset=UTF-8' },
            body: text,
            keepalive: true
          });
          if (pending && typeof pending.then === 'function') {
            pending.then(function () { sending = false; }, function () { sending = false; });
          } else {
            setTimeout(function () { sending = false; }, 800);
          }
          return;
        }
      } catch (e) {}
      setTimeout(function () { sending = false; }, 800);
    }
    function send(force) {
      try {
        if (sending) return;
        var payload = collect();
        var text = '';
        try { text = JSON.stringify(payload); } catch (e) { return; }
        if (!text || text.length > MAX_PAYLOAD) return;
        if (!force && text === lastSent) return;
        lastSent = text;
        sending = true;
        // 优先走 Tauri IPC（平台登录窗口已在 capability 中声明 remote urls）；
        // 若远端页面 IPC 被 ACL 拒绝则回退到本机回环 HTTP 接收端，全程不导航页面。
        try {
          var internals = window.__TAURI_INTERNALS__;
          if (internals && typeof internals.invoke === 'function') {
            var pending = internals.invoke('connector_capture', { payload: payload });
            if (pending && typeof pending.then === 'function') {
              pending.then(function () { sending = false; }, function () { postSink(text); });
              return;
            }
          }
        } catch (e) {}
        postSink(text);
      } catch (e) { sending = false; }
    }
    setTimeout(function () { send(true); }, 500);
    setInterval(function () { send(false); }, 2000);
    try {
      window.addEventListener('load', function () { setTimeout(function () { send(true); }, 900); }, { once: true });
    } catch (e) {}
  } catch (e) {}
})();"##;

const AUTOFILL_TEMPLATE: &str = r##"(function () {
  try {
    if (!/^https?:$/.test(location.protocol)) return;
    if (window.__ccbConnectorAutofillDone) return;
    var userValue = __CCB_USER_LITERAL__;
    var passValue = __CCB_PASS_LITERAL__;
    var tries = 0;
    function fill(el, value) {
      try {
        var proto = el.tagName === 'TEXTAREA' ? window.HTMLTextAreaElement.prototype : window.HTMLInputElement.prototype;
        var desc = Object.getOwnPropertyDescriptor(proto, 'value');
        if (desc && desc.set) desc.set.call(el, value); else el.value = value;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
      } catch (e) {}
    }
    function visible(el) {
      try { return !!(el && el.offsetParent !== null && !el.disabled && !el.readOnly); } catch (e) { return false; }
    }
    function findFields() {
      var inputs;
      try { inputs = Array.prototype.slice.call(document.querySelectorAll('input')); } catch (e) { return null; }
      var pwd = null;
      for (var i = 0; i < inputs.length; i++) {
        if (visible(inputs[i]) && String(inputs[i].type || '').toLowerCase() === 'password') { pwd = inputs[i]; break; }
      }
      if (!pwd) return null;
      var scope = pwd.form || document;
      var list;
      try { list = Array.prototype.slice.call(scope.querySelectorAll('input')); } catch (e) { list = inputs; }
      var user = null;
      var hint = /user|account|login|email|phone|mobile|mail|账号|用户|手机|邮箱|工号/i;
      for (var j = 0; j < list.length; j++) {
        var item = list[j];
        if (item === pwd || !visible(item)) continue;
        var type = String(item.type || 'text').toLowerCase();
        if (['text', 'email', 'tel', 'number', 'search'].indexOf(type) < 0) continue;
        var words = [item.name, item.id, item.placeholder, item.getAttribute('autocomplete'), item.className].join(' ');
        if (hint.test(words)) { user = item; break; }
        if (!user) user = item;
      }
      return { user: user, pwd: pwd, form: pwd.form || null };
    }
    function submit(found) {
      try {
        var scope = found.form || document;
        var nodes = Array.prototype.slice.call(scope.querySelectorAll('button, input[type=submit], input[type=button]'));
        var btn = null;
        var re = /登录|登陆|立即登录|sign\s*in|log\s*in|submit/i;
        for (var i = 0; i < nodes.length; i++) {
          var text = String(nodes[i].textContent || nodes[i].value || '');
          if (re.test(text) && !nodes[i].disabled) { btn = nodes[i]; break; }
        }
        if (btn && typeof btn.click === 'function') { btn.click(); return; }
        if (found.form && typeof found.form.requestSubmit === 'function') { found.form.requestSubmit(); return; }
        if (found.form && typeof found.form.submit === 'function') { found.form.submit(); }
      } catch (e) {}
    }
    var timer = setInterval(function () {
      try {
        tries++;
        if (tries > 60) { clearInterval(timer); userValue = ''; passValue = ''; return; }
        var found = findFields();
        if (!found) return;
        if (found.user && !found.user.value) fill(found.user, userValue);
        if (!found.pwd.value) fill(found.pwd, passValue);
        clearInterval(timer);
        userValue = '';
        passValue = '';
        try { window.__ccbConnectorAutofillDone = true; } catch (e) {}
        setTimeout(function () { submit(found); }, 300);
      } catch (e) {}
    }, 250);
  } catch (e) {}
})();"##;

fn js_literal(value: &str) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// 注入脚本：把接收端地址以 JSON 字面量写入，避免脚本被外部输入拼接。
fn capture_script(sink_url: Option<&str>) -> String {
    let literal = js_literal(sink_url.unwrap_or(""));
    CAPTURE_SCRIPT.replace("__CCB_SINK_URL__", &literal)
}

fn autofill_script(username: &str, password: &str) -> String {
    let (head, rest) = AUTOFILL_TEMPLATE
        .split_once("__CCB_USER_LITERAL__")
        .unwrap_or((AUTOFILL_TEMPLATE, ""));
    let (middle, tail) = rest
        .split_once("__CCB_PASS_LITERAL__")
        .unwrap_or((rest, ""));
    format!(
        "{head}{}{middle}{}{tail}",
        js_literal(username),
        js_literal(password)
    )
}

// ---------------------------------------------------------------------------
// 登录窗口与 cookie 轮询
// ---------------------------------------------------------------------------

fn spawn_cookie_watch(app: AppHandle, label: String) {
    let _ = thread::Builder::new()
        .name("ccb-connector-cookie".into())
        .spawn(move || {
            let mut last = String::new();
            loop {
                let Some(window) = app.get_webview_window(&label) else {
                    break;
                };
                if let Ok(url) = window.url()
                    && matches!(url.scheme(), "http" | "https")
                    && let Ok(cookies) = window.cookies_for_url(url.clone())
                {
                    let mut parts: Vec<String> = Vec::new();
                    for cookie in cookies.iter() {
                        let name = cookie.name();
                        let lower = name.to_ascii_lowercase();
                        let keep = lower == "cr_jwttoken"
                            || lower.contains("token")
                            || lower.contains("jwt")
                            || lower.contains("session")
                            || lower.contains("tenant");
                        let value = cookie.value();
                        if keep && !value.is_empty() && value.len() <= 8192 {
                            parts.push(format!("{name}={value}"));
                        }
                    }
                    let joined = parts.join("; ");
                    if !joined.is_empty() && joined != last {
                        last = joined.clone();
                        let payload = json!({"url": url.as_str(), "cookies": joined});
                        let _ = capture_and_persist(&payload);
                    }
                }
                thread::sleep(Duration::from_millis(1500));
            }
        });
}

fn login_window_label(fixed_available: bool, now: u64) -> String {
    if fixed_available {
        LOGIN_LABEL.to_string()
    } else {
        format!("platform-login-{now}")
    }
}

/// 等待已请求关闭的登录窗口真正销毁，避免用同一个 label 重建时被 Tauri 拒绝。
fn wait_window_closed(app: &AppHandle, label: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if app.get_webview_window(label).is_none() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn open_login_window(app: &AppHandle, raw_url: &str, autofill: Option<(&str, &str)>) -> R<()> {
    let (url, origin) = normalize_login_url(raw_url)?;
    // 普通登录：已有固定窗口时直接复用（导航 + 显示 + 聚焦），避免重复创建与空白窗口。
    if autofill.is_none()
        && let Some(window) = app.get_webview_window(LOGIN_LABEL)
    {
        window
            .navigate(url)
            .map_err(|e| format!("无法在登录窗口打开网址：{e}"))?;
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return Ok(());
    }
    let fixed_available = if let Some(window) = app.get_webview_window(LOGIN_LABEL) {
        let _ = window.close();
        wait_window_closed(app, LOGIN_LABEL, Duration::from_millis(1500))
    } else {
        true
    };
    let label = login_window_label(fixed_available, now_ms());
    // 启动页脚本前先同步快照同源登录 Cookie；页面加载前写入 document.cookie，避免首屏被路由守卫判成未登录。
    let preloaded_cookie_header = connector_dir()
        .ok()
        .and_then(|dir| load_session_at(&dir).ok().flatten())
        .filter(|sess| sess.origin.eq_ignore_ascii_case(&origin))
        .map(|sess| sess.cookies)
        .unwrap_or_default();
    let cookie_init_js = if preloaded_cookie_header.is_empty() {
        String::new()
    } else {
        format!(r#"
(function(){{
  try {{
    var h = {header:?};
    h.split(';').forEach(function(part){{
      part = part.trim();
      if (!part || part.indexOf('=') < 1) return;
      document.cookie = part + '; path=/; SameSite=Lax' + (location.protocol === 'https:' ? '; Secure' : '');
    }});
  }} catch (e) {{}}
}})();
"#, header = preloaded_cookie_header)
    };
    let sink = capture_sink_endpoint();
    let mut script = capture_script(sink.as_deref());
    // 平台“进入比赛”等按钮可能在 WebView 中请求新窗口；独立登录窗未注册新窗口处理器会无响应，
    // 统一改为当前窗口跳转，避免点击后停在赛事介绍页。
    script.push_str(r#"
(function(){
  try {
    window.open = function(u){
      try {
        if (u) {
          var abs = new URL(String(u), location.href).href;
          if (/^https?:/i.test(abs)) { location.href = abs; }
        }
      } catch (e) {}
      return null;
    };
    document.addEventListener('click', function(e){
      try {
        var el = e.target;
        while (el && el !== document) {
          if (el.tagName === 'A' && el.href && (el.target === '_blank' || el.getAttribute('target') === '_blank')) {
            e.preventDefault();
            location.href = el.href;
            return;
          }
          el = el.parentElement;
        }
      } catch (err) {}
    }, true);
  } catch (e) {}
})();
"#);
    if !cookie_init_js.is_empty() {
        script.push('\n');
        script.push_str(&cookie_init_js);
    }
    if let Some((username, password)) = autofill {
        script.push('\n');
        script.push_str(&autofill_script(username, password));
    }
    let window = WebviewWindowBuilder::new(app, label.clone(), WebviewUrl::External(url.clone()))
        .title(WINDOW_TITLE)
        .inner_size(1120.0, 780.0)
        .min_inner_size(900.0, 600.0)
        .resizable(true)
        .visible(true)
        .focused(true)
        .center()
        .initialization_script(script)
        .on_navigation(handle_navigation)
        .build()
        .map_err(|e| format!("无法打开平台登录窗口：{e}"))?;
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    // 本机已保存同源登录会话时，直接注入独立 WebView 的 Cookie 并重载，避免“题目能同步但内嵌窗口仍停在登录页”。
    let w_cookie = window.clone();
    let u_cookie = url.clone();
    let o_cookie = origin.clone();
    let _ = thread::Builder::new()
        .name("ccb-connector-inject".into())
        .spawn(move || {
            let _ = o_cookie;
            if preloaded_cookie_header.is_empty() {
                return;
            }
            let host = u_cookie.host_str().unwrap_or("").to_string();
            if host.is_empty() {
                return;
            }
            let mut injected = 0usize;
            for part in preloaded_cookie_header.split(';') {
                let Some((k, v)) = part.trim().split_once('=') else { continue; };
                let (k, v) = (k.trim(), v.trim());
                if k.is_empty() || v.is_empty() {
                    continue;
                }
                let cookie = tauri::webview::Cookie::build((k.to_string(), v.to_string()))
                    .domain(host.clone())
                    .path("/")
                    .secure(u_cookie.scheme() == "https")
                    .build();
                if w_cookie.set_cookie(cookie).is_ok() {
                    injected += 1;
                }
            }
            if injected > 0 {
                thread::sleep(Duration::from_millis(120));
                let _ = w_cookie.navigate(u_cookie);
            }
        });
    spawn_cookie_watch(app.clone(), label);
    Ok(())
}

// ---------------------------------------------------------------------------
// Tauri 命令
// ---------------------------------------------------------------------------

/// 用独立窗口打开官方平台登录页（仅 http/https）。
#[tauri::command]
pub async fn connector_login_open(app: AppHandle, url: String) -> R<()> {
    open_login_window(&app, &url, None)
}

/// 可选自动填表登录：账号密码只注入当前登录窗口内存，不落盘、不进日志/错误。
#[tauri::command]
pub async fn connector_password_login(
    app: AppHandle,
    url: String,
    username: String,
    password: String,
) -> R<Value> {
    let (_parsed, origin) = normalize_login_url(&url)?;
    let account = clean_clip(username.trim(), 256, 256);
    if account.is_empty() {
        return Err("请输入平台账号".into());
    }
    if password.is_empty() || password.len() > 1024 {
        return Err("请输入有效的平台密码".into());
    }
    match PENDING_ACCOUNT.lock() {
        Ok(mut guard) => *guard = Some((origin, account.clone())),
        Err(_) => return Err("自动登录状态异常".into()),
    }
    if let Err(e) = open_login_window(&app, &url, Some((&account, &password))) {
        clear_pending_account();
        return Err(e);
    }
    Ok(json!({
        "opened": true,
        "mode": "autofill",
        "message": "已打开平台登录窗口并尝试自动填入账号；如遇验证码、扫码或两步验证，请在该窗口内完成",
    }))
}

/// 返回会话状态，绝不返回 token/cookie/密码明文。
#[tauri::command]
pub fn connector_session_status() -> R<Value> {
    let dir = connector_dir()?;
    Ok(session_status_at(&dir))
}

/// 清除已保存的会话与可选账号密码。
#[tauri::command]
pub fn connector_session_clear() -> R<()> {
    clear_pending_account();
    let dir = connector_dir()?;
    clear_session_at(&dir)
}

/// 内部命令：供注入脚本/捕获线程回传候选 token/cookie。仅接受 http/https 页面。
#[tauri::command]
pub fn connector_capture(payload: Value) -> R<()> {
    capture_and_persist(&payload).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ccb-connector-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dpapi_session_roundtrip_status_and_clear() {
        let dir = temp_dir("roundtrip");
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJhbGljZSJ9.signaturevalue";
        let payload = json!({
            "url": "https://ctf.example.test/login",
            "cookies": "cr_jwttoken=header.payload.sig; theme=dark",
            "authorization": format!("Bearer {jwt}"),
            "tenant": "tenant-7",
            "storage": {
                "access_token": "storage.jwt.value",
                "tenant_id": "tenant-9",
                "unrelated": "ignore-me"
            }
        });
        assert!(
            capture_payload_at(
                &dir,
                &payload,
                Some(("https://ctf.example.test", "alice@example.test"))
            )
            .unwrap()
        );
        let path = session_path(&dir);
        assert!(path.is_file());
        let raw = fs::read(&path).unwrap();
        let raw_text = String::from_utf8_lossy(&raw);
        assert!(!raw_text.contains("cr_jwttoken"));
        assert!(!raw_text.contains("alice@example.test"));
        assert!(!raw_text.contains("eyJhbGciOi"));
        assert!(!raw_text.contains("tenant-7"));

        let saved = load_session_at(&dir).unwrap().unwrap();
        assert_eq!(saved.origin, "https://ctf.example.test");
        assert_eq!(saved.token, "header.payload.sig");
        assert!(saved.cookies.contains("cr_jwttoken=header.payload.sig"));
        assert!(saved.authorization.starts_with("Bearer "));
        assert_eq!(saved.tenant, "tenant-7");
        assert_eq!(saved.account, "alice@example.test");
        assert_eq!(
            saved.storage.get("access_token").and_then(Value::as_str),
            Some("storage.jwt.value")
        );
        assert!(!saved.storage.contains_key("unrelated"));

        let status = session_status_at(&dir);
        assert_eq!(status["has_session"], true);
        assert_eq!(status["token_configured"], true);
        assert!(status["saved_at_ms"].as_u64().unwrap() > 0);
        assert_eq!(status["account_hint"], "al***");
        let status_text = status.to_string();
        assert!(!status_text.contains("header.payload.sig"));
        assert!(!status_text.contains("eyJhbGciOi"));
        assert!(!status_text.contains("alice@example.test"));

        clear_session_at(&dir).unwrap();
        assert!(!path.exists());
        let status = session_status_at(&dir);
        assert_eq!(status["has_session"], false);
        assert_eq!(status["token_configured"], false);
        assert_eq!(status["saved_at_ms"], 0);
        assert!(status.get("account_hint").is_none());
        clear_session_at(&dir).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_validation_priority_and_limits() {
        let dir = temp_dir("rules");
        for bad in [
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "ftp://example.test/a",
            "",
            "not a url",
        ] {
            let err = capture_payload_at(
                &dir,
                &json!({"url": bad, "token": "secret-token-value"}),
                None,
            )
            .unwrap_err();
            assert!(!err.contains("secret-token-value"), "{err}");
            assert!(!session_path(&dir).exists());
        }
        assert!(capture_payload_at(&dir, &json!({"token": "secret-token-value"}), None).is_err());
        assert!(!capture_payload_at(&dir, &json!({"url": "https://site.test/"}), None).unwrap());
        assert!(!session_path(&dir).exists());

        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJib2IifQ.c2lnbmF0dXJl";
        assert!(
            capture_payload_at(
                &dir,
                &json!({"url": "https://site.test/login", "authorization": format!("Bearer {jwt}")}),
                None
            )
            .unwrap()
        );
        let saved = load_session_at(&dir).unwrap().unwrap();
        assert_eq!(saved.token, jwt);
        assert_eq!(saved.authorization, format!("Bearer {jwt}"));

        let huge = "x".repeat(20000);
        assert!(
            capture_payload_at(
                &dir,
                &json!({
                    "url": "https://site.test/login",
                    "storage": {"token": huge, "unrelated": "drop", "tenant_id": "t-1"}
                }),
                None
            )
            .unwrap()
        );
        let saved = load_session_at(&dir).unwrap().unwrap();
        assert_eq!(saved.token.len(), 8192);
        assert!(!saved.storage.contains_key("unrelated"));
        assert_eq!(saved.tenant, "t-1");

        assert!(
            capture_payload_at(
                &dir,
                &json!({"url": "https://other.test/login", "token": "other-token-123"}),
                Some(("https://other.test", "bob"))
            )
            .unwrap()
        );
        let saved = load_session_at(&dir).unwrap().unwrap();
        assert_eq!(saved.origin, "https://other.test");
        assert_eq!(saved.token, "other-token-123");
        assert!(saved.cookies.is_empty());
        assert!(saved.authorization.is_empty());
        assert_eq!(saved.account, "bob");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_resolution_url_beacon_and_autofill_rules() {
        assert_eq!(
            connector_dir_from(
                Some(OsStr::new(r"D:\ccb-session-dir")),
                Some(OsStr::new(r"C:\Users\x\AppData\Local"))
            ),
            Some(PathBuf::from(r"D:\ccb-session-dir"))
        );
        assert_eq!(
            connector_dir_from(None, Some(OsStr::new(r"C:\Users\x\AppData\Local"))),
            Some(PathBuf::from(r"C:\Users\x\AppData\Local").join("CCB-ZC"))
        );
        assert_eq!(connector_dir_from(Some(OsStr::new("")), None), None);
        assert_eq!(connector_dir_from(None, None), None);

        assert!(normalize_login_url(" https://Example.COM:8443/login?x=1 ").is_ok());
        let (_, origin) = normalize_login_url("https://Example.COM:8443/login").unwrap();
        assert_eq!(origin, "https://example.com:8443");
        let (_, origin) = normalize_login_url("https://Example.COM/login").unwrap();
        assert_eq!(origin, "https://example.com");
        for bad in [
            "",
            "   ",
            "file:///C:/a",
            "javascript:alert(1)",
            "data:text/html,x",
            "ftp://host/a",
            "https://",
        ] {
            assert!(normalize_login_url(bad).is_err(), "{bad}");
        }

        let beacon = tauri::Url::parse(
            "http://127.0.0.1:9/__ccb_connector_capture__?d=%7B%22url%22%3A%22https%3A%2F%2Fsite.test%2F%22%7D",
        )
        .unwrap();
        assert!(is_capture_beacon(&beacon));
        let parsed = parse_capture_beacon(&beacon).unwrap();
        assert_eq!(parsed["url"], "https://site.test/");
        assert!(
            handle_navigation(&tauri::Url::parse("https://site.test/login").unwrap()),
            "普通 https 导航必须放行"
        );
        assert!(
            handle_navigation(&tauri::Url::parse("http://site.test/login").unwrap()),
            "普通 http 导航必须放行"
        );
        assert!(!handle_navigation(
            &tauri::Url::parse("file:///C:/Windows/win.ini").unwrap()
        ));
        assert!(!handle_navigation(
            &tauri::Url::parse("javascript:alert(1)").unwrap()
        ));
        // 无效信标只取消导航，不落盘到真实目录。
        let bad_beacon =
            tauri::Url::parse("http://127.0.0.1:9/__ccb_connector_capture__?d=not-json").unwrap();
        assert!(parse_capture_beacon(&bad_beacon).is_none());
        assert!(!handle_navigation(&bad_beacon));
        // 非本机信标按普通 http 处理，不当作捕获。
        let other =
            tauri::Url::parse("http://127.0.0.1:8/__ccb_connector_capture__?d=%7B%7D").unwrap();
        assert!(!is_capture_beacon(&other));

        assert_eq!(mask_account("ab"), "***");
        assert_eq!(mask_account("alice@example.test"), "al***");
        assert_eq!(mask_account("张三丰"), "张三***");

        let script = autofill_script("alice\"x", "p\"w\\x\n");
        let expected_user = format!("var userValue = {};", js_literal("alice\"x"));
        let expected_pass = format!("var passValue = {};", js_literal("p\"w\\x\n"));
        assert!(script.contains(&expected_user));
        assert!(script.contains(&expected_pass));
        assert!(!script.contains("__CCB_USER_LITERAL__"));
        assert!(!script.contains("__CCB_PASS_LITERAL__"));
    }

    #[test]
    fn remote_url_pattern_covers_port_urls_for_capability() {
        let plain: tauri::utils::acl::RemoteUrlPattern = "http://*".parse().unwrap();
        let any_port: tauri::utils::acl::RemoteUrlPattern = "http://*:*".parse().unwrap();
        let https_any_port: tauri::utils::acl::RemoteUrlPattern = "https://*:*".parse().unwrap();
        let local: tauri::Url = "http://127.0.0.1:8099/".parse().unwrap();
        assert!(
            !plain.test(&local),
            "http://* 不覆盖非默认端口（曾导致 capability 不匹配）"
        );
        assert!(any_port.test(&local), "http://*:* 应匹配带端口的登录地址");
        assert!(
            any_port.test(&"http://tauri.app/path".parse().unwrap()),
            "http://*:* 也应匹配默认端口地址"
        );
        assert!(
            https_any_port.test(&"https://ctf.example.com:8443/login".parse().unwrap()),
            "https://*:* 应匹配带端口 https 平台"
        );
        // capability 文件必须同时保留默认端口与任意端口模式，覆盖 http/https 登录页。
        let cap = include_str!("../capabilities/platform-login.json");
        for pat in ["http://*", "http://*:*", "https://*", "https://*:*"] {
            assert!(cap.contains(pat), "capability 缺少远程匹配模式：{pat}");
        }
        assert!(cap.contains("platform-login") && cap.contains("platform-login-*"));
    }

    #[test]
    fn capture_script_never_navigates_page_and_carries_sink_literal() {
        let template = capture_script(None);
        assert!(
            !template.contains("location.href ="),
            "注入脚本不得用 location.href 跳转信标（WebView2 取消导航会白屏）"
        );
        assert!(!template.contains("__ccb_connector_capture__?d="));
        assert!(!template.contains("127.0.0.1:9"));
        assert!(template.contains("__TAURI_INTERNALS__"));
        assert!(template.contains("connector_capture"));
        assert!(template.contains("SINK_URL"));
        assert!(!template.contains("__CCB_SINK_URL__"), "占位符必须替换");
        let with_sink = capture_script(Some(
            "http://127.0.0.1:41234/__ccb_connector_capture__/abc\"def",
        ));
        assert!(with_sink.contains(
            r#"var SINK_URL = "http://127.0.0.1:41234/__ccb_connector_capture__/abc\"def";"#
        ));
        assert!(!with_sink.contains("__CCB_SINK_URL__"));
        assert!(with_sink.contains("mode: 'no-cors'"));
    }

    #[test]
    fn sink_request_is_token_bound_and_size_limited() {
        let token = "tok-123";
        let body = r#"{"url":"https://site.test/login","token":"header.payload.sig"}"#;
        let req = format!(
            "POST /__ccb_connector_capture__/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let payload = parse_sink_request(req.as_bytes(), token).expect("合法请求应解析");
        assert_eq!(payload["url"], "https://site.test/login");
        assert_eq!(payload["token"], "header.payload.sig");
        assert!(parse_sink_request(req.as_bytes(), "other-token").is_none());
        assert!(parse_sink_request(req.as_bytes(), token).is_some());
        // 非 POST / 缺长度 / 超长 / 非法 JSON 一律丢弃
        let get_req = format!("GET /__ccb_connector_capture__/{token} HTTP/1.1\r\n\r\n");
        assert!(parse_sink_request(get_req.as_bytes(), token).is_none());
        let no_len = format!("POST /__ccb_connector_capture__/{token} HTTP/1.1\r\n\r\n{body}");
        assert!(parse_sink_request(no_len.as_bytes(), token).is_none());
        let bad_json = format!(
            "POST /__ccb_connector_capture__/{token} HTTP/1.1\r\nContent-Length: 5\r\n\r\nnot-json!"
        );
        assert!(parse_sink_request(bad_json.as_bytes(), token).is_none());
        let huge = format!(
            "POST /__ccb_connector_capture__/{token} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BEACON_RAW + 1
        );
        assert!(parse_sink_request(huge.as_bytes(), token).is_none());
        let opt = format!("OPTIONS /__ccb_connector_capture__/{token} HTTP/1.1\r\n\r\n");
        assert!(parse_sink_request(opt.as_bytes(), token).is_none());

        // 经由真实 TCP 连接读取完整请求（含 Content-Length 分包）
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let req_clone = req.clone();
        let writer = thread::spawn(move || {
            use std::io::Write;
            let mut c = std::net::TcpStream::connect(addr).unwrap();
            c.write_all(req_clone.as_bytes()).unwrap();
            c.flush().unwrap();
            thread::sleep(Duration::from_millis(50));
        });
        let (mut conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let raw = read_sink_request(&mut conn).expect("应读到完整请求");
        writer.join().unwrap();
        assert_eq!(
            parse_sink_request(&raw, token).unwrap()["token"],
            "header.payload.sig"
        );
    }

    #[test]
    fn login_window_policy_labels_and_capability() {
        assert!(handle_navigation(
            &tauri::Url::parse("about:blank").unwrap()
        ));
        assert!(handle_navigation(
            &tauri::Url::parse("http://127.0.0.1:8099/").unwrap()
        ));
        assert!(handle_navigation(
            &tauri::Url::parse("https://ctf.example.test/login?next=/").unwrap()
        ));
        assert!(!handle_navigation(
            &tauri::Url::parse("file:///C:/Windows/win.ini").unwrap()
        ));
        assert!(!handle_navigation(
            &tauri::Url::parse("javascript:alert(1)").unwrap()
        ));
        assert_eq!(login_window_label(true, 123), "platform-login");
        assert_eq!(login_window_label(false, 456), "platform-login-456");

        let capability: Value =
            serde_json::from_str(include_str!("../capabilities/platform-login.json")).unwrap();
        assert_eq!(capability["identifier"], "platform-login");
        let windows: Vec<&str> = capability["windows"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(windows.contains(&"platform-login"));
        assert!(windows.contains(&"platform-login-*"));
        let urls: Vec<&str> = capability["remote"]["urls"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(urls.contains(&"http://*"));
        assert!(urls.contains(&"https://*"));
        assert!(capability["local"].as_bool() == Some(true));
    }
}
