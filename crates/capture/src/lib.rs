#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(test)]
mod interruption;
mod job;
mod progress;
mod reference;
mod segments;
pub use reference::reference;
pub use segments::audit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn regular(path: &Path, dir: bool) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.file_attributes() & 0x400 != 0 || if dir { !m.is_dir() } else { !m.is_file() } {
        return Err("不支持链接或特殊文件".into());
    }
    Ok(())
}
fn create(path: &Path, data: &impl Serialize) -> Result<()> {
    let mut f = File::create_new(path)?;
    let bytes = serde_json::to_vec_pretty(data)?;
    #[cfg(test)]
    interruption::before_write(path, &mut f, &bytes)?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    Ok(())
}
fn load<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    regular(p, false)?;
    const LIMIT: u64 = 1024 * 1024;
    let f = File::open(p)?;
    let len = f.metadata()?.len();
    if len > LIMIT {
        return Err("录像元数据过大".into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        return Err("录像元数据发生改变".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn hash(p: &Path) -> Result<(String, u64)> {
    regular(p, false)?;
    let mut f = File::open(p)?;
    let before = f.metadata()?;
    let mut hasher = Sha256::new();
    let mut chunk = [0u8; 65536];
    let mut count = 0;
    loop {
        let n = f.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
        count += n as u64;
    }
    if before.len() != count || before.modified()? != f.metadata()?.modified()? {
        return Err("文件仍在写入".into());
    }
    Ok((format!("{:x}", hasher.finalize()), count))
}

#[derive(Clone, Serialize)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub name: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct CameraConfig {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}
pub struct Config {
    pub ffmpeg: PathBuf,
    pub executable_sha256: String,
    pub destination: PathBuf,
    pub monitor: Monitor,
    pub seconds: u32,
    pub camera: Option<CameraConfig>,
}
enum Input {
    Screen,
    #[cfg(test)]
    Pattern,
    #[cfg(test)]
    Accelerated,
    #[cfg(test)]
    DualLavfi,
    #[cfg(test)]
    DualShortCamera,
    #[cfg(test)]
    DualFirstFrameFail,
}
#[derive(Default, Clone, Serialize)]
pub struct Status {
    pub directory: PathBuf,
    pub frames: u64,
    pub media_us: u64,
    pub sealed: usize,
    pub available: u64,
    pub written: u64,
    pub capacity_seconds: Option<u64>,
    pub space_risk: bool,
    pub writing: bool,
    pub elapsed_ms: u64,
    pub remaining_seconds: u32,
    pub ending_soon: bool,
    pub warnings: Vec<String>,
    pub started_ms: u64,
    pub state: String,
    pub camera_state: Option<String>,
    pub camera_frames: u64,
    pub camera_written: u64,
    pub camera_sealed: usize,
}
const RESERVE: u64 = 512 * 1024 * 1024;
pub fn free_space(path: &Path) -> Result<u64> {
    regular(path, true)?;
    if path.ancestors().any(|p| p.join(".ccb").exists()) {
        return Err("录像原片需保存在归档工作区外".into());
    }
    job::free(path)
}
#[derive(Default)]
struct Meter {
    last_growth: u64,
}
impl Meter {
    fn update(&mut self, s: &mut Status, bytes: u64, seconds: u32) {
        if bytes > s.written {
            self.last_growth = s.elapsed_ms;
        }
        s.written = bytes;
        s.writing = bytes > 0 && s.elapsed_ms.saturating_sub(self.last_growth) < 20000;
        s.capacity_seconds = if bytes > 0 && s.elapsed_ms >= 10000 {
            let millis = u128::from(s.available.saturating_sub(RESERVE)) * u128::from(s.elapsed_ms)
                / u128::from(bytes);
            Some(u64::try_from(millis / 1000).unwrap_or(u64::MAX))
        } else {
            None
        };
        s.space_risk = s
            .capacity_seconds
            .is_some_and(|v| v < u64::from(seconds).saturating_sub(s.elapsed_ms / 1000));
    }
}
impl Status {
    fn update_time(&mut self, limit: u32) {
        self.remaining_seconds = u64::from(limit).saturating_sub(self.elapsed_ms / 1000) as u32;
        self.ending_soon = (1..=(limit / 5).min(300)).contains(&self.remaining_seconds);
    }
    fn warning(&mut self, s: &str) {
        if !self.warnings.iter().any(|v| v == s) {
            self.warnings.push(s.into())
        }
    }
}
const CAMERA_OPEN_ERROR: &str =
    "摄像头无法打开：可能被其他程序占用或系统禁止访问（请关闭占用程序并检查隐私权限）";
const CAMERA_INTERRUPT_WARNING: &str = "摄像头录制中断：屏幕录像已保留，本次标记为待复核";

fn verify_encoder(ffmpeg: &Path, executable_sha256: &str) -> Result<()> {
    if ffmpeg
        .file_name()
        .is_none_or(|n| !n.eq_ignore_ascii_case("ffmpeg.exe"))
        || hash(ffmpeg)?.0 != executable_sha256
    {
        return Err("编码器已变更，请重新选择".into());
    }
    Ok(())
}

fn parse_camera_devices(output: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in output.lines() {
        let Some(open) = line.find('"') else {
            continue;
        };
        let rest = &line[open + 1..];
        let Some(close) = rest.find('"') else {
            continue;
        };
        let name = &rest[..close];
        let tail = &rest[close + 1..];
        if name.is_empty() || !tail.contains("(video)") || tail.contains("(none)") {
            continue;
        }
        if !names.iter().any(|v| v == name) {
            names.push(name.to_string());
        }
    }
    names
}

pub fn list_cameras(ffmpeg: &Path, executable_sha256: &str) -> Result<Vec<String>> {
    verify_encoder(ffmpeg, executable_sha256)?;
    let output = Command::new(ffmpeg)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ])
        .output()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(parse_camera_devices(&text))
}

fn dshow_input_args(camera: &CameraConfig) -> Vec<String> {
    vec![
        "-f".into(),
        "dshow".into(),
        "-framerate".into(),
        camera.fps.to_string(),
        "-video_size".into(),
        format!("{}x{}", camera.width, camera.height),
        "-i".into(),
        format!("video={}", camera.name),
    ]
}

fn camera_input_args(input: &Input, camera: &CameraConfig) -> Vec<String> {
    match input {
        Input::Screen => dshow_input_args(camera),
        #[cfg(test)]
        Input::DualLavfi => vec![
            "-re".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!(
                "testsrc2=size={}x{}:rate={}",
                camera.width, camera.height, camera.fps
            ),
        ],
        #[cfg(test)]
        Input::DualShortCamera => vec![
            "-re".into(),
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!(
                "testsrc2=size={}x{}:rate={}:duration=1",
                camera.width, camera.height, camera.fps
            ),
        ],
        #[cfg(test)]
        Input::DualFirstFrameFail => vec![
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "missing_camera_filter".into(),
        ],
        #[cfg(test)]
        Input::Pattern | Input::Accelerated => dshow_input_args(camera),
    }
}

fn probe_camera(ffmpeg: &Path, camera: &CameraConfig, input: &Input) -> Result<()> {
    let args = match input {
        Input::Screen => dshow_input_args(camera),
        #[cfg(test)]
        Input::DualLavfi | Input::DualShortCamera | Input::DualFirstFrameFail => vec![
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!(
                "testsrc2=size={}x{}:rate={}",
                camera.width, camera.height, camera.fps
            ),
        ],
        #[cfg(test)]
        Input::Pattern | Input::Accelerated => dshow_input_args(camera),
    };
    let mut child = Command::new(ffmpeg)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-hide_banner", "-loglevel", "error", "-nostats"])
        .args(&args)
        .args(["-frames:v", "1", "-f", "null", "-"])
        .spawn()
        .map_err(|_| CAMERA_OPEN_ERROR)?;
    let job = match job::Job::attach(&child) {
        Ok(job) => job,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CAMERA_OPEN_ERROR.into());
        }
    };
    let _job = job;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(CAMERA_OPEN_ERROR.into())
                };
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CAMERA_OPEN_ERROR.into());
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CAMERA_OPEN_ERROR.into());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn output_args(seconds: Option<u32>, interval: u32, prefix: &str, fps_mode: &str) -> Vec<String> {
    let mut args: Vec<String> = vec!["-an".into()];
    if let Some(seconds) = seconds {
        args.push("-t".into());
        args.push(seconds.to_string());
    }
    args.extend([
        "-c:v".into(),
        "mpeg4".into(),
        "-threads".into(),
        "2".into(),
        "-q:v".into(),
        "4".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-g".into(),
        "30".into(),
        "-bf".into(),
        "0".into(),
        "-fps_mode".into(),
        fps_mode.into(),
        "-force_key_frames".into(),
        format!("expr:gte(t,n_forced*{interval})"),
        "-f".into(),
        "segment".into(),
        "-segment_time".into(),
        interval.to_string(),
        "-segment_format_options".into(),
        "cluster_time_limit=1000:flush_packets=1".into(),
        "-segment_list".into(),
        "segments.csv".into(),
        "-segment_list_type".into(),
        "csv".into(),
        "-reset_timestamps".into(),
        "1".into(),
        format!("{prefix}-%06d.mkv"),
    ]);
    args
}

fn screen_input_args(input: &Input, m: &Monitor) -> Vec<String> {
    match input {
        Input::Screen => vec![
            "-f".into(),
            "gdigrab".into(),
            "-framerate".into(),
            "15".into(),
            "-offset_x".into(),
            m.x.to_string(),
            "-offset_y".into(),
            m.y.to_string(),
            "-video_size".into(),
            format!("{}x{}", m.width, m.height),
            "-i".into(),
            "desktop".into(),
        ],
        #[cfg(test)]
        Input::Accelerated => vec![
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "color=c=purple:size=64x64:rate=15".into(),
        ],
        #[cfg(test)]
        Input::Pattern | Input::DualLavfi | Input::DualShortCamera | Input::DualFirstFrameFail => {
            vec![
                "-re".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                "testsrc2=size=320x240:rate=15".into(),
            ]
        }
    }
}

struct Encoder {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    job: job::Job,
}

fn spawn_encoder(
    ffmpeg: &Path,
    cwd: &Path,
    log: &str,
    input: &[String],
    output: &[String],
) -> Result<Encoder> {
    let mut cmd = Command::new(ffmpeg);
    cmd.current_dir(cwd)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(File::create_new(cwd.join(log))?)
        .args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-nostats",
            "-progress",
            "pipe:1",
            "-n",
        ])
        .args(input)
        .args(output);
    let mut child = cmd.spawn()?;
    let job = match job::Job::attach(&child) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    let stdin = child.stdin.take().ok_or("编码器输入不可用")?;
    let stdout = child.stdout.take().ok_or("编码器输出不可用")?;
    Ok(Encoder {
        child,
        stdin,
        stdout,
        job,
    })
}

struct CameraRun {
    child: Child,
    _job: job::Job,
    stdin: Option<ChildStdin>,
    recv: mpsc::Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
    submit: Option<mpsc::Sender<(usize, segments::Span)>>,
    done: mpsc::Receiver<Result<()>>,
    sealer: Option<thread::JoinHandle<()>>,
    known: Vec<segments::Span>,
    exited: Option<std::process::ExitStatus>,
    quitting: Option<Instant>,
    frames: u64,
    media_us: u64,
    sealed: usize,
    last_frame: Instant,
    warnings: Vec<String>,
    error: Option<String>,
    failed: bool,
    last_progress: u64,
    last_tick: u64,
}

struct CameraEnd {
    state: &'static str,
    encoder_ok: bool,
    sealed: usize,
    frames: u64,
    media_us: u64,
    warnings: Vec<String>,
    error: Option<String>,
}

impl CameraRun {
    fn spawn(
        ffmpeg: &Path,
        camera_dir: &Path,
        camera: &CameraConfig,
        input: &Input,
        interval: u32,
    ) -> Result<Self> {
        let input_args = camera_input_args(input, camera);
        let out_args = output_args(None, interval, "camera", "cfr");
        let Encoder {
            child,
            stdin,
            stdout,
            job,
        } = spawn_encoder(ffmpeg, camera_dir, "encoder.log", &input_args, &out_args)?;
        let (send, recv) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let (submit, jobs) = mpsc::channel::<(usize, segments::Span)>();
        let (finish, done) = mpsc::channel::<Result<()>>();
        let base = camera_dir.to_path_buf();
        let sealer = thread::spawn(move || {
            for (index, row) in jobs {
                if finish
                    .send(segments::seal(&base, index, &row).map(|_| ()))
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            _job: job,
            stdin: Some(stdin),
            recv,
            reader: Some(reader),
            submit: Some(submit),
            done,
            sealer: Some(sealer),
            known: vec![],
            exited: None,
            quitting: None,
            frames: 0,
            media_us: 0,
            sealed: 0,
            last_frame: Instant::now(),
            warnings: vec![],
            error: None,
            failed: false,
            last_progress: 0,
            last_tick: 0,
        })
    }

    fn raw_warning(&mut self, message: &str) {
        if !self.warnings.iter().any(|v| v == message) {
            self.warnings.push(message.to_string());
        }
    }

    fn warn(&mut self, message: &str) {
        self.raw_warning(&format!("摄像头：{message}"));
    }

    fn fail_internal(&mut self, message: &str) {
        self.failed = true;
        if self.error.is_none() {
            self.error = Some(message.to_string());
        }
    }

    fn poll_exit(&mut self) -> Result<bool> {
        if self.exited.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.exited = Some(status);
            if let Some(t) = self.reader.take() {
                let _ = t.join();
            }
        }
        Ok(self.exited.is_some())
    }

    fn drain_progress(&mut self) {
        let lines: Vec<String> = self.recv.try_iter().collect();
        for line in lines {
            let Some((field, v)) = line.split_once('=') else {
                continue;
            };
            let Ok(value) = v.parse::<u64>() else {
                continue;
            };
            match field {
                "frame" if value > self.frames => {
                    self.frames = value;
                    self.last_frame = Instant::now();
                }
                "out_time_us" => {
                    if value < self.media_us {
                        self.warn("编码时间戳回退");
                    }
                    self.media_us = value;
                }
                "drop_frames" if value > 0 => self.warn("编码器报告丢帧"),
                // cfr 摄像头流会按固定帧率补齐重复帧，属正常现象，不据此判复核。
                "dup_frames" => (),
                _ => (),
            }
        }
    }

    fn poll_segments(&mut self, dir: &Path) -> Result<()> {
        let spans = segments::rows_for(dir, "camera", self.exited.is_some())?;
        if !spans.starts_with(&self.known) {
            return Err("封段清单发生回退".into());
        }
        for span in spans.into_iter().skip(self.known.len()) {
            let prev = self.known.last().map_or(0, |s| s.end);
            if span.start.abs_diff(prev) > 66_667 {
                self.warn("片段时间存在缺口或重叠");
            }
            let index = self.known.len();
            let sent = self
                .submit
                .as_ref()
                .is_some_and(|submit| submit.send((index, span.clone())).is_ok());
            if !sent {
                return Err("封段线程不可用".into());
            }
            self.known.push(span);
        }
        for sealed in self.done.try_iter() {
            sealed?;
            self.sealed += 1;
        }
        Ok(())
    }

    fn request_quit(&mut self) {
        if self.quitting.is_none() {
            self.quitting = Some(Instant::now());
            if self.exited.is_none()
                && let Some(stdin) = self.stdin.as_mut()
            {
                let _ = stdin.write_all(b"q\n");
                let _ = stdin.flush();
            }
        }
    }

    fn finalize_segments(&mut self, dir: &Path) {
        let spans = segments::rows_for(dir, "camera", true)
            .or_else(|_| segments::rows_for(dir, "camera", false));
        match spans {
            Ok(spans) if spans.starts_with(&self.known) => {
                for span in spans.into_iter().skip(self.known.len()) {
                    let prev = self.known.last().map_or(0, |s| s.end);
                    if span.start.abs_diff(prev) > 66_667 {
                        self.warn("片段时间存在缺口或重叠");
                    }
                    let index = self.known.len();
                    let sent = self
                        .submit
                        .as_ref()
                        .is_some_and(|submit| submit.send((index, span.clone())).is_ok());
                    if !sent {
                        self.fail_internal("封段线程不可用");
                        break;
                    }
                    self.known.push(span);
                }
            }
            Ok(_) => self.fail_internal("封段清单发生回退"),
            Err(e) => self.fail_internal(&format!("读取摄像头分段清单失败：{e}")),
        }
        self.submit.take();
        loop {
            match self.done.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(())) => self.sealed += 1,
                Ok(Err(e)) => self.fail_internal(&e.to_string()),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        if let Some(sealer) = self.sealer.take()
            && sealer.join().is_err()
        {
            self.fail_internal("封段线程异常");
        }
    }

    fn abort(&mut self) {
        self.stdin.take();
        if self.exited.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(t) = self.reader.take() {
            let _ = t.join();
        }
        self.submit.take();
        if let Some(sealer) = self.sealer.take() {
            let _ = sealer.join();
        }
    }
}

fn fail_camera(cam: &mut CameraRun, state: &mut Status, stop: &Arc<AtomicBool>, detail: &str) {
    cam.failed = true;
    if cam.error.is_none() {
        cam.error = Some(detail.to_string());
    }
    state.camera_state = Some("failed".into());
    cam.raw_warning(CAMERA_INTERRUPT_WARNING);
    state.warning(CAMERA_INTERRUPT_WARNING);
    for warning in cam.warnings.clone() {
        state.warning(&warning);
    }
    stop.store(true, Ordering::Release);
}

fn finish_camera(mut cam: CameraRun, camera_dir: &Path, state: &mut Status) -> CameraEnd {
    if cam.exited.is_none() {
        cam.request_quit();
        let wait = Instant::now();
        while cam.exited.is_none() && wait.elapsed() <= Duration::from_secs(8) {
            match cam.poll_exit() {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) => {
                    if cam.error.is_none() {
                        cam.error = Some(format!("摄像头进程状态异常：{e}"));
                    }
                    cam.failed = true;
                    let _ = cam.child.kill();
                    let _ = cam.child.wait();
                    let _ = cam.poll_exit();
                    break;
                }
            }
            cam.drain_progress();
            thread::sleep(Duration::from_millis(100));
        }
        if cam.exited.is_none() {
            cam.warn("编码器未正常停止，末段待核");
            let _ = cam.child.kill();
            let _ = cam.child.wait();
            let _ = cam.poll_exit();
            cam.failed = true;
            if cam.error.is_none() {
                cam.error = Some("摄像头编码器未正常停止".into());
            }
        }
    }
    cam.drain_progress();
    cam.finalize_segments(camera_dir);
    let ok = cam.exited.as_ref().is_some_and(|s| s.success())
        && cam.frames > 0
        && cam.sealed == cam.known.len()
        && cam.sealed > 0
        && !cam.failed;
    if !ok {
        cam.failed = true;
        if cam.error.is_none() {
            cam.error = Some(
                if cam.exited.as_ref().is_some_and(|s| !s.success()) {
                    "摄像头编码器异常退出"
                } else {
                    "摄像头未完成封存"
                }
                .into(),
            );
        }
        cam.raw_warning(CAMERA_INTERRUPT_WARNING);
        state.warning(CAMERA_INTERRUPT_WARNING);
    }
    let final_state = if ok { "stopped" } else { "failed" };
    state.camera_state = Some(final_state.into());
    for warning in cam.warnings.clone() {
        state.warning(&warning);
    }
    state.camera_frames = cam.frames;
    state.camera_sealed = cam.sealed;
    state.camera_written = camera_bytes(camera_dir);
    CameraEnd {
        state: final_state,
        encoder_ok: ok,
        sealed: cam.sealed,
        frames: cam.frames,
        media_us: cam.media_us,
        warnings: if ok {
            cam.warnings.clone()
        } else {
            let mut warnings = cam.warnings.clone();
            if !warnings.iter().any(|v| v == CAMERA_INTERRUPT_WARNING) {
                warnings.push(CAMERA_INTERRUPT_WARNING.into());
            }
            warnings
        },
        error: if ok { None } else { cam.error.clone() },
    }
}

fn camera_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("camera-") && name.ends_with(".mkv") {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            bytes = bytes.saturating_add(len);
        }
    }
    bytes
}

fn remove_session_dir(dir: &Path) {
    for _ in 0..5 {
        if fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

pub fn record(
    config: Config,
    stop: Arc<AtomicBool>,
    publish: impl FnMut(&Status) -> Option<&'static str>,
) -> Result<Status> {
    record_inner(config, stop, publish, Input::Screen, 3600)
}
fn record_inner(
    config: Config,
    stop: Arc<AtomicBool>,
    mut publish: impl FnMut(&Status) -> Option<&'static str>,
    input: Input,
    interval: u32,
) -> Result<Status> {
    let m = &config.monitor;
    if !(1..=86400).contains(&config.seconds) || m.width < 2 || m.height < 2 {
        return Err("设备或授权时限不合法".into());
    }
    if let Some(camera) = &config.camera
        && (camera.name.trim().is_empty()
            || camera.name.chars().any(|c| c.is_control() || c == '"')
            || camera.width < 2
            || camera.height < 2
            || !(1..=240).contains(&camera.fps))
    {
        return Err("摄像头配置不合法".into());
    }
    verify_encoder(&config.ffmpeg, &config.executable_sha256)?;
    let root = config.destination.canonicalize()?;
    let available = free_space(&root)?;
    if available < RESERVE {
        return Err("可用空间不足 512 MiB，未开始录像".into());
    }
    if let Some(camera) = &config.camera {
        probe_camera(&config.ffmpeg, camera, &input)?;
    }
    let mut rand = [0; 8];
    getrandom::fill(&mut rand)?;
    let dir = root.join(format!(
        "CCB-recording-{}-{:x}",
        now(),
        u64::from_le_bytes(rand)
    ));
    fs::create_dir(&dir)?;
    let mut state = Status {
        directory: dir.clone(),
        available,
        started_ms: now(),
        state: "waiting".into(),
        camera_state: config.camera.as_ref().map(|_| "recording".to_string()),
        ..Status::default()
    };
    let camera_dir = dir.join("camera");
    let mut camera_run = if let Some(camera) = &config.camera {
        fs::create_dir(&camera_dir)?;
        let mut run = match CameraRun::spawn(&config.ffmpeg, &camera_dir, camera, &input, interval)
        {
            Ok(run) => run,
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let wait = Instant::now();
        let ready = loop {
            if run.poll_exit().is_err() {
                break false;
            }
            run.drain_progress();
            if run.frames > 0 {
                break true;
            }
            if run.exited.is_some()
                || wait.elapsed() > Duration::from_secs(10)
                || stop.load(Ordering::Acquire)
            {
                break false;
            }
            thread::sleep(Duration::from_millis(100));
        };
        if !ready {
            let cancelled = stop.load(Ordering::Acquire);
            run.abort();
            drop(run);
            remove_session_dir(&dir);
            return Err(if cancelled {
                "已取消启动".into()
            } else {
                CAMERA_OPEN_ERROR.into()
            });
        }
        state.camera_frames = run.frames;
        Some(run)
    } else {
        None
    };
    state.started_ms = now();
    if let Some(camera) = config.camera.as_ref() {
        create(
            &dir.join("start.json"),
            &json!({"format":2,"view":"screen+camera","monitor":m,"camera":{"name":camera.name,"width":camera.width,"height":camera.height,"fps":camera.fps,"input":"dshow"},"start_ms":state.started_ms,"limit_seconds":config.seconds,
                "encoder_sha256":config.executable_sha256,"segment_seconds":interval,"fps":15,"audio":false,"progress_format":1}),
        )?;
        create(
            &camera_dir.join("camera.json"),
            &json!({"name":camera.name,"width":camera.width,"height":camera.height,"fps":camera.fps,"input":"dshow","start_ms":state.started_ms,"limit_seconds":config.seconds,"segment_seconds":interval,"encoder_sha256":config.executable_sha256}),
        )?;
    } else {
        create(
            &dir.join("start.json"),
            &json!({"format":1,"monitor":m,"start_ms":state.started_ms,"limit_seconds":config.seconds,
                "encoder_sha256":config.executable_sha256,"segment_seconds":interval,"fps":15,"audio":false,"progress_format":1}),
        )?;
    }
    state.update_time(config.seconds);
    if let Some(reason) = publish(&state) {
        return Err(reason.into());
    }
    let mut report = |state: &mut Status| {
        if let Some(reason) = publish(state) {
            state.warning(reason);
            stop.store(true, Ordering::Release);
        }
    };
    if stop.load(Ordering::Acquire) {
        return Err("已取消启动".into());
    }
    let screen_args = screen_input_args(&input, m);
    let screen_output = output_args(Some(config.seconds), interval, "segment", "passthrough");
    let Encoder {
        mut child,
        mut stdin,
        stdout,
        job: _screen_job,
    } = spawn_encoder(
        &config.ffmpeg,
        &dir,
        "encoder.log",
        &screen_args,
        &screen_output,
    )?;
    #[cfg(test)]
    if matches!(&input, Input::Pattern) && interruption::enabled(&dir) {
        create(&dir.join("test-encoder.json"), &child.id())?;
    }
    let (send, recv) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if send.send(line).is_err() {
                break;
            }
        }
    });

    let (submit, jobs) = mpsc::channel::<(usize, segments::Span)>();
    let (finish, done) = mpsc::channel();
    let base = dir.clone();
    let sealer = thread::spawn(move || {
        for (index, row) in jobs {
            if finish.send(segments::seal(&base, index, &row)).is_err() {
                break;
            }
        }
    });
    let start = Instant::now();
    let mut last_frame = start;
    let mut known = vec![];
    let mut quitting = None;
    let mut exited = None;
    let mut reader = Some(reader);
    let mut stats = File::create_new(dir.join("progress.jsonl"))?;
    let mut progress_samples = 0u64;
    let mut dropped = 0;
    let mut duplicated = 0;
    let mut meter = Meter::default();
    let mut last_stats = 0;
    let mut last_progress = 0;
    let mut last_tick = 0;
    loop {
        if let Some(status) = child.try_wait()? {
            exited = Some(status);
            if let Some(t) = reader.take() {
                let _ = t.join();
            }
        }
        if let Some(cam) = camera_run.as_mut() {
            if let Err(e) = cam.poll_exit() {
                fail_camera(cam, &mut state, &stop, &format!("摄像头进程状态异常：{e}"));
            }
            cam.drain_progress();
        }
        state.elapsed_ms = start.elapsed().as_millis() as u64;
        state.update_time(config.seconds);
        for line in recv.try_iter() {
            let Some((field, v)) = line.split_once('=') else {
                continue;
            };
            let Ok(value) = v.parse::<u64>() else {
                continue;
            };
            match field {
                "frame" if value > state.frames => {
                    state.frames = value;
                    last_frame = Instant::now();
                }
                "out_time_us" => {
                    if value < state.media_us {
                        state.warning("编码时间戳回退")
                    }
                    state.media_us = value
                }
                "drop_frames" => {
                    dropped = dropped.max(value);
                    if dropped > 0 {
                        state.warning("编码器报告丢帧")
                    }
                }
                "dup_frames" if value > 0 => {
                    duplicated = duplicated.max(value);
                    state.warning("编码器报告重复帧")
                }
                _ => (),
            }
        }
        let mut force_stop = false;
        if last_frame.elapsed() > Duration::from_secs(10) {
            state.warning("超过 10 秒没有新帧，存在录像缺口");
            force_stop = true;
        }
        if let Some(cam) = camera_run.as_mut() {
            if !cam.failed
                && cam.quitting.is_none()
                && cam.exited.is_none()
                && cam.last_frame.elapsed() > Duration::from_secs(10)
            {
                fail_camera(cam, &mut state, &stop, "摄像头超过 10 秒没有新帧");
            }
            state.camera_frames = cam.frames;
            for warning in cam.warnings.clone() {
                state.warning(&warning);
            }
        }
        if state.elapsed_ms >= last_stats + 1000 || exited.is_some() {
            state.available = job::free(&dir)?;
            if state.available < RESERVE {
                state.warning("磁盘空间不足，提前封段");
                force_stop = true
            }
            let mut bytes = 0u64;
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("segment-") && name.ends_with(".mkv") {
                    bytes = bytes
                        .checked_add(entry.metadata()?.len())
                        .ok_or("录像大小异常")?;
                }
            }
            meter.update(&mut state, bytes, config.seconds);
            if !state.writing && state.elapsed_ms >= 20000 && exited.is_none() {
                state.warning("20 秒未检测到文件增长，请核对存储及画面");
            }
            if last_tick > 0
                && state.media_us.saturating_sub(last_progress)
                    > state.elapsed_ms.saturating_sub(last_tick) * 1000 + 2_000_000
            {
                state.warning("视频时间出现跳变，请核对原片")
            }
            last_progress = state.media_us;
            last_tick = state.elapsed_ms;
            if let Some(cam) = camera_run.as_mut() {
                state.camera_written = camera_bytes(&camera_dir);
                if cam.last_tick > 0
                    && cam.media_us.saturating_sub(cam.last_progress)
                        > state.elapsed_ms.saturating_sub(cam.last_tick) * 1000 + 2_000_000
                {
                    cam.warn("视频时间出现跳变，请核对原片");
                }
                cam.last_progress = cam.media_us;
                cam.last_tick = state.elapsed_ms;
                state.camera_frames = cam.frames;
                state.camera_sealed = cam.sealed;
                for warning in cam.warnings.clone() {
                    state.warning(&warning);
                }
            }
            writeln!(
                stats,
                "{}",
                json!({"elapsed_ms":state.elapsed_ms,"utc_ms":now(),"frames":state.frames,"media_us":state.media_us,"reported_drop":dropped,"reported_dup":duplicated,"total_bytes":bytes,"available":state.available,"capacity_seconds":state.capacity_seconds,"writing":state.writing})
            )?;
            stats.sync_data()?;
            progress_samples += 1;
            last_stats = state.elapsed_ms;
        }
        let spans = segments::rows(&dir, exited.is_some())?;
        if !spans.starts_with(&known) {
            return Err("封段清单发生回退".into());
        }
        for span in spans.into_iter().skip(known.len()) {
            let prev = known.last().map_or(0, |s: &segments::Span| s.end);
            if span.start.abs_diff(prev) > 66_667 {
                state.warning("片段时间存在缺口或重叠")
            }
            submit.send((known.len(), span.clone()))?;
            known.push(span);
        }
        for sealed in done.try_iter() {
            sealed?;
            state.sealed += 1;
        }
        if let Some(cam) = camera_run.as_mut() {
            if let Err(e) = cam.poll_segments(&camera_dir) {
                let detail = format!("摄像头封段异常：{e}");
                fail_camera(cam, &mut state, &stop, &detail);
            }
            state.camera_sealed = cam.sealed;
            state.camera_frames = cam.frames;
            for warning in cam.warnings.clone() {
                state.warning(&warning);
            }
        }
        let deadline = state.elapsed_ms >= config.seconds as u64 * 1000;
        let stop_requested = stop.load(Ordering::Acquire) || force_stop || deadline;
        if exited.is_none() && quitting.is_none() && stop_requested {
            quitting = Some(Instant::now());
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
        if let Some(cam) = camera_run.as_mut() {
            if cam.exited.is_none()
                && cam.quitting.is_none()
                && (stop_requested || exited.is_some() || cam.failed)
            {
                cam.request_quit();
            }
            if cam.exited.is_some() && cam.quitting.is_none() && !cam.failed && !stop_requested {
                fail_camera(cam, &mut state, &stop, "摄像头录制提前退出");
            }
        }
        if let Some(t) = quitting
            && t.elapsed() > Duration::from_secs(8)
            && exited.is_none()
        {
            state.warning("编码器未正常停止，末段待核");
            child.kill()?;
        }
        if let Some(cam) = camera_run.as_ref() {
            state.camera_state = Some(
                if cam.failed {
                    "failed"
                } else if cam.exited.as_ref().is_some_and(|s| s.success()) {
                    "stopped"
                } else {
                    "recording"
                }
                .into(),
            );
            state.camera_frames = cam.frames;
            state.camera_sealed = cam.sealed;
        }
        state.state = if exited.is_some() || quitting.is_some() {
            "finishing"
        } else if state.frames == 0 || !state.writing {
            "waiting"
        } else {
            "recording"
        }
        .into();
        report(&mut state);
        if exited.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    drop(submit);
    loop {
        match done.recv_timeout(Duration::from_secs(1)) {
            Ok(sealed) => {
                sealed?;
                state.sealed += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        report(&mut state);
    }
    sealer.join().map_err(|_| "封段线程异常")?;
    let camera_end = camera_run
        .take()
        .map(|cam| finish_camera(cam, &camera_dir, &mut state));
    let ok = exited.is_some_and(|v| v.success())
        && state.frames > 0
        && state.sealed == known.len()
        && state.sealed > 0;
    if !ok {
        state.warning("录像异常结束，请保留文件核查")
    }
    if quitting.is_none() && state.elapsed_ms + 1000 < (config.seconds as u64) * 1000 {
        state.warning("编码器提前退出，录像可能缺失")
    }
    let camera_clean = camera_end
        .as_ref()
        .is_none_or(|cam| cam.encoder_ok && cam.state == "stopped");
    state.state = if ok && state.warnings.is_empty() && camera_clean {
        "stopped"
    } else {
        "review"
    }
    .into();
    let view = if camera_end.is_some() {
        "screen+camera"
    } else {
        "screen"
    };
    let camera_json = match &camera_end {
        Some(cam) => {
            json!({"state":cam.state,"encoder_ok":cam.encoder_ok,"sealed":cam.sealed,"frames":cam.frames,"media_us":cam.media_us,"warnings":cam.warnings,"error":cam.error})
        }
        None => Value::Null,
    };
    create(
        &dir.join("end.json"),
        &json!({"encoder_ok":ok,"end_ms":now(),"sealed":state.sealed,"progress_samples":progress_samples,"frames":state.frames,"media_us":state.media_us,"elapsed_ms":state.elapsed_ms,"warnings":state.warnings,"view":view,"camera":camera_json}),
    )?;
    if let Some(reason) = publish(&state) {
        return Err(reason.into());
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_respects_authorized_time() {
        let mut s = Status::default();
        for (limit, elapsed, left, soon) in [
            (60, 0, 60, false),
            (60, 47999, 13, false),
            (60, 48000, 12, true),
            (60, 60000, 0, false),
            (10800, 10500000, 300, true),
            (10800, 10499999, 301, false),
        ] {
            s.elapsed_ms = elapsed;
            s.update_time(limit);
            assert_eq!((s.remaining_seconds, s.ending_soon), (left, soon));
        }
    }
    #[test]
    fn measured_space_and_liveness_do_not_assume_a_bitrate() {
        let mut m = Meter::default();
        let mut s = Status {
            available: RESERVE + 1000,
            ..Default::default()
        };
        m.update(&mut s, 0, 120);
        assert!(!s.writing && s.capacity_seconds.is_none());
        s.elapsed_ms = 1000;
        s.frames = 15;
        m.update(&mut s, 120, 120);
        assert!(s.writing && s.capacity_seconds.is_none());
        s.elapsed_ms = 10000;
        m.update(&mut s, 1000, 120);
        assert_eq!(s.capacity_seconds, Some(10));
        assert!(s.space_risk);
        s.elapsed_ms = 31000;
        m.update(&mut s, 1000, 120);
        assert!(!s.writing);
        s.elapsed_ms = 32000;
        s.available = RESERVE;
        m.update(&mut s, 3100, 120);
        assert_eq!(s.capacity_seconds, Some(0));
        assert!(s.writing);
    }
    #[test]
    fn malformed_partial_or_out_of_sequence_lists() {
        let dir = std::env::temp_dir().join(format!("ccb-csv-{}-{}", std::process::id(), now()));
        fs::create_dir(&dir).unwrap();
        let f = dir.join("segments.csv");
        fs::write(&f, b"segment-000000.mkv,0,1\nsegment-000001.mkv,1,").unwrap();
        assert_eq!(segments::rows(&dir, false).unwrap().len(), 1);
        assert!(segments::rows(&dir, true).is_err());
        for invalid in [
            "../file.mkv,0,1\n",
            "segment-000001.mkv,0,1\n",
            "segment-000000.mkv,NaN,1\n",
            "segment-000000.mkv,1,0\n",
        ] {
            fs::write(&f, invalid).unwrap();
            assert!(segments::rows(&dir, true).is_err())
        }
        fs::remove_file(f).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn audit_retains_verified_spans_when_end_is_torn_or_inconsistent() -> Result<()> {
        let root = std::env::temp_dir().join(format!("ccb-last-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        create(
            &root.join("start.json"),
            &json!({"format":1,"start_ms":1000,"fps":15,"limit_seconds":10,"segment_seconds":3600}),
        )?;
        let file = "segment-000000.mkv";
        fs::write(root.join(file), b"local test")?;
        fs::write(root.join("segments.csv"), format!("{file},0,2\n"))?;
        segments::seal(&root, 0, &segments::rows(&root, true)?[0])?;
        let path = root.join("end.json");
        let end = json!({"encoder_ok":true,"end_ms":3000,"sealed":1,"frames":30,"elapsed_ms":2000,"media_us":2000000,"warnings":[]});
        create(&path, &end)?;
        assert_eq!(audit(&root)?["needs_review"], false);
        for (field, value) in [
            ("end_ms", 0),
            ("media_us", 9000000),
            ("elapsed_ms", 1),
            ("frames", 900),
        ] {
            let mut altered = end.clone();
            altered[field] = json!(value);
            fs::write(&path, serde_json::to_vec(&altered)?)?;
            let report = audit(&root)?;
            assert_eq!(report["needs_review"], true, "{field}");
            assert_eq!(report["segments"], 1);
            assert_ne!(report["warnings"], json!([]));
        }
        fs::write(&path, b"{")?;
        let report = audit(&root)?;
        assert_eq!(report["finalized"], false);
        assert_eq!(report["segments"], 1);
        assert_eq!(fs::read(&path)?, b"{");
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    #[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
    fn ffmpeg_hourly_boundaries() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let root = std::env::temp_dir().join(format!("ccb-hours-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: hash(&ffmpeg)?.0,
            ffmpeg: ffmpeg.clone(),
            destination: root.clone(),
            seconds: 7205,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
                name: "lavfi".into(),
            },
            camera: None,
        };
        let s = record_inner(
            config,
            Arc::new(AtomicBool::new(false)),
            |_| None,
            Input::Accelerated,
            3600,
        )?;
        let report = audit(&s.directory)?;
        println!("{report}");
        assert_eq!(s.frames, 108075);
        assert_eq!(report["finalized"], true);
        assert_eq!(report["progress"]["end_mismatch"], false);
        assert_eq!(report["progress"]["damaged"], false);
        assert_eq!(report["progress"]["last_frames"], 108075);
        assert!(report["tail"].is_null());
        assert_eq!(report["gaps"], json!([]));
        // Accelerated media correctly trips the wall-clock guard.
        assert_eq!(report["needs_review"], true);
        assert!(s.warnings.iter().any(|v| v.contains("提前退出")));
        let spans = segments::rows(&s.directory, true)?;
        assert_eq!(spans.len(), 3);
        let linked = reference(&s.directory, 3_599_250_000, 7_201_000_000)?;
        assert_eq!(linked.parts.len(), 3);
        assert_eq!(
            linked.positions().last().unwrap().1,
            "00:00:00.000–00:00:01.000"
        );
        let mut last_absolute_ms = None;
        for (seg, (start, end)) in spans
            .iter()
            .zip([(0u64, 3600u64), (3600, 7200), (7200, 7205)])
        {
            assert_eq!((seg.start, seg.end), (start * 1_000_000, end * 1_000_000));
            let out = Command::new(&ffmpeg)
                .creation_flags(0x08000000)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostats",
                    "-copyts",
                    "-xerror",
                    "-i",
                ])
                .arg(s.directory.join(&seg.name))
                .args([
                    "-fps_mode",
                    "passthrough",
                    "-enc_time_base",
                    "demux",
                    "-c:v",
                    "rawvideo",
                    "-f",
                    "framecrc",
                    "pipe:1",
                ])
                .output()?;
            assert!(out.status.success(), "{out:?}");
            // Preserve the MKV millisecond time base. A count alone misses a
            // repeated PTS followed by a skipped one, including across files.
            let decoded = std::str::from_utf8(&out.stdout)?;
            assert!(decoded.lines().any(|s| s.trim() == "#tb 0: 1/1000"));
            let mut count = 0u64;
            for line in decoded.lines().filter(|s| !s.starts_with('#')) {
                let pts = line
                    .split(',')
                    .nth(2)
                    .ok_or("missing PTS")?
                    .trim()
                    .parse::<u64>()?;
                assert!(
                    (pts * 15).abs_diff(count * 1000) <= 15,
                    "unexpected PTS at frame {count}: {pts}"
                );
                let absolute = start * 1000 + pts;
                if let Some(prev) = last_absolute_ms {
                    assert!(
                        matches!(absolute.checked_sub(prev), Some(66 | 67)),
                        "PTS discontinuity {prev} -> {absolute}"
                    );
                }
                last_absolute_ms = Some(absolute);
                count += 1;
            }
            assert_eq!(count, (end - start) * 15);
            println!(
                "Decoded {}: {count} frames; final PTS on session timeline {} ms",
                seg.name,
                last_absolute_ms.unwrap()
            );
        }
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    #[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
    fn ffmpeg_segment_roundtrip() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let root = std::env::temp_dir().join(format!("ccb-seg-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: hash(&ffmpeg)?.0,
            ffmpeg: ffmpeg.clone(),
            destination: root.clone(),
            seconds: 12,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                name: "lavfi".into(),
            },
            camera: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let mut active = false;
        let mut sealed_before_stop = false;
        let s = record_inner(
            config,
            stop.clone(),
            |s| {
                if s.state == "recording" {
                    assert!(s.frames > 0 && s.writing && s.written > 0);
                    active = true;
                    if s.sealed > 0 {
                        sealed_before_stop = true
                    }
                    if s.elapsed_ms > 2450 {
                        stop.store(true, Ordering::Release)
                    }
                }
                None
            },
            Input::Pattern,
            1,
        )?;
        println!("{} {}", s.directory.display(), serde_json::to_string(&s)?);
        assert!(active && sealed_before_stop);
        assert_eq!(s.state, "stopped");
        let check = audit(&s.directory)?;
        assert_eq!(check["needs_review"], false);
        assert!(s.sealed >= 3);
        for n in 0..s.sealed {
            let out = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-xerror", "-i"])
                .arg(s.directory.join(format!("segment-{n:06}.mkv")))
                .args(["-f", "null", "-"])
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        fs::remove_file(s.directory.join("end.json"))?;
        assert_eq!(audit(&s.directory)?["needs_review"], true);
        let seal = s.directory.join(format!("seal-{:06}.json", s.sealed - 1));
        fs::remove_file(&seal)?;
        let list = s.directory.join("segments.csv");
        let mut data = fs::read(&list)?;
        data.extend_from_slice(b"segment-");
        fs::write(&list, &data)?;
        let recovery = audit(&s.directory)?;
        assert_eq!(recovery["partial"], true);
        assert_eq!(recovery["segments"], s.sealed - 1);
        assert_eq!(recovery["unsealed"].as_array().unwrap().len(), 1);
        assert_eq!(recovery["missing_seals"].as_array().unwrap().len(), 1);
        assert!(recovery["needs_review"] == true && !seal.exists());
        assert_eq!(fs::read(list)?, data);
        fs::write(s.directory.join("segment-000000.mkv"), b"altered")?;
        assert!(audit(&s.directory).is_err());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn camera_device_parser_keeps_only_video_names_in_order() {
        let sample = r#"[in#0 @ 000001f79b547a80] "Integrated Camera" (video)
[in#0 @ 000001f79b547a80]   Alternative name "@device_pnp_\\?\usb#vid_5986&pid_2175"
[in#0 @ 000001f79b547a80] "OBS Virtual Camera" (none)
[in#0 @ 000001f79b547a80] "Integrated Camera" (video)
[in#0 @ 000001f79b547a80] "麦克风阵列 (Realtek(R) Audio)" (audio)
[in#0 @ 000001f79b547a80]   Alternative name "@device_cm_{33D9A762}"
[in#0 @ 000001f79b547a80] "USB Camera" (video)
[in#0 @ 000001f79b547a80] "No Type Camera"
"#;
        assert_eq!(
            parse_camera_devices(sample),
            vec!["Integrated Camera", "USB Camera"]
        );
        assert!(parse_camera_devices("").is_empty());
        assert!(parse_camera_devices("[dshow @ 0]  \"Only Audio\" (audio)").is_empty());
        assert!(parse_camera_devices("[dshow @ 0]  \"Only None\" (none)").is_empty());
    }

    #[test]
    fn list_cameras_checks_encoder_identity_before_listing() {
        let err = list_cameras(Path::new("not-ffmpeg.exe"), "00")
            .unwrap_err()
            .to_string();
        assert!(err.contains("编码器已变更"));
    }

    fn write_dual_fixture(root: &Path) -> Result<()> {
        fs::create_dir(root)?;
        create(
            &root.join("start.json"),
            &json!({
                "format":2,"view":"screen+camera",
                "monitor":{"x":0,"y":0,"width":64,"height":64,"name":"test"},
                "camera":{"name":"Test Camera","width":640,"height":480,"fps":15,"input":"dshow"},
                "start_ms":1000,"limit_seconds":10,"encoder_sha256":"abc",
                "segment_seconds":3600,"fps":15,"audio":false
            }),
        )?;
        let camera_dir = root.join("camera");
        fs::create_dir(&camera_dir)?;
        create(
            &camera_dir.join("camera.json"),
            &json!({
                "name":"Test Camera","width":640,"height":480,"fps":15,"input":"dshow",
                "start_ms":1000,"limit_seconds":10,"segment_seconds":3600,"encoder_sha256":"abc"
            }),
        )?;
        fs::write(root.join("segment-000000.mkv"), b"screen test")?;
        fs::write(root.join("segments.csv"), "segment-000000.mkv,0,2\n")?;
        for (i, span) in segments::rows(root, true)?.iter().enumerate() {
            segments::seal(root, i, span)?;
        }
        fs::write(camera_dir.join("camera-000000.mkv"), b"camera test")?;
        fs::write(camera_dir.join("segments.csv"), "camera-000000.mkv,0,2\n")?;
        for (i, span) in segments::rows_for(&camera_dir, "camera", true)?
            .iter()
            .enumerate()
        {
            segments::seal(&camera_dir, i, span)?;
        }
        create(
            &root.join("end.json"),
            &json!({
                "encoder_ok":true,"end_ms":3000,"sealed":1,"frames":30,
                "media_us":2000000,"elapsed_ms":2000,"warnings":[],
                "view":"screen+camera",
                "camera":{"state":"stopped","encoder_ok":true,"sealed":1,"frames":30,"media_us":2000000,"warnings":[],"error":null}
            }),
        )?;
        Ok(())
    }

    #[test]
    fn audit_dual_verifies_both_parts_and_flags_camera_problems() -> Result<()> {
        let root =
            std::env::temp_dir().join(format!("ccb-dual-audit-{}-{}", std::process::id(), now()));
        write_dual_fixture(&root)?;
        let report = audit(&root)?;
        assert_eq!(report["view"], "screen+camera");
        assert_eq!(report["parts"], json!(["screen", "camera"]));
        assert_eq!(report["segments"], 1);
        assert_eq!(report["finalized"], true);
        assert_eq!(report["needs_review"], false);
        assert_eq!(report["camera"]["segments"], 1);
        assert_eq!(report["camera"]["finalized"], true);
        assert_eq!(report["camera"]["needs_review"], false);
        assert_eq!(report["camera"]["bytes"], 11);
        assert_eq!(report["camera"]["end_us"], 2_000_000);
        assert_eq!(report["camera"]["verified"].as_array().unwrap().len(), 1);

        let manifest = root.join("camera").join("camera.json");
        let saved_manifest = fs::read(&manifest)?;
        fs::remove_file(&manifest)?;
        let report = audit(&root)?;
        assert_eq!(report["finalized"], false);
        assert_eq!(report["needs_review"], true);
        assert_eq!(report["camera"]["finalized"], false);
        assert_eq!(report["camera"]["needs_review"], true);
        assert!(!report["warnings"].as_array().unwrap().is_empty());
        assert!(
            report["camera"]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains("camera.json")))
        );
        fs::write(&manifest, &saved_manifest)?;

        let media = root.join("camera").join("camera-000000.mkv");
        let saved_media = fs::read(&media)?;
        fs::remove_file(&media)?;
        let report = audit(&root)?;
        assert_eq!(report["needs_review"], true);
        assert_eq!(report["finalized"], false);
        assert_eq!(report["camera"]["segments"], 0);
        assert!(
            report["camera"]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains("摄像头片段缺失")))
        );
        fs::write(&media, &saved_media)?;

        let end_path = root.join("end.json");
        let saved_end = fs::read(&end_path)?;
        let mut failed = serde_json::from_slice::<Value>(&saved_end)?;
        failed["camera"]["state"] = json!("failed");
        failed["camera"]["encoder_ok"] = json!(false);
        failed["camera"]["error"] = json!("摄像头录制提前退出");
        fs::write(&end_path, serde_json::to_vec(&failed)?)?;
        let report = audit(&root)?;
        assert_eq!(report["needs_review"], true);
        assert_eq!(report["finalized"], false);
        assert_eq!(report["camera"]["needs_review"], true);
        assert_eq!(report["camera"]["finalized"], false);
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains("摄像头录制失败")))
        );
        fs::write(&end_path, &saved_end)?;

        let camera_dir = root.join("camera");
        let saved_dir = root.join("camera.saved");
        fs::rename(&camera_dir, &saved_dir)?;
        let report = audit(&root)?;
        assert_eq!(report["needs_review"], true);
        assert_eq!(report["finalized"], false);
        assert_eq!(report["camera"]["segments"], 0);
        assert!(
            report["camera"]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains("缺少摄像头录像目录")))
        );
        fs::rename(&saved_dir, &camera_dir)?;

        fs::write(root.join("camera").join("camera-000000.mkv"), b"tampered")?;
        assert!(audit(&root).is_err());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn audit_format1_keeps_screen_output_and_rejects_unknown_format() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "ccb-format1-audit-{}-{}",
            std::process::id(),
            now()
        ));
        fs::create_dir(&root)?;
        create(
            &root.join("start.json"),
            &json!({"format":1,"start_ms":1000,"fps":15,"limit_seconds":10,"segment_seconds":3600}),
        )?;
        fs::write(root.join("segment-000000.mkv"), b"screen")?;
        fs::write(root.join("segments.csv"), "segment-000000.mkv,0,2\n")?;
        let spans = segments::rows(&root, true)?;
        segments::seal(&root, 0, &spans[0])?;
        create(
            &root.join("end.json"),
            &json!({"encoder_ok":true,"end_ms":3000,"sealed":1,"frames":30,"media_us":2000000,"elapsed_ms":2000,"warnings":[]}),
        )?;
        let report = audit(&root)?;
        assert_eq!(report["view"], "screen");
        assert_eq!(report["parts"], json!(["screen"]));
        assert!(report.get("camera").is_none());
        assert_eq!(report["segments"], 1);
        assert_eq!(report["finalized"], true);
        assert_eq!(report["needs_review"], false);
        fs::write(
            root.join("start.json"),
            serde_json::to_vec(
                &json!({"format":3,"start_ms":1000,"fps":15,"limit_seconds":10,"segment_seconds":3600}),
            )?,
        )?;
        assert!(audit(&root).is_err());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
    fn ffmpeg_dual_recording_roundtrip() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let root =
            std::env::temp_dir().join(format!("ccb-dual-ffmpeg-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: hash(&ffmpeg)?.0,
            ffmpeg: ffmpeg.clone(),
            destination: root.clone(),
            seconds: 12,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                name: "lavfi".into(),
            },
            camera: Some(CameraConfig {
                name: "lavfi camera".into(),
                width: 640,
                height: 480,
                fps: 15,
            }),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let mut active = false;
        let s = record_inner(
            config,
            stop.clone(),
            |s| {
                if s.state == "recording" {
                    active = true;
                    if s.elapsed_ms > 2450 {
                        stop.store(true, Ordering::Release);
                    }
                }
                None
            },
            Input::DualLavfi,
            1,
        )?;
        println!("{} {}", s.directory.display(), serde_json::to_string(&s)?);
        assert!(active);
        assert_eq!(s.state, "stopped");
        assert_eq!(s.camera_state.as_deref(), Some("stopped"));
        assert!(s.frames > 0 && s.sealed > 0);
        assert!(s.camera_frames > 0 && s.camera_sealed > 0 && s.camera_written > 0);
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let report = audit(&s.directory)?;
        println!("{report}");
        assert_eq!(report["view"], "screen+camera");
        assert_eq!(report["parts"], json!(["screen", "camera"]));
        assert_eq!(report["needs_review"], false);
        assert_eq!(report["finalized"], true);
        assert_eq!(report["camera"]["finalized"], true);
        assert_eq!(report["camera"]["needs_review"], false);
        assert_eq!(report["camera"]["segments"], s.camera_sealed);
        assert!(report["camera"]["bytes"].as_u64().unwrap() > 0);
        let start: Value = load(&s.directory.join("start.json"))?;
        let camera_meta: Value = load(&s.directory.join("camera").join("camera.json"))?;
        let end: Value = load(&s.directory.join("end.json"))?;
        assert_eq!(start["format"], 2);
        assert_eq!(start["view"], "screen+camera");
        assert_eq!(start["camera"]["name"], "lavfi camera");
        assert_eq!(start["camera"]["input"], "dshow");
        assert_eq!(start["camera"]["width"], 640);
        assert_eq!(start["camera"]["height"], 480);
        assert_eq!(start["camera"]["fps"], 15);
        assert_eq!(start["start_ms"], camera_meta["start_ms"]);
        assert_eq!(start["start_ms"].as_u64(), Some(s.started_ms));
        assert_eq!(camera_meta["name"], "lavfi camera");
        assert_eq!(camera_meta["input"], "dshow");
        assert_eq!(end["view"], "screen+camera");
        assert_eq!(end["camera"]["state"], "stopped");
        assert_eq!(end["camera"]["encoder_ok"], true);
        assert_eq!(end["camera"]["sealed"], s.camera_sealed);
        assert_eq!(end["camera"]["frames"].as_u64(), Some(s.camera_frames));
        assert!(end["camera"]["media_us"].as_u64().unwrap() > 0);
        assert!(end["camera"]["error"].is_null());
        assert_eq!(end["camera"]["warnings"], json!([]));
        let camera_spans = segments::rows_for(&s.directory.join("camera"), "camera", true)?;
        assert_eq!(camera_spans.len(), s.camera_sealed);
        let screen_spans = segments::rows(&s.directory, true)?;
        assert_eq!(screen_spans.len(), s.sealed);
        for n in 0..s.camera_sealed {
            let seal = s.directory.join("camera").join(format!("seal-{n:06}.json"));
            assert!(seal.is_file());
            let out = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-xerror", "-i"])
                .arg(
                    s.directory
                        .join("camera")
                        .join(format!("camera-{n:06}.mkv")),
                )
                .args(["-f", "null", "-"])
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        for n in 0..s.sealed {
            let out = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-xerror", "-i"])
                .arg(s.directory.join(format!("segment-{n:06}.mkv")))
                .args(["-f", "null", "-"])
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        let total = screen_spans.last().map(|v| v.end).unwrap_or(1_000_000);
        let linked = reference(&s.directory, 0, total.max(1_000_000))?;
        assert!(!linked.parts.is_empty());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
    fn ffmpeg_dual_camera_failure_preserves_screen() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let root =
            std::env::temp_dir().join(format!("ccb-dual-fail-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: hash(&ffmpeg)?.0,
            ffmpeg,
            destination: root.clone(),
            seconds: 15,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                name: "lavfi".into(),
            },
            camera: Some(CameraConfig {
                name: "short camera".into(),
                width: 640,
                height: 480,
                fps: 15,
            }),
        };
        let s = record_inner(
            config,
            Arc::new(AtomicBool::new(false)),
            |_| None,
            Input::DualShortCamera,
            2,
        )?;
        println!("{} {}", s.directory.display(), serde_json::to_string(&s)?);
        assert_eq!(s.state, "review");
        assert_eq!(s.camera_state.as_deref(), Some("failed"));
        assert!(
            s.warnings
                .iter()
                .any(|v| v == "摄像头录制中断：屏幕录像已保留，本次标记为待复核")
        );
        assert!(s.frames > 0 && s.sealed > 0);
        assert_eq!(s.sealed, segments::rows(&s.directory, true)?.len());
        assert!(s.directory.join("end.json").is_file());
        for n in 0..s.sealed {
            assert!(s.directory.join(format!("segment-{n:06}.mkv")).is_file());
        }
        let report = audit(&s.directory)?;
        println!("{report}");
        assert_eq!(report["needs_review"], true);
        assert_eq!(report["finalized"], false);
        assert_eq!(report["view"], "screen+camera");
        assert_eq!(report["parts"], json!(["screen", "camera"]));
        assert_eq!(report["camera"]["needs_review"], true);
        assert_eq!(report["camera"]["finalized"], false);
        assert!(!report["warnings"].as_array().unwrap().is_empty());
        let end: Value = load(&s.directory.join("end.json"))?;
        assert_eq!(end["camera"]["state"], "failed");
        assert_eq!(end["camera"]["encoder_ok"], false);
        assert!(!end["camera"]["error"].is_null());
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    #[ignore = "needs CCB_FFMPEG pointing to a trusted local executable"]
    fn ffmpeg_dual_first_frame_failure_removes_session() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let root =
            std::env::temp_dir().join(format!("ccb-dual-noframe-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: hash(&ffmpeg)?.0,
            ffmpeg,
            destination: root.clone(),
            seconds: 15,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 320,
                height: 240,
                name: "lavfi".into(),
            },
            camera: Some(CameraConfig {
                name: "broken camera".into(),
                width: 640,
                height: 480,
                fps: 15,
            }),
        };
        let err = match record_inner(
            config,
            Arc::new(AtomicBool::new(false)),
            |_| None,
            Input::DualFirstFrameFail,
            2,
        ) {
            Ok(_) => return Err("摄像头首帧失败时不应成功".into()),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, CAMERA_OPEN_ERROR);
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    #[ignore = "needs CCB_FFMPEG and CCB_TEST_CAMERA pointing to a real DirectShow video device"]
    fn ffmpeg_real_camera_roundtrip() -> Result<()> {
        let ffmpeg = PathBuf::from(std::env::var_os("CCB_FFMPEG").ok_or("CCB_FFMPEG")?);
        let camera = std::env::var("CCB_TEST_CAMERA")?;
        let sha = hash(&ffmpeg)?.0;
        let seconds: u32 = std::env::var("CCB_TEST_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(6);
        let stop_ms: u64 = std::env::var("CCB_TEST_STOP_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2600);
        let devices = list_cameras(&ffmpeg, &sha)?;
        assert!(devices.iter().any(|v| v == &camera), "camera not listed");
        let root =
            std::env::temp_dir().join(format!("ccb-dual-real-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let config = Config {
            executable_sha256: sha,
            ffmpeg,
            destination: root.clone(),
            seconds,
            monitor: Monitor {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
                name: "top-left corner".into(),
            },
            camera: Some(CameraConfig {
                name: camera,
                width: 640,
                height: 480,
                fps: 15,
            }),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stop_signal = stop.clone();
        let s = record_inner(
            config,
            stop,
            |state| {
                if state.elapsed_ms > stop_ms && state.camera_frames > 0 {
                    stop_signal.store(true, Ordering::Release);
                }
                None
            },
            Input::Screen,
            3600,
        )?;
        println!("{} {}", s.directory.display(), serde_json::to_string(&s)?);
        let report = audit(&s.directory)?;
        println!("{}", serde_json::to_string(&report)?);
        assert_eq!(s.state, "stopped");
        assert_eq!(s.camera_state.as_deref(), Some("stopped"));
        assert!(s.frames > 0 && s.sealed > 0 && s.camera_frames > 0 && s.camera_sealed > 0);
        assert_eq!(report["view"], "screen+camera");
        assert_eq!(report["parts"], json!(["screen", "camera"]));
        assert_eq!(report["finalized"], true);
        assert_eq!(report["needs_review"], false);
        assert!(report["camera"]["segments"].as_u64().is_some_and(|v| v > 0));
        assert!(s.directory.join("camera/camera-000000.mkv").is_file());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
