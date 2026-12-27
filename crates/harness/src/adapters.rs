//! 外部适配器：BTFLy 守护进程 HTTP 接口与蜂群进程/消息控制。
use crate::store;
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BTFLY_DEFAULT_BASE: &str = "http://127.0.0.1:18731";
pub const BTFLY_HTTP_TIMEOUT_MS: u32 = 8000;

fn hide(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

pub fn btfly_root(layout: &Layout) -> PathBuf {
    layout.install_root().join("03-BTFly")
}

pub fn btfly_data_dir(layout: &Layout) -> PathBuf {
    btfly_root(layout).join("workspace")
}

/// 读取 BTFLy 基址与令牌（令牌仅内存使用，绝不返回给模型或写入日志）。
pub fn btfly_config(layout: &Layout) -> (String, Option<String>) {
    let dir = btfly_data_dir(layout);
    let mut base = BTFLY_DEFAULT_BASE.to_string();
    let mut token: Option<String> = None;
    if let Some(v) = store::read_json(&dir.join("daemon.json")) {
        if let Some(b) = v
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            base = b.trim_end_matches('/').to_string();
        }
        if let Some(t) = v
            .get("token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            token = Some(t.to_string());
        }
    }
    if token.is_none()
        && let Ok(text) = fs::read_to_string(dir.join("daemon.token"))
    {
        let t = text.trim();
        if !t.is_empty() {
            token = Some(t.to_string());
        }
    }
    (base, token)
}

fn map_net_error(e: io::Error) -> String {
    match e.raw_os_error() {
        Some(12002) | Some(12152) => "BTFLy 响应超时".to_string(),
        Some(12029) | Some(12007) | Some(12030) | Some(12031) => "BTFLy 未启动".to_string(),
        _ => {
            if e.kind() == io::ErrorKind::TimedOut {
                "BTFLy 响应超时".to_string()
            } else {
                format!("BTFLy 请求失败：{e}")
            }
        }
    }
}

fn check_status(status: u16) -> Result<(), String> {
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err("BTFLy 鉴权失败".into()),
        404 => Err("BTFLy 任务不存在".into()),
        other => Err(format!("BTFLy 请求失败（HTTP {other}）")),
    }
}

#[allow(clippy::too_many_arguments)]
fn send(
    layout: &Layout,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    content_type: Option<&str>,
    timeout_ms: u32,
    with_auth: bool,
    require_token: bool,
) -> Result<ccb_win_platform::Reply, String> {
    let (base, token) = btfly_config(layout);
    if require_token && token.is_none() {
        return Err("BTFLy 尚未配置令牌".into());
    }
    let url = format!("{base}{path}");
    let mut owned: Vec<(String, String)> = vec![];
    if let Some(ct) = content_type {
        owned.push(("Content-Type".into(), ct.to_string()));
    }
    if with_auth && let Some(t) = &token {
        owned.push(("Authorization".into(), format!("Bearer {t}")));
    }
    let headers: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let reply =
        ccb_win_platform::http(method, &url, &headers, body, timeout_ms).map_err(map_net_error)?;
    check_status(reply.status)?;
    Ok(reply)
}

fn parse_json_reply(reply: &ccb_win_platform::Reply) -> Result<Value, String> {
    if reply.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(&reply.body).map_err(|_| "BTFLy 响应格式错误".to_string())
}

/// GET /api/system；`with_auth` 决定是否携带 Bearer 令牌。
pub fn btfly_system_raw(
    layout: &Layout,
    with_auth: bool,
    timeout_ms: u32,
) -> Result<Value, String> {
    let reply = send(
        layout,
        "GET",
        "/api/system",
        None,
        None,
        timeout_ms,
        with_auth,
        false,
    )?;
    let value = parse_json_reply(&reply)?;
    if !value.is_object() {
        return Err("BTFLy 响应格式错误".into());
    }
    Ok(value)
}

pub fn btfly_get(layout: &Layout, path: &str) -> Result<Value, String> {
    let reply = send(
        layout,
        "GET",
        path,
        None,
        None,
        BTFLY_HTTP_TIMEOUT_MS,
        true,
        true,
    )?;
    parse_json_reply(&reply)
}

pub fn btfly_post_json(layout: &Layout, path: &str, body: &Value) -> Result<Value, String> {
    let bytes = serde_json::to_vec(body).map_err(|_| "BTFLy 请求参数格式错误".to_string())?;
    let reply = send(
        layout,
        "POST",
        path,
        Some(&bytes),
        Some("application/json"),
        BTFLY_HTTP_TIMEOUT_MS,
        true,
        true,
    )?;
    parse_json_reply(&reply)
}

/// POST 请求，正文可为空（abort/start 等）。
pub fn btfly_post_empty(layout: &Layout, path: &str) -> Result<Value, String> {
    let reply = send(
        layout,
        "POST",
        path,
        Some(b"{}"),
        Some("application/json"),
        BTFLY_HTTP_TIMEOUT_MS,
        true,
        true,
    )?;
    parse_json_reply(&reply)
}

pub fn btfly_upload_attachment(
    layout: &Layout,
    task_id: &str,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let (base, token) = btfly_config(layout);
    let Some(token) = token else {
        return Err("BTFLy 尚未配置令牌".into());
    };
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let clean = if clean.trim().is_empty() {
        "attachment".to_string()
    } else {
        clean
    };
    let boundary = format!("----ccbharness{}", store::random_hex());
    let mut body = Vec::new();
    let paths = serde_json::to_string(&[clean.as_str()]).unwrap_or_else(|_| "[]".to_string());
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"paths\"\r\n\r\n{paths}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{clean}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let ctype = format!("multipart/form-data; boundary={boundary}");
    let url = format!("{base}/api/tasks/{task_id}/attachments");
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("Content-Type", ctype),
    ];
    let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let reply =
        ccb_win_platform::http("POST", &url, &refs, Some(&body), 15_000).map_err(map_net_error)?;
    check_status(reply.status)?;
    Ok(())
}

/// BTFLy 状态摘要：不包含令牌；失败返回 reachable=false 与中文原因。
pub fn btfly_status(layout: &Layout) -> Value {
    match btfly_system_raw(layout, true, 2000) {
        Ok(body) => {
            let mut out = json!({"reachable": true});
            let version = body
                .get("version")
                .or_else(|| body.get("daemon").and_then(|d| d.get("version")));
            if let Some(v) = version {
                out["version"] = v.clone();
            }
            if let Some(d) = body.get("docker") {
                out["docker"] = d.clone();
            }
            let mg = body
                .get("modelGateway")
                .or_else(|| body.get("model_gateway"));
            if let Some(mg) = mg {
                let models = mg
                    .get("models")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                let configured = mg
                    .get("configured")
                    .and_then(Value::as_bool)
                    .unwrap_or(models > 0);
                out["modelGateway"] = json!({"configured": configured, "models": models});
            }
            out
        }
        Err(e) => json!({"reachable": false, "error": e}),
    }
}

pub fn btfly_model_profile(system: &Value) -> Option<String> {
    let mg = system
        .get("modelGateway")
        .or_else(|| system.get("model_gateway"))?;
    let first = mg.get("models")?.as_array()?.first()?;
    for key in ["modelId", "id", "model", "name"] {
        if let Some(s) = first.get(key).and_then(Value::as_str).map(str::trim)
            && !s.is_empty()
        {
            return Some(s.to_string());
        }
    }
    None
}

pub fn btfly_start(layout: &Layout) -> Result<Value, String> {
    if btfly_system_raw(layout, true, 1500).is_ok() {
        return Ok(json!({"started": false, "already": true, "summary": "BTFLy 已在运行"}));
    }
    let exe = btfly_root(layout)
        .join("application")
        .join("ctfagent-daemon.exe");
    if !exe.is_file() {
        return Err("未找到 BTFLy 守护程序，请检查安装目录".into());
    }
    let data_dir = btfly_data_dir(layout);
    let env_file = btfly_root(layout).join("config").join(".env");
    let mut cmd = Command::new(&exe);
    cmd.env("CTF_AGENT_DATA_DIR", &data_dir)
        .env("CTF_AGENT_ENV_FILE", &env_file);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    hide(&mut cmd);
    cmd.spawn()
        .map_err(|_| "无法启动 BTFLy 守护程序".to_string())?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        if btfly_system_raw(layout, true, 600).is_ok() {
            return Ok(json!({"started": true, "already": false, "summary": "BTFLy 已启动"}));
        }
    }
    Err("BTFLy 启动超时，请稍后重试".into())
}

fn valid_btfly_task_id(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= 64
        && task_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn btfly_task_action(layout: &Layout, task_id: &str, what: &str) -> Result<Value, String> {
    if !valid_btfly_task_id(task_id) {
        return Err("BTFLy 任务编号无效".into());
    }
    btfly_post_empty(layout, &format!("/api/tasks/{task_id}/{what}"))
}

pub fn btfly_abort(layout: &Layout, task_id: &str) -> Result<Value, String> {
    btfly_task_action(layout, task_id, "abort")
}

pub fn btfly_pause(layout: &Layout, task_id: &str) -> Result<Value, String> {
    btfly_task_action(layout, task_id, "pause")
}

pub fn btfly_resume(layout: &Layout, task_id: &str) -> Result<Value, String> {
    btfly_task_action(layout, task_id, "resume")
}

pub fn btfly_tasks(layout: &Layout) -> Result<Value, String> {
    // BTFLy 1.3.1 在没有任何任务时 /api/tasks 返回 JSON null；归一化为空数组，
    // 否则统一状态栏会把在线守护进程误判为“任务列表不可读/unknown”。
    let value = btfly_get(layout, "/api/tasks")?;
    if value.is_null() {
        Ok(Value::Array(vec![]))
    } else {
        Ok(value)
    }
}

/// POST /api/daemon/shutdown：请求守护进程自行退出（任务中止与兜底清理由调用方负责）。
pub fn btfly_shutdown(layout: &Layout) -> Result<Value, String> {
    btfly_post_empty(layout, "/api/daemon/shutdown")
}

fn parse_process_json(stdout: &str, context: &str) -> Result<Vec<Value>, String> {
    let trimmed = stdout.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Err(format!("{context}：PowerShell 未返回结果"));
    }
    parse_process_rows(trimmed).map_err(|e| format!("{context}：{e}"))
}

fn ps_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn btfly_app_dir_prefix(layout: &Layout) -> String {
    let dir = layout.install_root().join("03-BTFly").join("application");
    let raw = dir.to_string_lossy().replace('/', "\\");
    let raw = raw.trim_start_matches(r"\\?\").to_lowercase();
    let mut out = raw;
    if !out.ends_with('\\') {
        out.push('\\');
    }
    out
}

/// 列出 `ExecutablePath` 指向 `03-BTFly\application\CTF-BTFly.exe` 的桌面端进程（只读）。
pub fn btfly_desktop_processes(_layout: &Layout) -> Result<Vec<Value>, String> {
    let script = r#"$ErrorActionPreference = 'SilentlyContinue'
$selfId = $PID
$items = @(Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $selfId -and $_.ExecutablePath -like '*\03-BTFly\application\CTF-BTFly.exe' } | Select-Object ProcessId,Name)
if ($items.Count -eq 0) { '[]' } else { $items | ConvertTo-Json -Compress }"#;
    let stdout = run_powershell(script)?;
    parse_process_json(&stdout, "无法解析 BTFLy 桌面进程列表")
}

fn btfly_installed_script(layout: &Layout, kill: bool) -> String {
    let mut s = String::new();
    s.push_str("$ErrorActionPreference = 'SilentlyContinue'\n");
    s.push_str(&format!("$selfId = {}\n", std::process::id()));
    s.push_str(&format!(
        "$prefix = {}\n",
        ps_single_quote(&btfly_app_dir_prefix(layout))
    ));
    s.push_str("$names = @('ctfagent-daemon.exe','ctf-btfly.exe')\n");
    s.push_str("$out = @()\n");
    s.push_str("Get-CimInstance Win32_Process | ForEach-Object {\n");
    s.push_str("  $procId = [int]$_.ProcessId\n");
    s.push_str("  if ($procId -eq $PID -or $procId -eq $selfId) { return }\n");
    s.push_str("  $exe = ''\n");
    s.push_str("  if ($_.ExecutablePath) { $exe = $_.ExecutablePath.ToString().Replace('/', '\\').ToLowerInvariant() }\n");
    s.push_str("  $name = ''\n");
    s.push_str("  if ($_.Name) { $name = $_.Name.ToString().ToLowerInvariant() }\n");
    s.push_str("  if ($exe.StartsWith($prefix) -and ($names -contains $name)) {\n");
    if kill {
        s.push_str("    try {\n");
        s.push_str("      Stop-Process -Id $procId -Force -ErrorAction Stop\n");
        s.push_str("      $out += [pscustomobject]@{ ProcessId = $procId; Name = $name }\n");
        s.push_str("    } catch {}\n");
    } else {
        s.push_str("    $out += [pscustomobject]@{ ProcessId = $procId; Name = $name }\n");
    }
    s.push_str("  }\n");
    s.push_str("}\n");
    s.push_str("if ($out.Count -eq 0) { '[]' } else { $out | ConvertTo-Json -Compress }\n");
    s
}

/// 列出仅属于本安装目录 `03-BTFly\application\` 的 BTFLy 守护进程与桌面端进程（只读）。
pub fn btfly_installed_processes(layout: &Layout) -> Result<Vec<Value>, String> {
    let script = btfly_installed_script(layout, false);
    let stdout = run_powershell(&script)?;
    parse_process_json(&stdout, "无法解析 BTFLy 进程列表")
}

/// 结束仅属于本安装目录 `03-BTFly\application\` 的 ctfagent-daemon.exe 与 CTF-BTFly.exe（不触碰其它进程）。
pub fn btfly_stop_processes(layout: &Layout) -> Result<Value, String> {
    let script = btfly_installed_script(layout, true);
    let stdout = run_powershell(&script)?;
    let rows = parse_process_json(&stdout, "无法解析 BTFLy 进程终止结果")?;
    Ok(json!({"stopped": rows.len(), "processes": rows}))
}

/// 请求启动 BTFLy 桌面端：经 `03-BTFly\启动BTFLy.cmd` 用 `cmd /C start` 非阻塞拉起（桌面端会自行拉起守护进程）。
pub fn btfly_start_gui(layout: &Layout) -> Result<Value, String> {
    let script = btfly_root(layout).join("启动BTFLy.cmd");
    if !script.is_file() {
        return Err("未找到 BTFLy 启动脚本".into());
    }
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", &script.to_string_lossy()]);
    hide(&mut cmd);
    cmd.spawn()
        .map_err(|_| "无法请求启动 BTFLy 桌面端".to_string())?;
    Ok(json!({"requested": true, "summary": "已请求启动 BTFLy 桌面端"}))
}

// ---------------------------------------------------------------------------
// 蜂群
// ---------------------------------------------------------------------------

pub(crate) fn run_powershell(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .output()
        .map_err(|_| "无法调用 PowerShell".to_string())?;
    if !out.status.success() {
        return Err("PowerShell 执行失败".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub(crate) fn parse_process_rows(text: &str) -> Result<Vec<Value>, String> {
    let trimmed = text.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Ok(vec![]);
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|_| "无法解析蜂群进程列表".to_string())?;
    let raw_rows = match value {
        Value::Array(items) => items,
        Value::Object(_) => vec![value],
        _ => vec![],
    };
    let mut rows = vec![];
    for row in raw_rows {
        let pid = row.get("ProcessId").and_then(Value::as_u64).or_else(|| {
            row.get("ProcessId")
                .and_then(Value::as_str)
                .and_then(|s| s.trim().parse::<u64>().ok())
        });
        let name = row
            .get("Name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(pid) = pid {
            rows.push(json!({"pid": pid, "name": name}));
        }
    }
    Ok(rows)
}

pub fn swarm_status() -> Result<Value, String> {
    let script = r#"$selfId = $PID; $items = @(Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $selfId -and ($_.ExecutablePath -like '*\01-Swarm\extension\*' -or $_.CommandLine -like '*启动蜂群.cmd*') } | Select-Object ProcessId,Name); if ($items.Count -eq 0) { '[]' } else { $items | ConvertTo-Json -Compress }"#;
    let stdout = run_powershell(script)?;
    let processes = parse_process_rows(&stdout)?;
    Ok(json!({"running": processes.len(), "processes": processes}))
}

pub fn swarm_send_message(port: u16, text: &str) -> Result<Value, String> {
    if !(1..=65535).contains(&port) {
        return Err("蜂群消息端口无效".into());
    }
    if text.trim().is_empty() || text.chars().count() > 2000 {
        return Err("消息需为 1–2000 个字符".into());
    }
    let body = json!({"message": text}).to_string();
    let url = format!("http://127.0.0.1:{port}/msg");
    let headers = [("Content-Type", "application/json")];
    let reply = ccb_win_platform::http("POST", &url, &headers, Some(body.as_bytes()), 5000)
        .map_err(|_| "蜂群协调器未运行或端口不对".to_string())?;
    if !(200..=299).contains(&reply.status) {
        return Err(format!("蜂群协调器返回错误（HTTP {}）", reply.status));
    }
    if reply.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({"queued": true}));
    }
    Ok(serde_json::from_slice(&reply.body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&reply.body).to_string())))
}

pub fn swarm_start(layout: &Layout, mode: &str) -> Result<Value, String> {
    let mode = if mode.trim().is_empty() {
        "solve"
    } else {
        mode.trim()
    };
    if mode.len() > 24
        || !mode
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("蜂群启动模式无效".into());
    }
    let script = layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("启动蜂群.cmd");
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", &script.to_string_lossy(), mode]);
    hide(&mut cmd);
    cmd.spawn().map_err(|_| "无法请求启动蜂群".to_string())?;
    Ok(json!({"requested": true, "mode": mode, "summary": format!("已请求启动蜂群（{mode}）")}))
}

pub fn swarm_stop() -> Result<Value, String> {
    let script = r#"$selfId = $PID
$targets = @(Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $selfId -and ($_.ExecutablePath -like '*\01-Swarm\extension\*' -or $_.CommandLine -like '*启动蜂群.cmd*') })
$count = 0
foreach ($p in $targets) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction Stop; $count++ } catch {} }
Write-Output $count"#;
    let stdout = run_powershell(script)?;
    let text = stdout.trim();
    let stopped = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| line.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Ok(json!({"stopped": stopped}))
}
