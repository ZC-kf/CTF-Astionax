use super::{R, folder, show};
use ccb_capture::{Config, Monitor, Status, now};
use serde_json::{Value, json};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

const TEST_CLIP_SECONDS: u32 = 5;
const TEST_CLIP_SUBDIR: &str = "测试短片";
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;

#[derive(Default)]
struct Panel {
    encoder: Option<(PathBuf, String)>,
    destination: Option<PathBuf>,
    last: Option<Status>,
    busy: bool,
    stop: Arc<AtomicBool>,
    error: Option<String>,
    cameras: Option<Vec<String>>,
    camera_error: Option<String>,
    /// 独立测试短片录制中（写入 `<保存目录>/测试短片/`，不进入正式录像分段）。
    test_running: bool,
    test_state: Option<String>,
    test_elapsed_ms: u64,
    test_clip: Option<Value>,
    test_error: Option<String>,
    /// ffplay 实时预览子进程（独立预览窗口，关闭窗口或录制/测试前会被回收）。
    preview: Vec<Child>,
    preview_error: Option<String>,
}
type Shared = Arc<Mutex<Panel>>;

/// 测试短片独立子目录：与正式录像 `CCB-recording-*` 分段目录隔离，避免污染正式录像。
fn test_clip_root(destination: &Path) -> PathBuf {
    destination.join(TEST_CLIP_SUBDIR)
}

/// 只使用所选 FFmpeg 同目录下自带的 ffplay.exe；不存在时明确提示而不报错崩溃。
fn ffplay_for(ffmpeg: &Path) -> Option<PathBuf> {
    let candidate = ffmpeg.with_file_name("ffplay.exe");
    candidate.is_file().then_some(candidate)
}

/// 实时预览与测试短片的 ffplay 参数：屏幕（gdigrab）与摄像头（dshow）各开一个独立窗口。
fn preview_plan(
    ffmpeg: &Path,
    monitor: &Monitor,
    camera: &str,
) -> std::result::Result<(PathBuf, Vec<Vec<String>>), String> {
    let ffplay = ffplay_for(ffmpeg).ok_or_else(|| {
        "所选的 FFmpeg 目录中未找到 ffplay.exe：仅支持包含 ffplay 的完整 FFmpeg 构建；仍可录制 5 秒测试短片确认画面"
            .to_string()
    })?;
    let screen_args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-nostats".into(),
        "-an".into(),
        "-sn".into(),
        "-window_title".into(),
        format!("CCB 屏幕预览 · {}", monitor.name),
        "-f".into(),
        "gdigrab".into(),
        "-framerate".into(),
        "15".into(),
        "-offset_x".into(),
        monitor.x.to_string(),
        "-offset_y".into(),
        monitor.y.to_string(),
        "-video_size".into(),
        format!("{}x{}", monitor.width, monitor.height),
        "-i".into(),
        "desktop".into(),
    ];
    let camera_args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-nostats".into(),
        "-an".into(),
        "-sn".into(),
        "-window_title".into(),
        "CCB 摄像头预览".into(),
        "-f".into(),
        "dshow".into(),
        "-framerate".into(),
        "15".into(),
        "-video_size".into(),
        "640x480".into(),
        "-i".into(),
        format!("video={camera}"),
    ];
    Ok((ffplay, vec![screen_args, camera_args]))
}

fn stop_preview_children(children: &mut Vec<Child>) {
    for mut child in children.drain(..) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn reap_preview(children: &mut Vec<Child>) {
    children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
}

fn open_test_clip_path(path: &Path) -> bool {
    Command::new("explorer.exe")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// 收集测试短片目录中的屏幕/摄像头 mkv 文件（只读元数据，不改动文件）。
fn collect_test_clip_files(
    record_dir: &Path,
) -> (Vec<String>, Option<String>, Option<String>, u64) {
    let mut files = Vec::new();
    let mut screen = None;
    let mut camera = None;
    let mut bytes = 0u64;
    let mut scan = |dir: &Path, prefix: &str, slot: &mut Option<String>| {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if p.is_file() && name.starts_with(prefix) && name.ends_with(".mkv") {
                let size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                bytes += size;
                if slot.is_none() {
                    *slot = Some(p.to_string_lossy().to_string());
                }
                files.push(p.to_string_lossy().to_string());
            }
        }
    };
    scan(record_dir, "segment-", &mut screen);
    scan(&record_dir.join("camera"), "camera-", &mut camera);
    (files, screen, camera, bytes)
}

fn start_preview(app: &AppHandle, shared: &Shared, screen: &str, camera: &str) -> R<()> {
    let ffmpeg = {
        let mut s = shared.lock().map_err(|_| "状态异常")?;
        if s.busy || s.test_running {
            return Err("当前正在录制或生成测试短片，不能开始实时预览".into());
        }
        let (exe, _) = s.encoder.clone().ok_or("先选择可信 FFmpeg")?;
        if camera.is_empty() {
            return Err("请选择前置摄像头后再开始实时预览".into());
        }
        if s.cameras.is_none() {
            refresh_cameras(&mut s);
        }
        let cameras = s.cameras.clone().unwrap_or_default();
        if cameras.is_empty() {
            return Err("未检测到摄像头：请确认电脑前置摄像头已连接，并允许应用使用摄像头".into());
        }
        if !cameras.iter().any(|v| v == camera) {
            return Err("所选摄像头已不可用，请刷新设备后重选".into());
        }
        stop_preview_children(&mut s.preview);
        s.preview_error = None;
        exe
    };
    let monitor = monitors(app)?
        .into_iter()
        .find(|v| screen_id(v) == screen)
        .ok_or("显示器已变化，请重新选择")?;
    let (ffplay, args_list) = match preview_plan(&ffmpeg, &monitor, camera) {
        Ok(plan) => plan,
        Err(hint) => {
            if let Ok(mut s) = shared.lock() {
                s.preview_error = Some(hint);
            }
            return Ok(());
        }
    };
    let mut spawned = Vec::new();
    let mut failures = Vec::new();
    for args in args_list {
        let mut cmd = Command::new(&ffplay);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW_FLAG);
        match cmd.spawn() {
            Ok(child) => spawned.push(child),
            Err(e) => failures.push(e.to_string()),
        }
    }
    let mut s = shared.lock().map_err(|_| "状态异常")?;
    if spawned.is_empty() {
        s.preview_error = Some(format!("无法启动 ffplay 实时预览：{}", failures.join("；")));
        return Ok(());
    }
    s.preview = spawned;
    s.preview_error = if failures.is_empty() {
        None
    } else {
        Some(format!("部分预览窗口启动失败：{}", failures.join("；")))
    };
    Ok(())
}

fn start_test_clip(app: &AppHandle, shared: &Shared, screen: &str, camera: &str) -> R<()> {
    let (ffmpeg, sha, destination) = {
        let mut s = shared.lock().map_err(|_| "状态异常")?;
        if s.busy || s.test_running {
            return Err("当前正在录制或生成测试短片，请稍候".into());
        }
        let (exe, hash) = s.encoder.clone().ok_or("先选择可信 FFmpeg")?;
        let destination = s.destination.clone().ok_or("先选择保存目录")?;
        if camera.is_empty() {
            return Err("请选择前置摄像头后再录制测试短片".into());
        }
        if s.cameras.is_none() {
            refresh_cameras(&mut s);
        }
        let cameras = s.cameras.clone().unwrap_or_default();
        if cameras.is_empty() {
            return Err("未检测到摄像头：请确认电脑前置摄像头已连接，并允许应用使用摄像头".into());
        }
        if !cameras.iter().any(|v| v == camera) {
            return Err("所选摄像头已不可用，请刷新设备后重选".into());
        }
        stop_preview_children(&mut s.preview);
        s.preview_error = None;
        s.test_running = true;
        s.test_state = Some("starting".into());
        s.test_elapsed_ms = 0;
        s.test_error = None;
        (exe, hash, destination)
    };
    let fail = |shared: &Shared, msg: String| -> R<()> {
        if let Ok(mut s) = shared.lock() {
            s.test_running = false;
            s.test_state = None;
            s.test_elapsed_ms = 0;
            s.test_error = Some(msg.clone());
        }
        Err(msg)
    };
    let monitor = match monitors(app).and_then(|list| {
        list.into_iter()
            .find(|v| screen_id(v) == screen)
            .ok_or_else(|| "显示器已变化，请重新选择".to_string())
    }) {
        Ok(m) => m,
        Err(e) => return fail(shared, e),
    };
    let root = test_clip_root(&destination);
    if let Err(e) = fs::create_dir_all(&root) {
        return fail(
            shared,
            format!("无法创建测试短片目录 {}：{e}", root.display()),
        );
    }
    match ccb_capture::free_space(&root) {
        Ok(free) if free < 512 * 1024 * 1024 => {
            return fail(shared, "可用空间不足 512 MiB，请更换目录".to_string());
        }
        Err(e) => return fail(shared, format!("无法读取保存目录可用空间：{e}")),
        Ok(_) => {}
    }
    let config = Config {
        ffmpeg,
        executable_sha256: sha,
        destination: root.clone(),
        monitor,
        seconds: TEST_CLIP_SECONDS,
        camera: Some(ccb_capture::CameraConfig {
            name: camera.to_string(),
            width: 640,
            height: 480,
            fps: 15,
        }),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let result = ccb_capture::record(config, stop, |status| {
        if let Ok(mut s) = shared.lock() {
            s.test_state = Some(status.state.clone());
            s.test_elapsed_ms = status.elapsed_ms;
        }
        None
    });
    let mut s = shared.lock().map_err(|_| "状态异常")?;
    s.test_running = false;
    s.test_state = None;
    s.test_elapsed_ms = 0;
    match result {
        Ok(status) => {
            let record_dir = if status.directory.as_os_str().is_empty() {
                root.clone()
            } else {
                status.directory.clone()
            };
            let (files, screen_file, camera_file, bytes) = collect_test_clip_files(&record_dir);
            if files.is_empty() || bytes == 0 {
                let msg = format!(
                    "测试短片未生成有效文件（目录 {}）：请检查 FFmpeg 与摄像头后重试",
                    record_dir.display()
                );
                s.test_error = Some(msg.clone());
                return Err(msg);
            }
            let open_target = screen_file
                .as_deref()
                .or(camera_file.as_deref())
                .map(PathBuf::from)
                .unwrap_or_else(|| record_dir.clone());
            let opened = open_test_clip_path(&open_target);
            s.test_clip = Some(json!({
                "directory": record_dir.to_string_lossy(),
                "files": files,
                "screen_file": screen_file,
                "camera_file": camera_file,
                "bytes": bytes,
                "seconds": TEST_CLIP_SECONDS,
                "elapsed_ms": status.elapsed_ms,
                "generated_ms": now(),
                "opened": opened,
                "warnings": status.warnings,
            }));
            s.test_error = None;
            Ok(())
        }
        Err(e) => {
            let msg = format!("测试短片录制失败：{e}");
            s.test_error = Some(msg.clone());
            Err(msg)
        }
    }
}
fn refresh_cameras(panel: &mut Panel) {
    let Some((ffmpeg, sha)) = panel.encoder.as_ref() else {
        return;
    };
    match ccb_capture::list_cameras(ffmpeg, sha) {
        Ok(list) => {
            panel.cameras = Some(list);
            panel.camera_error = None;
        }
        Err(e) => {
            panel.cameras = Some(vec![]);
            panel.camera_error = Some(e.to_string());
        }
    }
}
fn status_needs_review(status: Option<&Status>) -> bool {
    status.is_none_or(|v| {
        v.state != "stopped"
            || !v.warnings.is_empty()
            || v.camera_state.as_deref().is_some_and(|c| c != "stopped")
    })
}
fn control_dir() -> R<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("缺少 LOCALAPPDATA")?)
        .join("CCB-ZC")
        .join("recorder");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}
/// 中控台托盘「保存并关闭」通过该信号文件请求录像面板自行停止并封段。
pub(super) fn request_stop() -> R<()> {
    let dir = control_dir()?;
    fs::write(dir.join("stop.request"), b"").map_err(|e| e.to_string())
}
fn check_stop_signal(dir: &Path, shared: &Shared) {
    let signal = dir.join("stop.request");
    if signal.try_exists().unwrap_or(false) {
        let _ = fs::remove_file(&signal);
        if let Ok(panel) = shared.lock() {
            panel.stop.store(true, Ordering::Release);
        }
    }
}
fn write_signal(dir: &Path, phase: &str, warning: bool, remaining: Option<u32>) -> R<()> {
    let tmp = dir.join(format!("health-{}.partial", std::process::id()));
    fs::write(
        &tmp,
        json!({"at":now(),"state":phase,"warning":warning,"remaining_seconds":remaining})
            .to_string(),
    )
    .map_err(|e| e.to_string())?;
    fs::rename(tmp, dir.join("health.json")).map_err(|e| e.to_string())
}
pub(super) fn health() -> R<Value> {
    let path = control_dir()?.join("health.json");
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(json!({"state":"idle"}));
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(4097).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > 4096 {
        return Err("录像状态记录过大".into());
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(project_health(&v, now()))
}
fn project_health(v: &Value, time: u64) -> Value {
    let Some(phase @ ("waiting" | "recording" | "finishing" | "review" | "stopped")) =
        v["state"].as_str()
    else {
        return json!({"state":"unknown","warning":true});
    };
    let active = matches!(phase, "waiting" | "recording" | "finishing");
    if active && v["at"].as_u64().is_none_or(|t| time.abs_diff(t) > 7000) {
        return json!({"state":"lost","warning":true});
    }
    let remaining = v["remaining_seconds"]
        .as_u64()
        .filter(|s| phase == "recording" && (1..=300).contains(s));
    json!({"state":phase,"warning":phase=="review" || v["warning"]!=false,"remaining_seconds":remaining})
}
fn monitors(app: &AppHandle) -> R<Vec<Monitor>> {
    Ok(app
        .available_monitors()
        .map_err(|e| e.to_string())?
        .iter()
        .enumerate()
        .map(|(i, m)| Monitor {
            name: m
                .name()
                .cloned()
                .unwrap_or_else(|| format!("显示器 {}", i + 1)),
            x: m.position().x,
            y: m.position().y,
            width: m.size().width,
            height: m.size().height,
        })
        .collect())
}
fn screen_id(m: &Monitor) -> String {
    format!("{} @ {},{} · {}×{}", m.name, m.x, m.y, m.width, m.height)
}
fn local_path(path: &Path) -> R<()> {
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("仅使用本机磁盘".into());
    }
    Ok(())
}
fn start(app: &AppHandle, shared: &Shared, screen: &str, minutes: u32, camera: &str) -> R<()> {
    if !(1..=1440).contains(&minutes) {
        return Err("请选择 1 到 1440 分钟".into());
    }
    let (ffmpeg, sha, destination) = {
        let mut s = shared.lock().map_err(|_| "录制状态异常")?;
        if s.busy || s.test_running {
            return Err("当前录制仍在运行".into());
        }
        let (exe, hash) = s.encoder.clone().ok_or("先选择可信 FFmpeg")?;
        let destination = s.destination.clone().ok_or("先选择保存目录")?;
        if camera.is_empty() {
            return Err("请选择前置摄像头后再开始录像".into());
        }
        if s.cameras.is_none() {
            refresh_cameras(&mut s);
        }
        let cameras = s.cameras.clone().unwrap_or_default();
        if cameras.is_empty() {
            return Err("未检测到摄像头：请确认电脑前置摄像头已连接，并允许应用使用摄像头".into());
        }
        if !cameras.iter().any(|v| v == camera) {
            return Err("所选摄像头已不可用，请刷新设备后重选".into());
        }
        (exe, hash, destination)
    };
    if ccb_capture::free_space(&destination).map_err(|e| e.to_string())? < 512 * 1024 * 1024 {
        return Err("可用空间不足 512 MiB，请更换目录".into());
    }
    let consent=app.dialog().message(format!("即将同时录制以下显示器的全部画面与前置摄像头画面，可能包含私人信息。不录制麦克风（无音频）。\n\n屏幕：{screen}\n摄像头：{camera}\n授权上限 {minutes} 分钟，每小时封段。\n保存目录 {}\n将执行 {}\nSHA-256 {sha}\n\n关闭 CTF-Astionax中枢 不会停止录像。仅在信任此程序并同意采集时继续。",destination.display(),ffmpeg.display()))
        .title("确认屏幕与摄像头录制授权").kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::OkCancelCustom("同意并开始录制".into(),"取消".into())).blocking_show();
    if !consent {
        return Ok(());
    }
    let monitor = monitors(app)?
        .into_iter()
        .find(|v| screen_id(v) == screen)
        .ok_or("显示器已变化，请重新选择")?;
    let dir = control_dir()?;
    let mut lock = shared.lock().map_err(|_| "录制状态异常")?;
    if lock.busy || lock.test_running {
        return Err("重复启动已拒绝".into());
    }
    stop_preview_children(&mut lock.preview);
    lock.preview_error = None;
    write_signal(&dir, "waiting", false, None)?;
    lock.busy = true;
    lock.last = None;
    lock.error = None;
    let stop = Arc::new(AtomicBool::new(false));
    lock.stop = stop.clone();
    drop(lock);
    let screen = screen.to_string();
    let camera = camera.to_string();
    let shared = shared.clone();
    let app = app.clone();
    let config = Config {
        ffmpeg,
        executable_sha256: sha,
        destination,
        monitor,
        seconds: minutes * 60,
        camera: Some(ccb_capture::CameraConfig {
            name: camera,
            width: 640,
            height: 480,
            fps: 15,
        }),
    };
    thread::spawn(move || {
        let mut previous = 0;
        let mut expiry_notified = false;
        let mut notified = false;
        let result = ccb_capture::record(config, stop, |status| {
            if let Ok(mut s) = shared.lock() {
                s.last = Some(status.clone());
            }
            if matches!(status.state.as_str(), "stopped" | "review") {
                return None;
            }
            if now().abs_diff(previous) > 1000 {
                previous = now();
                let mut failure =
                    if !monitors(&app).is_ok_and(|v| v.iter().any(|m| screen_id(m) == screen)) {
                        Some("显示器发生变化，已请求停止并封段。请检查画面缺口。")
                    } else {
                        None
                    };
                let camera_failure = status.camera_state.as_deref() == Some("failed");
                let warning = !status.warnings.is_empty()
                    || failure.is_some()
                    || status.space_risk
                    || camera_failure;
                let remaining = (status.ending_soon && status.state == "recording")
                    .then_some(status.remaining_seconds);
                if write_signal(&dir, &status.state, warning, remaining).is_err() {
                    failure.get_or_insert("录制状态写入失败，已请求停止并封段。");
                }
                if ((warning || failure.is_some()) && !notified)
                    || (remaining.is_some() && !expiry_notified)
                {
                    show(&app);
                    notified |= warning || failure.is_some();
                    expiry_notified |= remaining.is_some();
                }
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_title(&format!(
                        "{} · {} 秒 · CCB 录像",
                        match status.state.as_str() {
                            "recording" if camera_failure => "● 摄像头失败 · 屏幕录制中",
                            "recording" => "● 录制中",
                            "finishing" => "正在封段",
                            _ => "等待首帧",
                        },
                        status.elapsed_ms / 1000
                    ));
                }
                return failure;
            }
            None
        });
        let mut review = true;
        if let Ok(mut s) = shared.lock() {
            s.busy = false;
            if let Err(e) = result {
                s.error = Some(e.to_string());
            }
            review = s.error.is_some() || status_needs_review(s.last.as_ref());
            if write_signal(
                &dir,
                if review { "review" } else { "stopped" },
                review,
                None,
            )
            .is_err()
            {
                review = true;
                let message = s.error.get_or_insert_with(String::new);
                message.push_str(" 最终录制状态写入失败，请核验会话目录。");
            }
        }
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.set_title(if review {
                "CCB 录像 · 需要复核"
            } else {
                "CCB 录像 · 已结束"
            });
        }
        show(&app);
    });
    Ok(())
}

fn operate(app: &AppHandle, op: &str, screen: &str, minutes: u32, camera: &str) -> R<Value> {
    let shared = app.state::<Shared>();
    match op {
        "status" => {
            let mut state = shared.lock().map_err(|_| "状态异常")?;
            reap_preview(&mut state.preview);
            if !state.busy
                && !state.test_running
                && state.encoder.is_some()
                && state.cameras.is_none()
            {
                refresh_cameras(&mut state);
            }
        }
        "cameras" => {
            let mut state = shared.lock().map_err(|_| "状态异常")?;
            if !state.busy && !state.test_running {
                if state.encoder.is_some() {
                    refresh_cameras(&mut state);
                } else {
                    state.cameras = Some(vec![]);
                    state.camera_error = None;
                }
            }
        }
        "start" => start(app, &shared, screen, minutes, camera)?,
        "stop" => shared
            .lock()
            .map_err(|_| "状态异常")?
            .stop
            .store(true, Ordering::Release),
        "preview_start" => start_preview(app, &shared, screen, camera)?,
        "preview_stop" => {
            let mut state = shared.lock().map_err(|_| "状态异常")?;
            stop_preview_children(&mut state.preview);
            state.preview_error = None;
        }
        "test_clip" => start_test_clip(app, &shared, screen, camera)?,
        "open_test_clip" => {
            let target = {
                let state = shared.lock().map_err(|_| "状态异常")?;
                let Some(clip) = state.test_clip.as_ref() else {
                    return Err("尚未生成测试短片，请先录制 5 秒测试短片".into());
                };
                clip["screen_file"]
                    .as_str()
                    .or_else(|| clip["camera_file"].as_str())
                    .or_else(|| clip["directory"].as_str())
                    .map(str::to_string)
                    .ok_or("测试短片记录缺少文件路径")?
            };
            let path = PathBuf::from(&target);
            if !path.exists() {
                return Err(format!("测试短片文件已不存在：{target}"));
            }
            let opened = open_test_clip_path(&path);
            if let Ok(mut state) = shared.lock()
                && let Some(clip) = state.test_clip.as_mut()
            {
                clip["opened"] = json!(opened);
            }
        }
        "audit" => {
            let Some(p) = folder(
                app.dialog()
                    .file()
                    .set_title("选择录像会话目录")
                    .blocking_pick_folder(),
            )?
            else {
                return Ok(Value::Null);
            };
            local_path(&p)?;
            return ccb_capture::audit(&p).map_err(|e| e.to_string());
        }
        "encoder" | "destination" => {
            let file = app.dialog().file();
            let picked = if op == "encoder" {
                file.set_title("选择可信任的 ffmpeg.exe")
                    .add_filter("FFmpeg", &["exe"])
                    .blocking_pick_file()
            } else {
                file.set_title("选择工作区之外的录像保存目录")
                    .blocking_pick_folder()
            };
            if let Some(p) = folder(picked)? {
                local_path(&p)?;
                let path = p.canonicalize().map_err(|e| e.to_string())?;
                local_path(&path)?;
                let mut state = shared.lock().map_err(|_| "状态异常")?;
                if state.busy {
                    return Err("录制中不能更改设备配置".into());
                }
                if op == "encoder" {
                    if path
                        .file_name()
                        .is_none_or(|n| !n.eq_ignore_ascii_case("ffmpeg.exe"))
                    {
                        return Err("请选择 ffmpeg.exe".into());
                    }
                    let h = ccb_capture::hash(&path).map_err(|e| e.to_string())?.0;
                    state.encoder = Some((path, h));
                    state.cameras = None;
                    state.camera_error = None;
                    refresh_cameras(&mut state);
                } else {
                    state.destination = Some(path)
                }
            }
        }
        _ => return Err("无此录制操作".into()),
    }
    let screens: Vec<_> = monitors(app)?.iter().map(screen_id).collect();
    let mut s = shared.lock().map_err(|_| "状态异常")?;
    reap_preview(&mut s.preview);
    let free = s
        .destination
        .as_ref()
        .map(|dir| ccb_capture::free_space(dir).map_err(|e| e.to_string()));
    let (available, disk_error) = match free {
        Some(Ok(v)) => (Some(v), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    let preview_available = s
        .encoder
        .as_ref()
        .is_some_and(|(ffmpeg, _)| ffplay_for(ffmpeg).is_some());
    let test_dir = s
        .destination
        .as_ref()
        .map(|d| test_clip_root(d).to_string_lossy().to_string());
    Ok(
        json!({"available":available,"disk_error":disk_error,"encoder":s.encoder.as_ref().map(|v|&v.0),"destination":s.destination,"last":s.last,"busy":s.busy,"error":s.error,"screens":screens,"cameras":s.cameras.clone().unwrap_or_default(),"camera_error":s.camera_error.clone(),"test_running":s.test_running,"test_state":s.test_state,"test_elapsed_ms":s.test_elapsed_ms,"test_clip":s.test_clip,"test_error":s.test_error,"test_dir":test_dir,"preview_running":!s.preview.is_empty(),"preview_available":preview_available,"preview_error":s.preview_error}),
    )
}
#[tauri::command]
async fn recorder(
    app: AppHandle,
    op: String,
    screen: String,
    minutes: u32,
    camera: String,
) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || operate(&app, &op, &screen, minutes, &camera))
        .await
        .map_err(|e| e.to_string())?
}
pub fn run() {
    let mut ctx = tauri::generate_context!();
    ctx.config_mut().identifier = "local.ccb.recorder".to_owned();
    ctx.config_mut().app.windows.clear();
    let shared = Shared::default();
    {
        let shared = shared.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(500));
                if let Ok(dir) = control_dir() {
                    check_stop_signal(&dir, &shared);
                }
            }
        });
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_dialog::init())
        .manage(shared.clone())
        .invoke_handler(tauri::generate_handler![recorder])
        .setup(|app| {
            let dir = control_dir()?;
            let lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("panel.lock"))?;
            lock.try_lock()?;
            app.manage(lock);
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("CCB 录像")
            .inner_size(720., 720.)
            .min_inner_size(560., 520.)
            .initialization_script("window.__CCB_RECORDER__ = true;")
            .build()?;
            Ok(())
        })
        .on_window_event(move |w, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && let Ok(mut v) = shared.lock()
            {
                if v.busy || v.test_running {
                    let title = if v.test_running {
                        "正在生成测试短片 · 请稍候"
                    } else {
                        "录制仍在进行 · 请先停止并封段"
                    };
                    api.prevent_close();
                    let _ = w.set_title(title);
                } else {
                    stop_preview_children(&mut v.preview);
                }
            }
        })
        .run(ctx)
        .expect("录制窗口启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn health_rejects_expired_unknown_and_irrelevant_signals() {
        let mut event = json!({"state":"recording","at":10000,"remaining_seconds":55,"warning":false,"private":"ignored"});
        let fresh = project_health(&event, 17000);
        assert_eq!(
            fresh,
            json!({"state":"recording","remaining_seconds":55,"warning":false})
        );
        for time in [1, 17001] {
            assert_eq!(
                project_health(&event, time),
                json!({"state":"lost","warning":true})
            );
        }
        event["state"] = json!("stopped");
        assert_eq!(
            project_health(&event, 80000)["remaining_seconds"],
            Value::Null
        );
        event["state"] = json!("review");
        assert_eq!(project_health(&event, 10000)["warning"], true);
        event["state"] = json!("not-a-state");
        assert_eq!(
            project_health(&event, 10000),
            json!({"state":"unknown","warning":true})
        );
    }

    #[test]
    fn stop_signal_sets_stop_flag_and_removes_file() {
        let dir = std::env::temp_dir().join(format!(
            "ccb-recorder-stop-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let shared = Shared::default();
        let signal = dir.join("stop.request");
        fs::write(&signal, b"").unwrap();
        check_stop_signal(&dir, &shared);
        assert!(!signal.exists());
        assert!(shared.lock().unwrap().stop.load(Ordering::Acquire));
        check_stop_signal(&dir, &shared);
        assert!(!signal.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dual_status_and_failed_camera_need_review() {
        let mut s = Status::default();
        assert!(status_needs_review(None));
        s.state = "stopped".into();
        assert!(!status_needs_review(Some(&s)));
        s.camera_state = Some("stopped".into());
        assert!(!status_needs_review(Some(&s)));
        s.camera_state = Some("failed".into());
        assert!(status_needs_review(Some(&s)));
        s.camera_state = Some("stopped".into());
        s.warnings
            .push("摄像头录制中断：屏幕录像已保留，本次标记为待复核".into());
        assert!(status_needs_review(Some(&s)));
        s.warnings.clear();
        s.state = "review".into();
        assert!(status_needs_review(Some(&s)));
    }

    #[test]
    fn test_clip_destination_is_isolated_subdir() {
        let dest = Path::new(r"C:\recordings\2026");
        let root = test_clip_root(dest);
        assert_eq!(root, dest.join("测试短片"));
        assert_ne!(root, dest);
        assert_eq!(TEST_CLIP_SECONDS, 5);
        // 正式录像目录命名规则不受影响（仍是 CCB-recording-*，测试片只在子目录内）
        assert_eq!(
            dest.join(format!("CCB-recording-{}-{}", now(), 1))
                .parent()
                .unwrap(),
            dest
        );
    }

    #[test]
    fn preview_plan_requires_ffplay_and_targets_selected_devices() {
        let dir = std::env::temp_dir().join(format!(
            "ccb-recorder-preview-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ffmpeg = dir.join("ffmpeg.exe");
        fs::write(&ffmpeg, b"dummy").unwrap();
        let monitor = Monitor {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
            name: "DELL U2720Q".into(),
        };
        let hint = preview_plan(&ffmpeg, &monitor, "Integrated Camera").unwrap_err();
        assert!(hint.contains("ffplay.exe"), "{hint}");
        assert!(hint.contains("仅支持包含 ffplay"), "{hint}");

        let ffplay = dir.join("ffplay.exe");
        fs::write(&ffplay, b"dummy").unwrap();
        assert_eq!(ffplay_for(&ffmpeg), Some(ffplay.clone()));
        let (exe, plans) = preview_plan(&ffmpeg, &monitor, "Integrated Camera").unwrap();
        assert_eq!(exe, ffplay);
        assert_eq!(plans.len(), 2);
        let screen = &plans[0];
        assert!(screen.contains(&"gdigrab".to_string()));
        assert!(
            screen
                .windows(2)
                .any(|w| w[0] == "-offset_x" && w[1] == "-1920")
        );
        assert!(
            screen
                .windows(2)
                .any(|w| w[0] == "-video_size" && w[1] == "1920x1080")
        );
        assert!(screen.contains(&"desktop".to_string()));
        assert!(screen.iter().any(|a| a.contains("DELL U2720Q")));
        let camera = &plans[1];
        assert!(camera.contains(&"dshow".to_string()));
        assert!(camera.contains(&"video=Integrated Camera".to_string()));
        assert!(
            camera
                .windows(2)
                .any(|w| w[0] == "-video_size" && w[1] == "640x480")
        );
        assert!(camera.iter().any(|a| a.contains("CCB 摄像头预览")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_test_clip_files_picks_screen_and_camera_mkv_only() {
        let dir = std::env::temp_dir().join(format!(
            "ccb-recorder-clip-{}-{}",
            std::process::id(),
            now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("camera")).unwrap();
        fs::write(dir.join("segment-000000.mkv"), b"screen-a").unwrap();
        fs::write(dir.join("segment-000001.mkv"), b"screen-bb").unwrap();
        fs::write(dir.join("segments.csv"), b"segment-000000.mkv,0,1\n").unwrap();
        fs::write(dir.join("segment-000002.mkv.tmp"), b"ignore").unwrap();
        fs::write(dir.join("camera").join("camera-000000.mkv"), b"cam").unwrap();
        fs::write(dir.join("camera").join("camera.json"), b"{}").unwrap();
        let (files, screen, camera, bytes) = collect_test_clip_files(&dir);
        assert_eq!(files.len(), 3, "{files:?}");
        assert_eq!(bytes, 8 + 9 + 3);
        assert!(
            screen
                .unwrap()
                .replace('\\', "/")
                .ends_with("segment-000000.mkv")
        );
        assert!(
            camera
                .unwrap()
                .replace('\\', "/")
                .ends_with("camera/camera-000000.mkv")
        );
        assert!(
            !files
                .iter()
                .any(|f| f.ends_with("segments.csv") || f.ends_with(".tmp"))
        );
        // 不存在的目录返回空而不报错
        let (files, screen, camera, bytes) = collect_test_clip_files(&dir.join("missing"));
        assert!(files.is_empty() && screen.is_none() && camera.is_none() && bytes == 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_children_are_reaped_and_stoppable() {
        let spawn_ping = || {
            Command::new(r"C:\Windows\System32\ping.exe")
                .args(["-n", "30", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW_FLAG)
                .spawn()
                .unwrap()
        };
        let mut children = vec![spawn_ping()];
        reap_preview(&mut children);
        assert_eq!(children.len(), 1, "仍在运行的预览进程应保留");
        stop_preview_children(&mut children);
        assert!(children.is_empty());
        // 已退出进程在 reap 时被移除
        let mut exited = spawn_ping();
        let _ = exited.kill();
        let _ = exited.wait();
        let mut list = vec![exited];
        reap_preview(&mut list);
        assert!(list.is_empty());
    }
}
