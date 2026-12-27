//! 赛前环境检查报告、环境检查运行与组件运行状态（`env-report` / `env-run` / `runtime-status`）。
//!
//! 入口为 [`request`]（由 `archive-host local-request` 转发）与便于测试注入布局的
//! [`request_at`]。只读取本机报告、安装目录文件并探测本机端口；不联网、不改动用户数据。
use crate::{Result, files::now};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    net::{Shutdown, SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const REPORT_SCHEMA: &str = "ccb-check-report/1";
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const STALE_AFTER_MS: i64 = 86_400_000;
const ENV_RUN_TIMEOUT: Duration = Duration::from_secs(180);
const OUTPUT_TAIL_CHARS: usize = 800;
const BTFLY_PORT: u16 = 18731;
const PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(200);
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const BTFLY_VERSION: &str = "1.3.1";
const DETAIL_INSTALLED: &str = "已安装（未验证运行）";
const DETAIL_NOT_INSTALLED: &str = "未安装";
const DETAIL_SWARM_ENV_MISSING: &str = ".env 未配置/未建";

/// `local-request` 的环境/运行状态入口（生产路径：按当前可执行文件解析布局）。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    request_at(&layout, op, args)
}

/// 按 op 分发；布局由调用方注入，测试不触碰真实安装目录。
pub fn request_at(layout: &Layout, op: &str, args: &[String]) -> Result<Value> {
    match op {
        "env-report" => {
            expect_args(args, op, 0)?;
            Ok(env_report_at(layout, now()))
        }
        "env-run" => {
            if args.len() > 1 {
                return Err("env-run 参数数量错误".into());
            }
            let full = match args.first().map(String::as_str) {
                None | Some("0") => false,
                Some("1") => true,
                Some(_) => return Err("环境检查模式参数无效".into()),
            };
            env_run_at(layout, full)
        }
        "runtime-status" => {
            expect_args(args, op, 0)?;
            Ok(runtime_status_at(layout, BTFLY_PORT))
        }
        _ => Err("无此环境状态命令".into()),
    }
}

fn expect_args(args: &[String], op: &str, n: usize) -> Result<()> {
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

fn report_path(layout: &Layout) -> PathBuf {
    layout
        .install_root()
        .join("04-Setup")
        .join("checker")
        .join("last-report.json")
}

fn script_path(layout: &Layout) -> PathBuf {
    layout
        .install_root()
        .join("04-Setup")
        .join("checker")
        .join("环境检查.ps1")
}

fn read_small(path: &Path, max: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    Some(bytes)
}

// ---------------------------------------------------------------------------
// env-report
// ---------------------------------------------------------------------------

fn normalize_root(text: &str) -> String {
    let trimmed = text.trim();
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let mut norm = stripped.replace('/', "\\").to_lowercase();
    while norm.len() > 3 && norm.ends_with('\\') {
        norm.pop();
    }
    norm
}

fn digits(bytes: &[u8]) -> Option<u32> {
    let mut n = 0u32;
    for &c in bytes {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u32::from(c - b'0');
    }
    Some(n)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 解析 ISO 时间（`%Y-%m-%dT%H:%M:%S` 前缀 + 可选小数秒 + `+HH:MM` / `-HH:MM` / `Z`），
/// 返回 UTC epoch 毫秒；无时区按 UTC 处理。格式不符返回 `None`。
fn parse_iso_ms(text: &str) -> Option<i64> {
    let s = text.trim();
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let year = i64::from(digits(&b[0..4])?);
    let month = digits(&b[5..7])?;
    let day = digits(&b[8..10])?;
    let hour = digits(&b[11..13])?;
    let minute = digits(&b[14..16])?;
    let second = digits(&b[17..19])?;
    if year == 0
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }

    let mut i = 19;
    let mut millis = 0i64;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        let mut scale = 100i64;
        while i < b.len() && b[i].is_ascii_digit() {
            if scale > 0 {
                millis += i64::from(b[i] - b'0') * scale;
                scale /= 10;
            }
            i += 1;
        }
        if i == start {
            return None;
        }
    }

    let mut offset_seconds = 0i64;
    if i < b.len() {
        match b[i] {
            b'Z' | b'z' => {
                i += 1;
                if i != b.len() {
                    return None;
                }
            }
            sign @ (b'+' | b'-') => {
                i += 1;
                let rest = &b[i..];
                let (oh, om) = match rest.len() {
                    5 if rest[2] == b':' => (digits(&rest[0..2])?, digits(&rest[3..5])?),
                    4 => (digits(&rest[0..2])?, digits(&rest[2..4])?),
                    _ => return None,
                };
                if oh > 23 || om > 59 {
                    return None;
                }
                let seconds = i64::from(oh * 3600 + om * 60);
                offset_seconds = if sign == b'+' { seconds } else { -seconds };
            }
            _ => return None,
        }
    }

    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    Some((secs - offset_seconds) * 1000 + millis)
}

fn neutral_report(
    report_path: &str,
    exists: bool,
    state: &str,
    label: &str,
    message: &str,
) -> Value {
    json!({
        "state": state,
        "label": label,
        "report_path": report_path,
        "exists": exists,
        "checked_at": null,
        "checked_at_ms": null,
        "age_ms": null,
        "stale": false,
        "full": false,
        "root": null,
        "same_root": false,
        "summary": {"pass": 0, "warn": 0, "fail": 0},
        "issues": [],
        "message": message,
    })
}

fn env_report_at(layout: &Layout, now_ms: u64) -> Value {
    let path = report_path(layout);
    let report_path_text = plain(&path);
    if !path.try_exists().unwrap_or(false) {
        return neutral_report(
            &report_path_text,
            false,
            "missing",
            "未检查",
            "尚未运行环境检查",
        );
    }
    let Some(bytes) = read_small(&path, MAX_REPORT_BYTES) else {
        return neutral_report(
            &report_path_text,
            true,
            "corrupt",
            "报告损坏",
            "检查报告损坏，请重新完整检查",
        );
    };
    let Some(value) = serde_json::from_slice::<Value>(&bytes).ok() else {
        return neutral_report(
            &report_path_text,
            true,
            "corrupt",
            "报告损坏",
            "检查报告损坏，请重新完整检查",
        );
    };
    if value.get("schema").and_then(Value::as_str) != Some(REPORT_SCHEMA) {
        return neutral_report(
            &report_path_text,
            true,
            "corrupt",
            "报告损坏",
            "检查报告损坏，请重新完整检查",
        );
    }
    let Some(checked_at) = value.get("checked_at").and_then(Value::as_str) else {
        return neutral_report(
            &report_path_text,
            true,
            "corrupt",
            "报告损坏",
            "检查报告损坏，请重新完整检查",
        );
    };
    let Some(checked_ms) = parse_iso_ms(checked_at) else {
        return neutral_report(
            &report_path_text,
            true,
            "corrupt",
            "报告损坏",
            "检查报告损坏，请重新完整检查",
        );
    };

    let summary = value.get("summary");
    let pass = summary
        .and_then(|s| s.get("pass"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let warn = summary
        .and_then(|s| s.get("warn"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let fail = summary
        .and_then(|s| s.get("fail"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let full = value.get("full").and_then(Value::as_bool).unwrap_or(false);
    let root = value.get("root").and_then(Value::as_str).map(str::to_owned);
    let same_root = root.as_deref().is_some_and(|r| {
        normalize_root(r) == normalize_root(&layout.install_root().to_string_lossy())
    });
    let issues: Vec<Value> = value
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let status = item.get("status").and_then(Value::as_str).unwrap_or("");
                    if status.is_empty() || status == "PASS" {
                        return None;
                    }
                    Some(json!({
                        "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
                        "status": status,
                        "detail": item.get("detail").and_then(Value::as_str).unwrap_or(""),
                        "fix": item.get("fix").and_then(Value::as_str).unwrap_or(""),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();

    let age_raw = now_ms as i64 - checked_ms;
    let age_ms = age_raw.max(0) as u64;
    let stale = age_raw > STALE_AFTER_MS;
    let state = if !same_root {
        "other_root"
    } else if stale {
        "stale"
    } else if fail > 0 {
        "fail"
    } else if warn > 0 {
        "warn"
    } else {
        "ok"
    };
    let (label, message) = match state {
        "other_root" => ("旧安装位置", "报告来自旧安装位置，请重新检查".to_string()),
        "stale" => (
            "已过期",
            "检查报告已过期（超过 24 小时），建议重新检查".to_string(),
        ),
        "fail" => (
            "有失败",
            format!("环境检查有 {fail} 项失败，请按建议修复后重新检查"),
        ),
        "warn" => ("有提示", format!("环境检查有 {warn} 项提示，无失败项")),
        _ => ("通过", format!("环境检查全部通过（通过 {pass} 项）")),
    };
    json!({
        "state": state,
        "label": label,
        "report_path": report_path_text,
        "exists": true,
        "checked_at": checked_at,
        "checked_at_ms": checked_ms,
        "age_ms": age_ms,
        "stale": stale,
        "full": full,
        "root": root,
        "same_root": same_root,
        "summary": {"pass": pass, "warn": warn, "fail": fail},
        "issues": issues,
        "message": message,
    })
}

// ---------------------------------------------------------------------------
// env-run
// ---------------------------------------------------------------------------

fn read_pipe<R: Read>(pipe: Option<R>) -> Vec<u8> {
    let Some(mut pipe) = pipe else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let _ = pipe.read_to_end(&mut buf);
    buf
}

fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        text.to_string()
    } else {
        text.chars().skip(count - max).collect()
    }
}

fn env_run_at(layout: &Layout, full: bool) -> Result<Value> {
    let script = script_path(layout);
    if !script.is_file() {
        return Err("未找到环境检查脚本（仅完整安装后可用）".into());
    }
    let workdir = script.parent().unwrap_or(layout.install_root());
    let mut command = Command::new("powershell.exe");
    command
        .arg("-NoProfile")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(&script)
        .arg("-Json");
    if full {
        command.arg("-Full");
    }
    command
        .current_dir(workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let started = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|e| format!("无法启动环境检查脚本：{e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = thread::spawn(move || read_pipe(stdout_pipe));
    let stderr_reader = thread::spawn(move || read_pipe(stderr_pipe));

    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= ENV_RUN_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待环境检查脚本失败：{e}").into());
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    let code = if timed_out {
        None
    } else {
        status.and_then(|s| s.code())
    };
    let seconds = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let mut combined = String::from_utf8_lossy(&stdout).trim_end().to_string();
    let stderr_text = String::from_utf8_lossy(&stderr);
    let stderr_trimmed = stderr_text.trim_end();
    if !stderr_trimmed.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(stderr_trimmed);
    }
    let output_tail = tail_chars(&combined, OUTPUT_TAIL_CHARS);
    let report = env_report_at(layout, now());
    Ok(json!({
        "run": {
            "ok": !timed_out && code == Some(0),
            "exit": code,
            "seconds": seconds,
            "output_tail": output_tail,
        },
        "report": report,
    }))
}

// ---------------------------------------------------------------------------
// runtime-status
// ---------------------------------------------------------------------------

fn readable_file(path: &Path) -> bool {
    path.is_file() && fs::File::open(path).is_ok()
}

fn app_exe_path(root: &Path, name: &str) -> PathBuf {
    let installed = root.join("02-Control").join("app").join(name);
    if readable_file(&installed) {
        return installed;
    }
    let dev = root.join(name);
    if readable_file(&dev) {
        return dev;
    }
    installed
}

fn install_state(root: &Path) -> (Option<String>, &'static str) {
    let path = root.join("04-Setup").join("install-state.json");
    if !path.is_file() {
        return (None, "dev");
    }
    let version = read_small(&path, 256 * 1024)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| {
            value
                .get("version")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
    (version, "installed")
}

fn read_pyvenv_version(path: &Path) -> Option<String> {
    let bytes = read_small(path, 16 * 1024)?;
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("version") {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn swarm_env_note(path: &Path) -> Option<&'static str> {
    const KEYS: [&str; 4] = [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "GEMINI_API_KEY",
        "DEEPSEEK_API_KEY",
    ];
    let Some(bytes) = read_small(path, 256 * 1024) else {
        return Some(DETAIL_SWARM_ENV_MISSING);
    };
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !KEYS.contains(&key.trim()) {
            continue;
        }
        let value = value.trim().trim_matches(['"', '\'']);
        if value.is_empty() {
            continue;
        }
        let lower = value.to_lowercase();
        let placeholder = lower.contains("...")
            || lower.contains("your_")
            || lower.contains("your-")
            || lower.contains("replace")
            || lower.contains("here");
        if !placeholder {
            return None;
        }
    }
    Some(DETAIL_SWARM_ENV_MISSING)
}

fn file_component(
    id: &str,
    label: &str,
    version: Option<&str>,
    path: &Path,
    checked_ms: u64,
) -> Value {
    let installed = readable_file(path);
    json!({
        "id": id,
        "label": label,
        "version": version,
        "path": plain(path),
        "state": if installed { "installed" } else { "not_installed" },
        "detail": if installed { DETAIL_INSTALLED } else { DETAIL_NOT_INSTALLED },
        "checked_ms": checked_ms,
    })
}

fn port_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    match TcpStream::connect_timeout(&addr, PORT_PROBE_TIMEOUT) {
        Ok(stream) => {
            let _ = stream.shutdown(Shutdown::Both);
            true
        }
        Err(_) => false,
    }
}

fn runtime_status_at(layout: &Layout, btfly_port: u16) -> Value {
    let checked_ms = now();
    let root = layout.install_root();
    let (install_version, layout_kind) = install_state(root);
    let console = app_exe_path(root, "ccb-desktop.exe");
    let archive = app_exe_path(root, "ccb-archive-host.exe");
    let swarm_dir = root.join("01-Swarm").join("extension");
    let swarm_python = swarm_dir.join(".venv").join("Scripts").join("python.exe");
    let swarm_installed = readable_file(&swarm_python);
    let swarm_version = read_pyvenv_version(&swarm_dir.join(".venv").join("pyvenv.cfg"));
    let swarm_env = swarm_env_note(&swarm_dir.join(".env"));
    let swarm_detail = match (swarm_installed, swarm_env) {
        (true, Some(note)) => format!("{DETAIL_INSTALLED}；{note}"),
        (true, None) => DETAIL_INSTALLED.to_string(),
        (false, Some(note)) => format!("{DETAIL_NOT_INSTALLED}；{note}"),
        (false, None) => DETAIL_NOT_INSTALLED.to_string(),
    };
    let btfly = root
        .join("03-BTFly")
        .join("application")
        .join("CTF-BTFly.exe");
    let (btfly_state, btfly_detail) = if !readable_file(&btfly) {
        ("not_installed", DETAIL_NOT_INSTALLED.to_string())
    } else if port_open(btfly_port) {
        ("running", "守护端口有响应".to_string())
    } else {
        ("offline", "守护端口无响应".to_string())
    };
    let mcp = root.join("02-Control").join("mcp").join("README.md");

    let components = vec![
        file_component("console", "中控台", Some(APP_VERSION), &console, checked_ms),
        file_component(
            "archive",
            "归档后台",
            Some(APP_VERSION),
            &archive,
            checked_ms,
        ),
        json!({
            "id": "swarm",
            "label": "蜂群",
            "version": swarm_version,
            "path": plain(&swarm_dir),
            "state": if swarm_installed { "installed" } else { "not_installed" },
            "detail": swarm_detail,
            "checked_ms": checked_ms,
        }),
        json!({
            "id": "btfly",
            "label": "BTFLy",
            "version": BTFLY_VERSION,
            "path": plain(&btfly),
            "state": btfly_state,
            "detail": btfly_detail,
            "checked_ms": checked_ms,
        }),
        json!({
            "id": "recorder",
            "label": "录制",
            "version": APP_VERSION,
            "path": plain(&console),
            "state": "unchecked",
            "detail": "由中控台核验",
            "checked_ms": checked_ms,
        }),
        file_component("mcp", "MCP", None, &mcp, checked_ms),
    ];
    json!({
        "checked_ms": checked_ms,
        "install_root": plain(root),
        "install_version": install_version,
        "layout": layout_kind,
        "components": components,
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
                "ccb-health-{}-{}-{}",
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
                    .starts_with("ccb-health-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn layout_for(root: &Path) -> Layout {
        Layout::resolve_with(
            &root.join("02-Control").join("app").join("ccb-desktop.exe"),
            None,
        )
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn write_report(layout: &Layout, value: &Value) {
        let path = report_path(layout);
        write_file(&path, &serde_json::to_vec(value).unwrap());
    }

    fn sample_report(
        root: &str,
        checked_at: &str,
        full: bool,
        pass: u64,
        warn: u64,
        fail: u64,
        items: Value,
    ) -> Value {
        json!({
            "schema": REPORT_SCHEMA,
            "checked_at": checked_at,
            "root": root,
            "full": full,
            "summary": {"pass": pass, "warn": warn, "fail": fail},
            "items": items,
            "data_protection": {"ignored": true},
        })
    }

    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    const FAKE_CHECK_SCRIPT: &str = r#"param([switch]$Full,[switch]$Json)
$root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
$obj = [ordered]@{
  schema = 'ccb-check-report/1'
  checked_at = (Get-Date).ToString('o')
  root = $root
  full = [bool]$Full
  summary = @{ pass = 1; warn = 0; fail = 0 }
  items = @(@{ name = 'probe'; status = 'PASS'; detail = 'ok'; fix = '' })
}
$reportText = $obj | ConvertTo-Json -Depth 6
$path = Join-Path $PSScriptRoot 'last-report.json'
[System.IO.File]::WriteAllText($path, $reportText, (New-Object System.Text.UTF8Encoding($false)))
Write-Output 'fake-check-done'
exit 0
"#;

    #[test]
    fn env_report_missing_reports_unchecked() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let v = env_report_at(&layout, 1_797_957_536_000);
        assert_eq!(v["state"], "missing");
        assert_eq!(v["exists"], false);
        assert_eq!(v["label"], "未检查");
        assert_eq!(v["report_path"], plain(&report_path(&layout)));
        assert!(
            v["report_path"]
                .as_str()
                .unwrap()
                .ends_with("last-report.json")
        );
        assert_eq!(v["checked_at"], Value::Null);
        assert_eq!(v["checked_at_ms"], Value::Null);
        assert_eq!(v["age_ms"], Value::Null);
        assert_eq!(v["stale"], false);
        assert_eq!(v["same_root"], false);
        assert_eq!(v["summary"], json!({"pass": 0, "warn": 0, "fail": 0}));
        assert_eq!(v["issues"], json!([]));
        assert_eq!(v["message"], "尚未运行环境检查");
    }

    #[test]
    fn env_report_corrupt_for_invalid_json_schema_time_and_oversize() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let path = report_path(&layout);
        fs::create_dir_all(path.parent().unwrap()).unwrap();

        fs::write(&path, b"not json").unwrap();
        let v = env_report_at(&layout, 1_000);
        assert_eq!(v["state"], "corrupt");
        assert_eq!(v["exists"], true);
        assert_eq!(v["label"], "报告损坏");

        write_report(
            &layout,
            &json!({
                "schema": "other/1",
                "checked_at": "2026-12-23T00:38:56Z",
                "root": plain(layout.install_root()),
                "summary": {"pass": 1, "warn": 0, "fail": 0},
                "items": []
            }),
        );
        assert_eq!(env_report_at(&layout, 1_000)["state"], "corrupt");

        write_report(
            &layout,
            &sample_report("x", "2026-12-23 00:38", false, 1, 0, 0, json!([])),
        );
        assert_eq!(env_report_at(&layout, 1_000)["state"], "corrupt");

        let padding = "x".repeat((MAX_REPORT_BYTES + 10) as usize);
        let big = format!("{{\"schema\":\"{}\",\"pad\":\"{padding}\"}}", REPORT_SCHEMA);
        fs::write(&path, big).unwrap();
        assert_eq!(env_report_at(&layout, 1_000)["state"], "corrupt");
    }

    #[test]
    fn env_report_other_root_keeps_content_and_marks_same_root_normalized() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = plain(layout.install_root());
        let now_ms = 1_797_957_536_000u64;
        let items = json!([
            {"name": "项一", "status": "PASS", "detail": "ok", "fix": ""},
            {"name": "项二", "status": "WARN", "detail": "待配", "fix": "请配置"},
            {"name": "项三", "status": "FAIL", "detail": "缺失", "fix": "重装"}
        ]);
        let same_root_text = format!("{}\\", root.replace('\\', "/").to_uppercase());
        write_report(
            &layout,
            &sample_report(
                &same_root_text,
                "2026-12-23T00:38:56+08:00",
                false,
                1,
                1,
                1,
                items.clone(),
            ),
        );
        let v = env_report_at(&layout, now_ms);
        assert_eq!(v["same_root"], true);
        assert_eq!(v["state"], "fail");
        assert_eq!(v["label"], "有失败");
        let issues = v["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0]["name"], "项二");
        assert_eq!(issues[1]["status"], "FAIL");
        assert_eq!(v["summary"], json!({"pass": 1, "warn": 1, "fail": 1}));
        assert_eq!(v["checked_at"], "2026-12-23T00:38:56+08:00");
        assert_eq!(v["checked_at_ms"], now_ms);
        assert_eq!(v["age_ms"], 0);
        assert_eq!(v["stale"], false);
        assert_eq!(v["full"], false);

        write_report(
            &layout,
            &sample_report(
                r"D:\另一个安装根",
                "2026-12-23T00:38:56+08:00",
                true,
                1,
                1,
                0,
                items,
            ),
        );
        let v = env_report_at(&layout, now_ms);
        assert_eq!(v["state"], "other_root");
        assert_eq!(v["same_root"], false);
        assert_eq!(v["root"], r"D:\另一个安装根");
        assert_eq!(v["label"], "旧安装位置");
        assert_eq!(v["full"], true);
        assert_eq!(v["summary"], json!({"pass": 1, "warn": 1, "fail": 0}));
        assert_eq!(v["issues"].as_array().unwrap().len(), 2);
        assert_eq!(v["message"], "报告来自旧安装位置，请重新检查");
    }

    #[test]
    fn env_report_stale_after_a_day_and_age_clamps_negative() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = plain(layout.install_root());
        let checked = "2026-12-23T00:38:56+08:00";
        let checked_ms = 1_797_957_536_000i64;
        let items = json!([{"name": "x", "status": "WARN", "detail": "d", "fix": "f"}]);
        write_report(
            &layout,
            &sample_report(&root, checked, false, 2, 1, 0, items),
        );

        let exact = env_report_at(&layout, checked_ms as u64 + 86_400_000);
        assert_eq!(exact["state"], "warn");
        assert_eq!(exact["stale"], false);
        assert_eq!(exact["age_ms"], 86_400_000);

        let stale = env_report_at(&layout, checked_ms as u64 + 86_400_001);
        assert_eq!(stale["state"], "stale");
        assert_eq!(stale["stale"], true);
        assert_eq!(stale["age_ms"], 86_400_001);
        assert_eq!(stale["summary"], json!({"pass": 2, "warn": 1, "fail": 0}));
        assert_eq!(stale["issues"].as_array().unwrap().len(), 1);
        assert_eq!(
            stale["message"],
            "检查报告已过期（超过 24 小时），建议重新检查"
        );

        let future = env_report_at(&layout, checked_ms as u64 - 5_000);
        assert_eq!(future["state"], "warn");
        assert_eq!(future["age_ms"], 0);
        assert_eq!(future["stale"], false);
    }

    #[test]
    fn env_report_warn_ok_and_fail_follow_summary() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = plain(layout.install_root());
        let now_ms = 1_797_957_536_000u64;
        let checked = "2026-12-23T00:38:56+08:00";

        let mixed = json!([
            {"name": "a", "status": "PASS", "detail": "通过", "fix": ""},
            {"name": "b", "status": "WARN", "detail": "提示", "fix": "修复 b"}
        ]);
        write_report(
            &layout,
            &sample_report(&root, checked, true, 16, 1, 0, mixed),
        );
        let warn = env_report_at(&layout, now_ms);
        assert_eq!(warn["state"], "warn");
        assert_eq!(warn["label"], "有提示");
        assert_eq!(warn["full"], true);
        assert_eq!(
            warn["issues"],
            json!([{"name": "b", "status": "WARN", "detail": "提示", "fix": "修复 b"}])
        );
        assert!(warn["message"].as_str().unwrap().contains("1 项提示"));

        write_report(
            &layout,
            &sample_report(
                &root,
                checked,
                false,
                2,
                0,
                0,
                json!([
                    {"name": "a", "status": "PASS", "detail": "通过", "fix": ""},
                    {"name": "b", "status": "PASS", "detail": "通过", "fix": ""}
                ]),
            ),
        );
        let ok = env_report_at(&layout, now_ms);
        assert_eq!(ok["state"], "ok");
        assert_eq!(ok["label"], "通过");
        assert_eq!(ok["issues"], json!([]));
        assert!(ok["message"].as_str().unwrap().contains("全部通过"));

        write_report(
            &layout,
            &sample_report(
                &root,
                checked,
                false,
                1,
                2,
                1,
                json!([
                    {"name": "c", "status": "FAIL", "detail": "失败", "fix": "修复 c"},
                    {"name": "d", "status": "WARN", "detail": "提示", "fix": ""}
                ]),
            ),
        );
        let fail = env_report_at(&layout, now_ms);
        assert_eq!(fail["state"], "fail");
        assert_eq!(fail["label"], "有失败");
        assert_eq!(fail["issues"].as_array().unwrap().len(), 2);
        assert!(fail["message"].as_str().unwrap().contains("1 项失败"));
    }

    #[test]
    fn iso_time_parses_offsets_fraction_and_rejects_invalid() {
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56+08:00"),
            Some(1_797_957_536_000)
        );
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56Z"),
            Some(1_797_986_336_000)
        );
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56-05:00"),
            Some(1_798_004_336_000)
        );
        assert_eq!(parse_iso_ms("2026-12-23T00:38:56"), Some(1_797_986_336_000));
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56.6276977+08:00"),
            Some(1_797_957_536_627)
        );
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56.5Z"),
            Some(1_797_986_336_500)
        );
        assert_eq!(
            parse_iso_ms("2026-12-23T00:38:56+0800"),
            Some(1_797_957_536_000)
        );
        assert_eq!(
            parse_iso_ms("2024-02-29T00:00:00Z"),
            Some(1_709_164_800_000)
        );
        assert_eq!(parse_iso_ms(""), None);
        assert_eq!(parse_iso_ms("not-a-time"), None);
        assert_eq!(parse_iso_ms("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_iso_ms("2026-02-30T00:00:00Z"), None);
        assert_eq!(parse_iso_ms("2026-12-23T24:00:00Z"), None);
        assert_eq!(parse_iso_ms("2026-12-23T00:38:56+25:00"), None);
        assert_eq!(parse_iso_ms("2026-12-23T00:38:56."), None);
        assert_eq!(parse_iso_ms("2026-12-23T00:38:56Zx"), None);
    }

    #[test]
    fn runtime_status_enumerates_components_and_detects_installed_files() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = t.path();
        let v = runtime_status_at(&layout, 1);
        assert!(v["checked_ms"].is_u64());
        assert_eq!(v["install_root"], plain(root));
        assert_eq!(v["install_version"], Value::Null);
        assert_eq!(v["layout"], "dev");
        let components = v["components"].as_array().unwrap();
        assert_eq!(components.len(), 6);
        let ids: Vec<&str> = components
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["console", "archive", "swarm", "btfly", "recorder", "mcp"]
        );
        let labels: Vec<&str> = components
            .iter()
            .map(|c| c["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            labels,
            ["中控台", "归档后台", "蜂群", "BTFLy", "录制", "MCP"]
        );
        assert_eq!(components[0]["version"], APP_VERSION);
        assert_eq!(components[1]["version"], APP_VERSION);
        assert_eq!(components[2]["version"], Value::Null);
        assert_eq!(components[3]["version"], "1.3.1");
        assert_eq!(components[4]["version"], APP_VERSION);
        assert_eq!(components[5]["version"], Value::Null);
        for i in [0, 1, 3, 5] {
            assert_eq!(components[i]["state"], "not_installed");
            assert_eq!(components[i]["detail"], "未安装");
            assert!(components[i]["checked_ms"].is_u64());
        }
        assert_eq!(components[2]["state"], "not_installed");
        assert!(
            components[2]["detail"]
                .as_str()
                .unwrap()
                .starts_with("未安装")
        );
        assert_eq!(components[4]["state"], "unchecked");
        assert_eq!(components[4]["detail"], "由中控台核验");
        assert!(
            components[0]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"02-Control\app\ccb-desktop.exe")
        );
        assert!(
            components[1]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"02-Control\app\ccb-archive-host.exe")
        );
        assert!(
            components[2]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"01-Swarm\extension")
        );
        assert!(
            components[3]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"03-BTFly\application\CTF-BTFly.exe")
        );
        assert!(
            components[5]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"02-Control\mcp\README.md")
        );

        write_file(&root.join("02-Control/app/ccb-desktop.exe"), b"");
        write_file(&root.join("02-Control/app/ccb-archive-host.exe"), b"");
        write_file(&root.join("02-Control/mcp/README.md"), b"# mcp");
        write_file(&root.join("03-BTFly/application/CTF-BTFly.exe"), b"");
        write_file(
            &root.join("01-Swarm/extension/.venv/Scripts/python.exe"),
            b"",
        );
        write_file(
            &root.join("01-Swarm/extension/.venv/pyvenv.cfg"),
            b"home = x\nversion = 3.14.7\n",
        );
        write_file(
            &root.join("01-Swarm/extension/.env"),
            b"ANTHROPIC_API_KEY=sk-ant-api03-abc123\n",
        );
        let v = runtime_status_at(&layout, closed_port());
        let components = v["components"].as_array().unwrap();
        for i in [0, 1, 2, 5] {
            assert_eq!(components[i]["state"], "installed");
            assert_eq!(components[i]["detail"], "已安装（未验证运行）");
        }
        assert_eq!(components[2]["version"], "3.14.7");
        assert_eq!(components[3]["state"], "offline");
        assert_eq!(components[3]["detail"], "守护端口无响应");
        assert_eq!(components[4]["state"], "unchecked");

        write_file(
            &root.join("04-Setup/install-state.json"),
            br#"{"schema":"ccb-install-state/1","version":"2026.12.22"}"#,
        );
        let v = runtime_status_at(&layout, closed_port());
        assert_eq!(v["layout"], "installed");
        assert_eq!(v["install_version"], "2026.12.22");

        fs::remove_file(root.join("02-Control/mcp/README.md")).unwrap();
        let v = runtime_status_at(&layout, closed_port());
        assert_eq!(v["components"][5]["state"], "not_installed");

        // 开发布局：可执行文件直接位于 install_root 时也识别为已安装
        let dev_root = root.join("dev");
        write_file(&dev_root.join("ccb-desktop.exe"), b"");
        let dev_layout = Layout::resolve_with(&dev_root.join("ccb-desktop.exe"), None);
        let v = runtime_status_at(&dev_layout, closed_port());
        assert_eq!(v["components"][0]["state"], "installed");
        assert!(
            v["components"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with(r"dev\ccb-desktop.exe")
        );
        assert_eq!(v["components"][1]["state"], "not_installed");
    }

    #[test]
    fn runtime_status_swarm_reads_pyvenv_version_and_env_note() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = t.path();
        write_file(
            &root.join("01-Swarm/extension/.venv/Scripts/python.exe"),
            b"",
        );
        let v = runtime_status_at(&layout, closed_port());
        let swarm = &v["components"][2];
        assert_eq!(swarm["state"], "installed");
        assert_eq!(swarm["version"], Value::Null);
        assert_eq!(swarm["detail"], "已安装（未验证运行）；.env 未配置/未建");

        write_file(
            &root.join("01-Swarm/extension/.venv/pyvenv.cfg"),
            b"home = C:\\x\nversion_info = 3.14.7.final.0\nversion = 3.14.7\n",
        );
        write_file(
            &root.join("01-Swarm/extension/.env"),
            b"ANTHROPIC_API_KEY=sk-ant-...\nCTFD_URL=https://ctf.example.com\n",
        );
        let v = runtime_status_at(&layout, closed_port());
        let swarm = &v["components"][2];
        assert_eq!(swarm["version"], "3.14.7");
        assert_eq!(swarm["detail"], "已安装（未验证运行）；.env 未配置/未建");

        write_file(
            &root.join("01-Swarm/extension/.env"),
            b"ANTHROPIC_API_KEY=sk-ant-api03-abc123\n",
        );
        let v = runtime_status_at(&layout, closed_port());
        assert_eq!(v["components"][2]["detail"], "已安装（未验证运行）");

        fs::remove_file(root.join("01-Swarm/extension/.venv/Scripts/python.exe")).unwrap();
        let v = runtime_status_at(&layout, closed_port());
        assert_eq!(v["components"][2]["state"], "not_installed");
        assert!(
            v["components"][2]["detail"]
                .as_str()
                .unwrap()
                .starts_with("未安装")
        );
    }

    #[test]
    fn runtime_status_btfly_port_listening_is_running_and_closed_is_offline() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let root = t.path();
        write_file(&root.join("03-BTFly/application/CTF-BTFly.exe"), b"");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let v = runtime_status_at(&layout, port);
        assert_eq!(v["components"][3]["state"], "running");
        assert_eq!(v["components"][3]["detail"], "守护端口有响应");
        drop(listener);
        let v = runtime_status_at(&layout, port);
        assert_eq!(v["components"][3]["state"], "offline");
        assert_eq!(v["components"][3]["detail"], "守护端口无响应");

        fs::remove_file(root.join("03-BTFly/application/CTF-BTFly.exe")).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let v = runtime_status_at(&layout, port);
        assert_eq!(v["components"][3]["state"], "not_installed");
        assert_eq!(v["components"][3]["detail"], "未安装");
    }

    #[test]
    fn env_run_validates_args_and_requires_installed_script() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let err = request_at(&layout, "env-run", &["1".to_string()]).unwrap_err();
        assert_eq!(err.to_string(), "未找到环境检查脚本（仅完整安装后可用）");
        assert!(request_at(&layout, "env-report", &["x".to_string()]).is_err());
        assert!(request_at(&layout, "runtime-status", &["x".to_string()]).is_err());
        assert!(request_at(&layout, "env-run", &["2".to_string()]).is_err());
        assert!(request_at(&layout, "no-such-op", &[]).is_err());
        write_file(&script_path(&layout), b"exit 0");
        assert!(request_at(&layout, "env-run", &["yes".to_string()]).is_err());
        assert!(request_at(&layout, "env-run", &["0".to_string(), "1".to_string()]).is_err());
    }

    #[test]
    fn env_run_runs_powershell_script_and_returns_fresh_report() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let script = script_path(&layout);
        write_file(&script, FAKE_CHECK_SCRIPT.as_bytes());

        let v = env_run_at(&layout, false).unwrap();
        assert_eq!(v["run"]["ok"], true);
        assert_eq!(v["run"]["exit"], 0);
        assert!(v["run"]["seconds"].as_f64().unwrap() >= 0.0);
        assert!(
            v["run"]["output_tail"]
                .as_str()
                .unwrap()
                .contains("fake-check-done")
        );
        assert_eq!(v["report"]["state"], "ok");
        assert_eq!(v["report"]["full"], false);
        assert_eq!(v["report"]["same_root"], true);
        assert_eq!(v["report"]["summary"]["pass"], 1);
        assert!(v["report"]["checked_at_ms"].as_i64().is_some());
        assert!(v["report"]["age_ms"].is_u64());

        let v = env_run_at(&layout, true).unwrap();
        assert_eq!(v["run"]["ok"], true);
        assert_eq!(v["report"]["state"], "ok");
        assert_eq!(v["report"]["full"], true);
    }

    #[test]
    fn env_run_reports_nonzero_exit_without_claiming_ok() {
        let t = Temp::new();
        let layout = layout_for(t.path());
        let script = script_path(&layout);
        write_file(
            &script,
            b"param([switch]$Full,[switch]$Json)\nWrite-Output 'check failed'\nexit 2\n",
        );
        let v = env_run_at(&layout, false).unwrap();
        assert_eq!(v["run"]["ok"], false);
        assert_eq!(v["run"]["exit"], 2);
        assert!(
            v["run"]["output_tail"]
                .as_str()
                .unwrap()
                .contains("check failed")
        );
        assert_eq!(v["report"]["state"], "missing");
    }
}
