//! 蜂群 / BTFLy 双沙箱中心：Docker 沙箱状态检查与缺失镜像构建。
//!
//! - `sandbox-status`：只读探测 Docker 与两套沙箱镜像，返回
//!   `{ok, docker:{available,version,error?}, swarm:{ready,image,image_present,sandbox_layer,detail},
//!     btfly:{ready,images,missing,detail}, all_ready, checked_ms}`。
//! - `sandbox-prepare`：`target` 为 `swarm` / `btfly` / `all`（缺省 `all`），仅构建缺失镜像；
//!   Docker 不可用时直接返回明确错误，不尝试安装或启动 Docker。
//!
//! 约束：不读取、不输出任何凭据（构建日志尾部仅保留 ≤40 行并脱敏）；所有外部命令带超时，
//! 超时只终止本进程启动的子进程树，绝不触碰 Docker daemon 或已有镜像。
use crate::Result;
use crate::files::now;
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const SWARM_DEFAULT_IMAGE: &str = "ctf-sandbox:latest";
const BTFLY_VERSION: &str = "0.1.0";
const BTFLY_PROFILES: [&str; 6] = ["web", "crypto", "pwn", "reverse", "forensics", "misc"];
const DOCKER_VERSION_TIMEOUT: Duration = Duration::from_secs(6);
const DOCKER_INSPECT_TIMEOUT: Duration = Duration::from_secs(5);
/// `sandbox-prepare` 所有构建步骤共享的总时间上限。
const BUILD_BUDGET: Duration = Duration::from_secs(15 * 60);
const STATUS_MAX_BYTES: usize = 64 * 1024;
const BUILD_MAX_BYTES: usize = 2 * 1024 * 1024;
const LOG_TAIL_LINES: usize = 40;
const LOG_LINE_CHARS: usize = 400;
const PROXY_ENV: &str = "CCB_SANDBOX_BUILD_PROXY";
const DEFAULT_BUILD_PROXY: &str = "http://host.docker.internal:7890";

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// `local-request` 入口：按当前可执行文件解析安装布局。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    match op {
        "sandbox-status" => {
            if !args.is_empty() {
                return Err("sandbox-status 参数数量错误".into());
            }
            Ok(status_with(&RealRuntime, &layout, now()))
        }
        "sandbox-prepare" => {
            if args.len() > 1 {
                return Err("sandbox-prepare 参数数量错误".into());
            }
            let target = args.first().map(String::as_str).unwrap_or("all");
            let raw_proxy = std::env::var(PROXY_ENV).ok();
            let proxy = resolve_build_proxy(raw_proxy.as_deref());
            prepare_with(&RealRuntime, &layout, target, now(), proxy.as_deref())
        }
        _ => Err("无此沙箱命令".into()),
    }
}

/// 只读状态检查（测试可注入 runtime）。
fn status_with(runtime: &dyn SandboxRuntime, layout: &Layout, checked_ms: u64) -> Value {
    collect_status(runtime, layout).to_json(checked_ms)
}

// ---------------------------------------------------------------------------
// 镜像名与状态数据
// ---------------------------------------------------------------------------

/// BTFLy 的 7 个镜像：base 在前、六类专项在后（与 `images/build.ps1` 顺序一致）。
fn btfly_image_names() -> Vec<String> {
    let mut names = Vec::with_capacity(BTFLY_PROFILES.len() + 1);
    names.push(format!("ctf-agent-pi-base:{BTFLY_VERSION}"));
    for profile in BTFLY_PROFILES {
        names.push(format!("ctf-agent-pi-{profile}:{BTFLY_VERSION}"));
    }
    names
}

/// 从蜂群 `config.py` 解析 `sandbox_image` 默认值；无命中或无 `:tag` 时补 `:latest`。
fn parse_swarm_image(config: &str) -> Option<String> {
    let config = config.trim_start_matches('\u{feff}');
    for line in config.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("sandbox_image") else {
            continue;
        };
        let Some(first) = rest.chars().next() else {
            continue;
        };
        if !(first == ':' || first == '=' || first.is_whitespace()) {
            continue;
        }
        let Some(eq) = rest.find('=') else {
            continue;
        };
        let raw = rest[eq + 1..].trim();
        let raw = raw.split('#').next().unwrap_or("").trim();
        let value = if let Some(quote) = raw.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let body = &raw[1..];
            body.find(quote).map(|end| &body[..end]).unwrap_or("")
        } else {
            raw.split_whitespace().next().unwrap_or("")
        }
        .trim()
        .to_string();
        if value.is_empty()
            || value.len() > 200
            || value.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        return Some(normalize_image_tag(&value));
    }
    None
}

fn normalize_image_tag(image: &str) -> String {
    let last_slash = image.rfind('/').map(|i| i as isize).unwrap_or(-1);
    let has_tag = image.rfind(':').is_some_and(|i| i as isize > last_slash);
    if has_tag {
        image.to_string()
    } else {
        format!("{image}:latest")
    }
}

/// 读取 `<install>/01-Swarm/extension/backend/config.py` 的 `sandbox_image`，否则用默认 `ctf-sandbox:latest`。
fn resolve_swarm_image(layout: &Layout) -> String {
    let config = layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("backend")
        .join("config.py");
    fs::read_to_string(config)
        .ok()
        .as_deref()
        .and_then(parse_swarm_image)
        .unwrap_or_else(|| SWARM_DEFAULT_IMAGE.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DockerInfo {
    available: bool,
    version: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StatusData {
    docker: DockerInfo,
    swarm_image: String,
    swarm_present: bool,
    /// 按 `btfly_image_names()` 顺序的 (镜像名, 是否存在)。
    btfly_images: Vec<(String, bool)>,
}

impl StatusData {
    fn swarm_ready(&self) -> bool {
        self.docker.available && self.swarm_present
    }

    fn btfly_missing(&self) -> Vec<String> {
        self.btfly_images
            .iter()
            .filter(|(_, present)| !*present)
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn btfly_ready(&self) -> bool {
        self.docker.available && self.btfly_images.iter().all(|(_, present)| *present)
    }

    fn all_ready(&self) -> bool {
        self.swarm_ready() && self.btfly_ready()
    }

    fn target_ready(&self, target: PrepareTarget) -> bool {
        match target {
            PrepareTarget::Swarm => self.swarm_ready(),
            PrepareTarget::Btfly => self.btfly_ready(),
            PrepareTarget::All => self.all_ready(),
        }
    }

    fn missing_for(&self, target: PrepareTarget) -> Vec<String> {
        let mut out = Vec::new();
        if target.includes_swarm() && !self.swarm_present {
            out.push(self.swarm_image.clone());
        }
        if target.includes_btfly() {
            out.extend(self.btfly_missing());
        }
        out
    }

    fn to_json(&self, checked_ms: u64) -> Value {
        let docker_reason = self
            .docker
            .error
            .clone()
            .unwrap_or_else(|| "Docker 不可用".to_string());
        let swarm_ready = self.swarm_ready();
        let swarm_detail = if !self.docker.available {
            format!("Docker 不可用：{docker_reason}")
        } else if self.swarm_present {
            format!(
                "镜像 {} 已就绪，蜂群解题将在独立 Docker 容器中运行。",
                self.swarm_image
            )
        } else {
            format!("缺少镜像 {}，尚未构建。", self.swarm_image)
        };
        let missing = self.btfly_missing();
        let btfly_ready = self.btfly_ready();
        let btfly_detail = if !self.docker.available {
            format!("Docker 不可用：{docker_reason}")
        } else if missing.is_empty() {
            "7 个题型镜像（base + 六类）已就绪，BTFLy 解题将按题型在独立 Docker 容器中运行。"
                .to_string()
        } else {
            format!(
                "缺少 {} / {} 个题型镜像：{}。",
                missing.len(),
                self.btfly_images.len(),
                missing.join("、")
            )
        };
        let mut docker = Map::new();
        docker.insert("available".to_string(), json!(self.docker.available));
        docker.insert("version".to_string(), json!(self.docker.version));
        if let Some(error) = &self.docker.error {
            docker.insert("error".to_string(), json!(error));
        }
        let images: Vec<Value> = self
            .btfly_images
            .iter()
            .map(|(name, present)| json!({ "name": name, "present": present }))
            .collect();
        json!({
            "ok": self.docker.available,
            "docker": Value::Object(docker),
            "swarm": {
                "ready": swarm_ready,
                "image": self.swarm_image,
                "image_present": self.swarm_present,
                "sandbox_layer": "docker",
                "detail": swarm_detail,
            },
            "btfly": {
                "ready": btfly_ready,
                "images": images,
                "missing": missing,
                "detail": btfly_detail,
            },
            "all_ready": self.all_ready(),
            "checked_ms": checked_ms,
        })
    }
}

/// 探测 Docker 版本并逐镜像检查存在性；Docker 不可用时不做镜像检查（全部视为不存在）。
fn collect_status(runtime: &dyn SandboxRuntime, layout: &Layout) -> StatusData {
    let docker = match runtime.docker_version() {
        Ok(version) => DockerInfo {
            available: true,
            version: Some(version),
            error: None,
        },
        Err(error) => DockerInfo {
            available: false,
            version: None,
            error: Some(error),
        },
    };
    let swarm_image = resolve_swarm_image(layout);
    let mut swarm_present = false;
    let mut btfly_images: Vec<(String, bool)> = Vec::with_capacity(BTFLY_PROFILES.len() + 1);
    if docker.available {
        swarm_present = runtime.image_present(&swarm_image);
        for name in btfly_image_names() {
            let present = runtime.image_present(&name);
            btfly_images.push((name, present));
        }
    } else {
        for name in btfly_image_names() {
            btfly_images.push((name, false));
        }
    }
    StatusData {
        docker,
        swarm_image,
        swarm_present,
        btfly_images,
    }
}

// ---------------------------------------------------------------------------
// 运行时抽象：真实命令 / 测试替身
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct BuildOutcome {
    ok: bool,
    exit: Option<i32>,
    timed_out: bool,
    seconds: f64,
    output: String,
    spawn_error: Option<String>,
}

trait SandboxRuntime {
    fn docker_version(&self) -> std::result::Result<String, String>;
    fn image_present(&self, image: &str) -> bool;
    fn run_build(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> BuildOutcome;
}

struct RealRuntime;

impl SandboxRuntime for RealRuntime {
    fn docker_version(&self) -> std::result::Result<String, String> {
        let args = vec![
            "version".to_string(),
            "--format".to_string(),
            "{{.Server.Version}}".to_string(),
        ];
        let out = run_capture(
            "docker",
            &args,
            None,
            DOCKER_VERSION_TIMEOUT,
            STATUS_MAX_BYTES,
        );
        if let Some(error) = out.spawn_error {
            return Err(error);
        }
        if out.timed_out {
            return Err(format!(
                "Docker 响应超时（{} 秒）：daemon 未启动或无响应",
                DOCKER_VERSION_TIMEOUT.as_secs()
            ));
        }
        if out.ok {
            let version = first_nonempty_line(&out.stdout);
            return Ok(if version.is_empty() {
                "unknown".to_string()
            } else {
                version
            });
        }
        let detail = {
            let err = first_nonempty_line(&out.stderr);
            if err.is_empty() {
                first_nonempty_line(&out.stdout)
            } else {
                err
            }
        };
        let detail = clip_chars(&detail, 160);
        let code = out
            .exit
            .map(|c| c.to_string())
            .unwrap_or_else(|| "未知".to_string());
        if detail.is_empty() {
            Err(format!(
                "Docker daemon 未启动或无法连接（docker version 退出码 {code}）"
            ))
        } else {
            Err(format!("Docker daemon 未启动或无法连接：{detail}"))
        }
    }

    fn image_present(&self, image: &str) -> bool {
        let args = vec![
            "image".to_string(),
            "inspect".to_string(),
            image.to_string(),
        ];
        let out = run_capture(
            "docker",
            &args,
            None,
            DOCKER_INSPECT_TIMEOUT,
            STATUS_MAX_BYTES,
        );
        out.ok && !out.timed_out
    }

    fn run_build(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        timeout: Duration,
    ) -> BuildOutcome {
        let out = run_capture(program, args, Some(cwd), timeout, BUILD_MAX_BYTES);
        let output = out.combined();
        BuildOutcome {
            ok: out.ok,
            exit: out.exit,
            timed_out: out.timed_out,
            seconds: out.seconds,
            output,
            spawn_error: out.spawn_error,
        }
    }
}

// ---------------------------------------------------------------------------
// sandbox-prepare
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrepareTarget {
    Swarm,
    Btfly,
    All,
}

impl PrepareTarget {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "" | "all" => Ok(PrepareTarget::All),
            "swarm" => Ok(PrepareTarget::Swarm),
            "btfly" => Ok(PrepareTarget::Btfly),
            _ => Err("sandbox-prepare 目标无效（应为 swarm / btfly / all）".into()),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            PrepareTarget::Swarm => "swarm",
            PrepareTarget::Btfly => "btfly",
            PrepareTarget::All => "all",
        }
    }

    fn includes_swarm(self) -> bool {
        matches!(self, PrepareTarget::Swarm | PrepareTarget::All)
    }

    fn includes_btfly(self) -> bool {
        matches!(self, PrepareTarget::Btfly | PrepareTarget::All)
    }
}

#[derive(Clone, Debug)]
struct BuildStep {
    target: &'static str,
    label: String,
    images: Vec<String>,
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

/// `CCB_SANDBOX_BUILD_PROXY`：未设置 → 不加代理参数；`1`/`true`/空串 → 用本地默认代理；
/// 其余按代理 URL 使用；`0`/`false` 或含空白/控制字符 → 不加。
fn resolve_build_proxy(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.eq_ignore_ascii_case("false") || raw == "0" {
        return None;
    }
    if raw.is_empty() || raw.eq_ignore_ascii_case("true") || raw == "1" {
        return Some(DEFAULT_BUILD_PROXY.to_string());
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(raw.to_string())
}

/// 蜂群：`docker build -t <image> -f <Dockerfile.sandbox.local|Dockerfile.sandbox> [--build-arg ...] <extension>`。
fn plan_swarm_build(
    install_root: &Path,
    swarm_image: &str,
    proxy: Option<&str>,
) -> std::result::Result<BuildStep, String> {
    let extension = install_root.join("01-Swarm").join("extension");
    let sandbox_dir = extension.join("sandbox");
    let local = sandbox_dir.join("Dockerfile.sandbox.local");
    let plain = sandbox_dir.join("Dockerfile.sandbox");
    let dockerfile = if local.is_file() {
        local
    } else if plain.is_file() {
        plain
    } else {
        return Err(format!(
            "未找到蜂群沙箱 Dockerfile（{} 或 {}），无法构建 {swarm_image}",
            path_text(&local),
            path_text(&plain)
        ));
    };
    if !extension.is_dir() {
        return Err(format!("未找到蜂群扩展目录：{}", path_text(&extension)));
    }
    let mut args: Vec<String> = vec![
        "build".to_string(),
        "-t".to_string(),
        swarm_image.to_string(),
        "-f".to_string(),
        path_text(&dockerfile),
    ];
    if let Some(proxy) = proxy {
        args.push("--build-arg".to_string());
        args.push(format!("HTTP_PROXY={proxy}"));
        args.push("--build-arg".to_string());
        args.push(format!("HTTPS_PROXY={proxy}"));
    }
    args.push(path_text(&extension));
    Ok(BuildStep {
        target: "swarm",
        label: format!("蜂群沙箱镜像 {swarm_image}"),
        images: vec![swarm_image.to_string()],
        program: "docker".to_string(),
        args,
        cwd: extension,
    })
}

/// BTFLy：7 个镜像全部缺失且 `build.ps1` 存在时走 `build.ps1 -Version 0.1.0`；
/// 否则只对缺失项逐条 `docker build`（base 先、六类后），不动已有镜像。
fn plan_btfly_builds(
    install_root: &Path,
    missing: &[String],
) -> std::result::Result<Vec<BuildStep>, String> {
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let application = install_root.join("03-BTFly").join("application");
    let images = application.join("images");
    if !application.is_dir() {
        return Err(format!(
            "未找到 BTFLy 应用目录：{}",
            path_text(&application)
        ));
    }
    if !images.is_dir() {
        return Err(format!("未找到 BTFLy 镜像目录：{}", path_text(&images)));
    }
    let all_names = btfly_image_names();
    let all_missing = all_names
        .iter()
        .all(|name| missing.iter().any(|m| m == name));
    let build_ps1 = images.join("build.ps1");
    if all_missing && build_ps1.is_file() {
        let args = vec![
            "-NoProfile".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            path_text(&build_ps1),
            "-Version".to_string(),
            BTFLY_VERSION.to_string(),
        ];
        return Ok(vec![BuildStep {
            target: "btfly",
            label: "BTFLy 基础 + 六类专项镜像（build.ps1）".to_string(),
            images: all_names,
            program: "powershell.exe".to_string(),
            args,
            cwd: application,
        }]);
    }
    let base_image = format!("ctf-agent-pi-base:{BTFLY_VERSION}");
    let suffix = format!(":{BTFLY_VERSION}");
    let mut steps = Vec::new();
    for name in all_names {
        if !missing.iter().any(|m| m == &name) {
            continue;
        }
        let profile = if name == base_image {
            "base".to_string()
        } else {
            name.strip_prefix("ctf-agent-pi-")
                .and_then(|rest| rest.strip_suffix(&suffix))
                .unwrap_or("")
                .to_string()
        };
        if profile.is_empty() {
            return Err(format!("无法识别 BTFLy 镜像名：{name}"));
        }
        let dockerfile = images.join(&profile).join("Dockerfile");
        if !dockerfile.is_file() {
            return Err(format!(
                "未找到 BTFLy 镜像 Dockerfile：{}（{name}）",
                path_text(&dockerfile)
            ));
        }
        let args = vec![
            "build".to_string(),
            "--file".to_string(),
            path_text(&dockerfile),
            "--tag".to_string(),
            name.clone(),
            path_text(&application),
        ];
        steps.push(BuildStep {
            target: "btfly",
            label: format!("BTFLy 镜像 {name}"),
            images: vec![name],
            program: "docker".to_string(),
            args,
            cwd: application.clone(),
        });
    }
    Ok(steps)
}

fn prepare_with(
    runtime: &dyn SandboxRuntime,
    layout: &Layout,
    target_raw: &str,
    checked_ms: u64,
    proxy: Option<&str>,
) -> Result<Value> {
    let target = PrepareTarget::parse(target_raw)?;
    let status = collect_status(runtime, layout);
    let status_json = status.to_json(checked_ms);

    if !status.docker.available {
        let reason = status
            .docker
            .error
            .clone()
            .unwrap_or_else(|| "Docker 不可用".to_string());
        return Ok(json!({
            "ok": false,
            "target": target.as_str(),
            "already_ready": false,
            "error": format!(
                "Docker 不可用：{reason}。请先安装并启动 Docker Desktop 后重试；本操作不会自动安装或启动 Docker。"
            ),
            "built": [],
            "skipped": [],
            "steps": [],
            "log_tail": "",
            "status": status_json,
        }));
    }

    let mut skipped: Vec<String> = Vec::new();
    if target.includes_swarm() && status.swarm_present {
        skipped.push(status.swarm_image.clone());
    }
    if target.includes_btfly() {
        for (name, present) in &status.btfly_images {
            if *present {
                skipped.push(name.clone());
            }
        }
    }
    let missing = status.missing_for(target);
    if missing.is_empty() {
        return Ok(json!({
            "ok": true,
            "target": target.as_str(),
            "already_ready": true,
            "message": "目标沙箱镜像已齐备，无需构建。",
            "built": [],
            "skipped": skipped,
            "steps": [],
            "log_tail": "",
            "status": status_json,
        }));
    }

    let mut steps: Vec<BuildStep> = Vec::new();
    let mut plan_error: Option<String> = None;
    if target.includes_swarm() && !status.swarm_present {
        match plan_swarm_build(layout.install_root(), &status.swarm_image, proxy) {
            Ok(step) => steps.push(step),
            Err(error) => plan_error = Some(error),
        }
    }
    if plan_error.is_none() && target.includes_btfly() {
        let btfly_missing: Vec<String> = status
            .btfly_images
            .iter()
            .filter(|(_, present)| !*present)
            .map(|(name, _)| name.clone())
            .collect();
        if !btfly_missing.is_empty() {
            match plan_btfly_builds(layout.install_root(), &btfly_missing) {
                Ok(planned) => steps.extend(planned),
                Err(error) => plan_error = Some(error),
            }
        }
    }
    if let Some(error) = plan_error {
        return Ok(json!({
            "ok": false,
            "target": target.as_str(),
            "already_ready": false,
            "error": error,
            "built": [],
            "skipped": skipped,
            "steps": [],
            "log_tail": "",
            "status": status_json,
        }));
    }

    let started = Instant::now();
    let deadline = started + BUILD_BUDGET;
    let mut step_results: Vec<Value> = Vec::new();
    let mut built: Vec<String> = Vec::new();
    let mut all_ok = true;
    let mut failure: Option<String> = None;
    let mut combined_log = String::new();

    for step in &steps {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            all_ok = false;
            let message = format!(
                "构建超时（超过 {} 分钟上限）：{}",
                BUILD_BUDGET.as_secs() / 60,
                step.label
            );
            let mut row = json!({
                "target": step.target,
                "label": step.label,
                "images": &step.images,
                "ok": false,
                "exit": null,
                "timed_out": true,
                "seconds": 0.0,
            });
            row["error"] = json!(message);
            step_results.push(row);
            failure = Some(message);
            break;
        }
        let outcome = runtime.run_build(&step.program, &step.args, &step.cwd, remaining);
        if !outcome.output.is_empty() {
            if !combined_log.is_empty() {
                combined_log.push('\n');
            }
            combined_log.push_str(&outcome.output);
        }
        let mut row = json!({
            "target": step.target,
            "label": step.label,
            "images": &step.images,
            "ok": outcome.ok,
            "exit": outcome.exit,
            "timed_out": outcome.timed_out,
            "seconds": (outcome.seconds * 10.0).round() / 10.0,
        });
        if let Some(error) = &outcome.spawn_error {
            row["error"] = json!(error);
        }
        step_results.push(row);
        if outcome.ok {
            built.extend(step.images.iter().cloned());
        } else {
            all_ok = false;
            let message = if outcome.timed_out {
                format!(
                    "构建超时（超过 {} 分钟上限）：{}",
                    BUILD_BUDGET.as_secs() / 60,
                    step.label
                )
            } else if let Some(error) = &outcome.spawn_error {
                format!("构建失败：{}（{error}）", step.label)
            } else {
                let code = outcome
                    .exit
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "未知".to_string());
                format!("构建失败：{}（退出码 {code}）", step.label)
            };
            failure = Some(message);
            break;
        }
    }

    let final_status = collect_status(runtime, layout);
    let final_json = final_status.to_json(now());
    let ready = final_status.target_ready(target);
    if all_ok && !ready {
        all_ok = false;
        let still = final_status.missing_for(target);
        failure = Some(format!(
            "构建命令已结束，但目标镜像仍未就绪：{}。请查看构建日志尾部。",
            still.join("、")
        ));
    }
    let ok = all_ok && ready;

    let mut out = Map::new();
    out.insert("ok".to_string(), json!(ok));
    out.insert("target".to_string(), json!(target.as_str()));
    out.insert("already_ready".to_string(), json!(false));
    out.insert("built".to_string(), json!(&built));
    out.insert("skipped".to_string(), json!(&skipped));
    out.insert("steps".to_string(), Value::Array(step_results));
    out.insert(
        "log_tail".to_string(),
        json!(sanitize_log_tail(&combined_log)),
    );
    out.insert("status".to_string(), final_json);
    if ok {
        let message = if built.is_empty() {
            "目标沙箱已就绪。".to_string()
        } else {
            format!("已构建 {} 个镜像，目标沙箱已就绪。", built.len())
        };
        out.insert("message".to_string(), json!(message));
    } else {
        out.insert(
            "message".to_string(),
            json!("构建未完成；构建过程未改动已有镜像，修复问题后可重试。"),
        );
        out.insert(
            "error".to_string(),
            json!(failure.unwrap_or_else(|| "构建未完成".to_string())),
        );
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// 外部命令执行（隐藏窗口 + 超时 + 有界输出）
// ---------------------------------------------------------------------------

struct CmdCapture {
    ok: bool,
    exit: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
    spawn_error: Option<String>,
    seconds: f64,
}

impl CmdCapture {
    fn combined(&self) -> String {
        let mut out = self.stdout.clone();
        let err = self.stderr.trim_end();
        if !err.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(err);
        }
        out
    }
}

fn elapsed_secs(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 10.0).round() / 10.0
}

fn spawn_error_message(program: &str, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        if program.eq_ignore_ascii_case("docker") {
            "未找到 docker 命令（未安装 Docker Desktop，或 docker 不在 PATH 中）".to_string()
        } else if program.to_ascii_lowercase().starts_with("powershell") {
            "未找到 PowerShell（powershell.exe）".to_string()
        } else {
            format!("未找到命令 {program}")
        }
    } else {
        format!("无法启动 {program}：{error}")
    }
}

/// 读取管道直到 EOF：最多保留 `max_bytes`，超过后继续读并丢弃，避免子进程写满管道阻塞。
fn read_capped_into<R: Read>(pipe: Option<R>, max_bytes: usize, buf: &Mutex<Vec<u8>>) {
    let Some(mut pipe) = pipe else {
        return;
    };
    let mut chunk = [0u8; 8192];
    let mut total = 0usize;
    loop {
        let n = match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        if total < max_bytes {
            let take = (max_bytes - total).min(n);
            if let Ok(mut guard) = buf.lock() {
                guard.extend_from_slice(&chunk[..take]);
            }
            total += take;
        }
    }
}

fn snapshot(buf: &Mutex<Vec<u8>>) -> Vec<u8> {
    buf.lock().map(|guard| guard.clone()).unwrap_or_default()
}

fn wait_readers(rx: &mpsc::Receiver<()>, needed: usize, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut got = 0usize;
    while got < needed {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        match rx.recv_timeout(remaining) {
            Ok(()) => got += 1,
            Err(_) => return false,
        }
    }
    true
}

#[cfg(windows)]
fn taskkill_path() -> std::ffi::OsString {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(&root).join("System32").join("taskkill.exe");
        if candidate.is_file() {
            return candidate.into_os_string();
        }
    }
    std::ffi::OsString::from("taskkill")
}

/// 终止自己启动的子进程（Windows 用 `taskkill /T` 连同其子进程树一并终止）。
fn terminate_child(child: &mut Child) {
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let mut kill = Command::new(taskkill_path());
        kill.args(["/PID", &pid, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        use std::os::windows::process::CommandExt;
        kill.creation_flags(0x0800_0000);
        let _ = kill.status();
    }
    let _ = child.kill();
}

fn run_capture(
    program: &str,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
    max_bytes: usize,
) -> CmdCapture {
    let started = Instant::now();
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return CmdCapture {
                ok: false,
                exit: None,
                timed_out: false,
                stdout: String::new(),
                stderr: String::new(),
                spawn_error: Some(spawn_error_message(program, &error)),
                seconds: elapsed_secs(started),
            };
        }
    };
    let stdout_buf = Arc::new(Mutex::new(Vec::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let _out_reader = {
        let buf = Arc::clone(&stdout_buf);
        let tx = done_tx.clone();
        let pipe = child.stdout.take();
        thread::spawn(move || {
            read_capped_into(pipe, max_bytes, &buf);
            let _ = tx.send(());
        })
    };
    let _err_reader = {
        let buf = Arc::clone(&stderr_buf);
        let tx = done_tx;
        let pipe = child.stderr.take();
        thread::spawn(move || {
            read_capped_into(pipe, max_bytes, &buf);
            let _ = tx.send(());
        })
    };

    let deadline = started + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    terminate_child(&mut child);
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                terminate_child(&mut child);
                let _ = child.wait();
                break None;
            }
        }
    };

    if timed_out {
        // 子进程树可能仍短暂持有管道：稍等后取快照，不 join 读取线程以免无限阻塞。
        thread::sleep(Duration::from_millis(120));
        let stdout = snapshot(&stdout_buf);
        let stderr = snapshot(&stderr_buf);
        return CmdCapture {
            ok: false,
            exit: None,
            timed_out: true,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            spawn_error: None,
            seconds: elapsed_secs(started),
        };
    }

    let _ = wait_readers(&done_rx, 2, Duration::from_secs(2));
    let stdout = snapshot(&stdout_buf);
    let stderr = snapshot(&stderr_buf);
    let (ok, exit) = match status {
        Some(status) => (status.success(), status.code()),
        None => (false, None),
    };
    CmdCapture {
        ok,
        exit,
        timed_out: false,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        spawn_error: None,
        seconds: elapsed_secs(started),
    }
}

// ---------------------------------------------------------------------------
// 日志尾部脱敏
// ---------------------------------------------------------------------------

fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

fn first_nonempty_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn clip_line_tail(line: &str, max_chars: usize) -> String {
    let count = line.chars().count();
    if count <= max_chars {
        line.to_string()
    } else {
        let tail: String = line.chars().skip(count - max_chars).collect();
        format!("…{tail}")
    }
}

/// 去掉 ANSI 转义序列（ESC [ ... 终止字节）。
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn clean_key(raw: &str) -> &str {
    raw.trim_matches(|c: char| matches!(c, '"' | '\'' | '{' | '}' | ',' | '[' | ']' | '(' | ')'))
}

fn is_secret_keyword(raw: &str) -> bool {
    let key = clean_key(raw).trim_start_matches('-').to_ascii_lowercase();
    if key.is_empty() || key.len() > 64 {
        return false;
    }
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "authorization",
        "cookie",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

fn is_openai_key(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | '}' | ']'));
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("sk-")
        && trimmed.len() >= 12
        && trimmed[3..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// 把 URL 中 `://user:pass@host` 的凭据段替换为 `***`。
fn redact_url_userinfo(token: &str) -> String {
    let Some(scheme) = token.find("://") else {
        return token.to_string();
    };
    let rest_start = scheme + 3;
    let Some(at_rel) = token[rest_start..].find('@') else {
        return token.to_string();
    };
    let at = rest_start + at_rel;
    if at == rest_start {
        return token.to_string();
    }
    let mut out = String::with_capacity(token.len());
    out.push_str(&token[..rest_start]);
    out.push_str("***");
    out.push_str(&token[at..]);
    out
}

/// 逐 token 脱敏：`KEY=value` / `key: value` / `Bearer xxx` / `sk-...` / URL 凭据。
fn redact_line(line: &str) -> String {
    let mut out: Vec<String> = Vec::with_capacity(line.split_whitespace().count());
    let mut redact_next = false;
    for token in line.split_whitespace() {
        let lower = token
            .trim_matches(|c: char| matches!(c, '"' | '\'' | ','))
            .to_ascii_lowercase();
        if redact_next {
            if matches!(lower.as_str(), "bearer" | "basic" | "token") {
                out.push(token.to_string());
                continue;
            }
            redact_next = false;
            out.push("***".to_string());
            continue;
        }
        if matches!(lower.as_str(), "bearer" | "basic") {
            redact_next = true;
            out.push(token.to_string());
            continue;
        }
        if matches!(
            lower.as_str(),
            "authorization:"
                | "token:"
                | "apikey:"
                | "api_key:"
                | "api-key:"
                | "secret:"
                | "password:"
                | "passwd:"
                | "cookie:"
                | "set-cookie:"
        ) {
            redact_next = true;
            out.push(token.to_string());
            continue;
        }
        if let Some((lhs, _)) = token.split_once('=') {
            if is_secret_keyword(lhs) {
                out.push(format!("{lhs}=***"));
                continue;
            }
            out.push(redact_url_userinfo(token));
            continue;
        }
        if let Some((lhs, _)) = token
            .split_once(':')
            .filter(|(lhs, rhs)| !rhs.starts_with("//") && is_secret_keyword(lhs))
        {
            out.push(format!("{lhs}:***"));
            continue;
        }
        if is_openai_key(token) {
            out.push("sk-***".to_string());
            continue;
        }
        out.push(redact_url_userinfo(token));
    }
    out.join(" ")
}

/// 构建日志尾部：去 ANSI、逐行脱敏、每行限长，最多保留最后 40 行。
fn sanitize_log_tail(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let cleaned = strip_ansi(text).replace('\r', "\n");
    let lines: Vec<String> = cleaned
        .lines()
        .map(|line| line.trim_end())
        .filter(|line| !line.trim().is_empty())
        .map(redact_line)
        .map(|line| clip_line_tail(&line, LOG_LINE_CHARS))
        .collect();
    let start = lines.len().saturating_sub(LOG_TAIL_LINES);
    lines[start..].join("\n")
}

// ---------------------------------------------------------------------------
// 单测（不依赖真实 Docker）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-sandbox-{}-{}-{}",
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
                    .starts_with("ccb-sandbox-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn layout_for(root: &Path) -> Layout {
        Layout::resolve_with(&root.join("app").join("ccb-desktop.exe"), None)
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn swarm_tree(root: &Path) -> PathBuf {
        let extension = root.join("01-Swarm").join("extension");
        write_file(
            &extension.join("sandbox").join("Dockerfile.sandbox"),
            "FROM scratch\n",
        );
        write_file(
            &extension.join("sandbox").join("Dockerfile.sandbox.local"),
            "FROM scratch\n",
        );
        extension
    }

    fn btfly_tree(root: &Path) -> PathBuf {
        let application = root.join("03-BTFly").join("application");
        let images = application.join("images");
        for dir in [
            "base",
            "web",
            "crypto",
            "pwn",
            "reverse",
            "forensics",
            "misc",
        ] {
            write_file(&images.join(dir).join("Dockerfile"), "FROM scratch\n");
        }
        write_file(&images.join("build.ps1"), "param([string]$Version)\n");
        application
    }

    fn ok_outcome(output: &str) -> BuildOutcome {
        BuildOutcome {
            ok: true,
            exit: Some(0),
            timed_out: false,
            seconds: 0.2,
            output: output.to_string(),
            spawn_error: None,
        }
    }

    fn fail_outcome(output: &str) -> BuildOutcome {
        BuildOutcome {
            ok: false,
            exit: Some(1),
            timed_out: false,
            seconds: 0.3,
            output: output.to_string(),
            spawn_error: None,
        }
    }

    struct FakeRuntime {
        version: std::result::Result<String, String>,
        images: RefCell<HashSet<String>>,
        builds: RefCell<Vec<(String, Vec<String>, PathBuf)>>,
        outcomes: RefCell<VecDeque<BuildOutcome>>,
        inspect_calls: Cell<usize>,
        /// 成功构建后是否把对应镜像标记为已存在（默认 true；false 用于模拟“命令成功但镜像没出现”）。
        mark_on_ok: Cell<bool>,
    }

    impl FakeRuntime {
        fn new(version: std::result::Result<&str, &str>, images: &[&str]) -> Self {
            FakeRuntime {
                version: version.map(str::to_string).map_err(str::to_string),
                images: RefCell::new(images.iter().map(|s| s.to_string()).collect()),
                builds: RefCell::new(Vec::new()),
                outcomes: RefCell::new(VecDeque::new()),
                inspect_calls: Cell::new(0),
                mark_on_ok: Cell::new(true),
            }
        }

        fn with_all_images() -> Self {
            let mut images: Vec<String> = vec![SWARM_DEFAULT_IMAGE.to_string()];
            images.extend(btfly_image_names());
            let refs: Vec<&str> = images.iter().map(String::as_str).collect();
            Self::new(Ok("29.6.2"), &refs)
        }

        fn push_outcome(&self, outcome: BuildOutcome) {
            self.outcomes.borrow_mut().push_back(outcome);
        }

        fn build_count(&self) -> usize {
            self.builds.borrow().len()
        }
    }

    impl SandboxRuntime for FakeRuntime {
        fn docker_version(&self) -> std::result::Result<String, String> {
            self.version.clone()
        }

        fn image_present(&self, image: &str) -> bool {
            self.inspect_calls.set(self.inspect_calls.get() + 1);
            self.images.borrow().contains(image)
        }

        fn run_build(
            &self,
            program: &str,
            args: &[String],
            cwd: &Path,
            _timeout: Duration,
        ) -> BuildOutcome {
            self.builds
                .borrow_mut()
                .push((program.to_string(), args.to_vec(), cwd.to_path_buf()));
            let outcome = self
                .outcomes
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| ok_outcome(""));
            if outcome.ok && self.mark_on_ok.get() {
                let mut images = self.images.borrow_mut();
                match args.iter().position(|a| a == "-t" || a == "--tag") {
                    Some(pos) => {
                        if let Some(image) = args.get(pos + 1) {
                            images.insert(image.clone());
                        }
                    }
                    None => {
                        for name in btfly_image_names() {
                            images.insert(name);
                        }
                    }
                }
            }
            outcome
        }
    }

    #[test]
    fn status_reports_docker_unavailable_without_inspecting() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        let fake = FakeRuntime::new(
            Err("未找到 docker 命令（未安装 Docker Desktop，或 docker 不在 PATH 中）"),
            &[],
        );
        let status = collect_status(&fake, &layout);
        let value = status.to_json(1234);

        assert_eq!(value["ok"], false);
        assert_eq!(value["docker"]["available"], false);
        assert_eq!(value["docker"]["version"], Value::Null);
        assert!(
            value["docker"]["error"]
                .as_str()
                .unwrap()
                .contains("未找到 docker")
        );
        assert_eq!(value["swarm"]["ready"], false);
        assert_eq!(value["swarm"]["image"], "ctf-sandbox:latest");
        assert_eq!(value["swarm"]["image_present"], false);
        assert_eq!(value["swarm"]["sandbox_layer"], "docker");
        assert!(
            value["swarm"]["detail"]
                .as_str()
                .unwrap()
                .contains("Docker 不可用")
        );
        assert_eq!(value["btfly"]["ready"], false);
        let images = value["btfly"]["images"].as_array().unwrap();
        assert_eq!(images.len(), 7);
        assert!(images.iter().all(|i| i["present"] == false));
        assert_eq!(value["btfly"]["missing"].as_array().unwrap().len(), 7);
        assert!(
            value["btfly"]["detail"]
                .as_str()
                .unwrap()
                .contains("Docker 不可用")
        );
        assert_eq!(value["all_ready"], false);
        assert_eq!(value["checked_ms"], 1234);
        assert_eq!(fake.inspect_calls.get(), 0);
    }

    #[test]
    fn status_reflects_partial_and_full_readiness() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());

        // 只有蜂群镜像：蜂群就绪，BTFLy 缺 7 个。
        let fake = FakeRuntime::new(Ok("29.6.2"), &["ctf-sandbox:latest"]);
        let partial = collect_status(&fake, &layout).to_json(10);
        assert_eq!(partial["ok"], true);
        assert_eq!(partial["docker"]["available"], true);
        assert_eq!(partial["docker"]["version"], "29.6.2");
        assert!(partial["docker"].get("error").is_none());
        assert_eq!(partial["swarm"]["ready"], true);
        assert_eq!(partial["swarm"]["image_present"], true);
        assert_eq!(partial["btfly"]["ready"], false);
        assert_eq!(partial["btfly"]["missing"].as_array().unwrap().len(), 7);
        assert_eq!(partial["all_ready"], false);

        // 全部镜像齐备。
        let fake = FakeRuntime::with_all_images();
        let full = collect_status(&fake, &layout).to_json(11);
        assert_eq!(full["ok"], true);
        assert_eq!(full["swarm"]["ready"], true);
        assert_eq!(full["btfly"]["ready"], true);
        assert_eq!(full["btfly"]["missing"], json!([]));
        assert_eq!(full["all_ready"], true);
        let images = full["btfly"]["images"].as_array().unwrap();
        assert_eq!(images[0]["name"], "ctf-agent-pi-base:0.1.0");
        assert_eq!(images[6]["name"], "ctf-agent-pi-misc:0.1.0");
        assert!(images.iter().all(|i| i["present"] == true));
        assert_eq!(fake.inspect_calls.get(), 8);
    }

    #[test]
    fn btfly_image_names_are_base_then_six_profiles() {
        assert_eq!(
            btfly_image_names(),
            vec![
                "ctf-agent-pi-base:0.1.0",
                "ctf-agent-pi-web:0.1.0",
                "ctf-agent-pi-crypto:0.1.0",
                "ctf-agent-pi-pwn:0.1.0",
                "ctf-agent-pi-reverse:0.1.0",
                "ctf-agent-pi-forensics:0.1.0",
                "ctf-agent-pi-misc:0.1.0",
            ]
        );
    }

    #[test]
    fn parse_swarm_image_handles_config_variants() {
        assert_eq!(
            parse_swarm_image("    sandbox_image: str = \"ctf-sandbox\"\n"),
            Some("ctf-sandbox:latest".to_string())
        );
        assert_eq!(
            parse_swarm_image("  sandbox_image: str = \"my/swarm-img:1.2\"  # 覆盖镜像\n"),
            Some("my/swarm-img:1.2".to_string())
        );
        assert_eq!(
            parse_swarm_image("sandbox_image = 'foo'\n"),
            Some("foo:latest".to_string())
        );
        assert_eq!(
            parse_swarm_image("sandbox_image: str = \"registry:5000/team/swarm\"\n"),
            Some("registry:5000/team/swarm:latest".to_string())
        );
        assert_eq!(
            parse_swarm_image("# sandbox_image: str = \"commented\"\n"),
            None
        );
        assert_eq!(parse_swarm_image("max_attempts: int = 3\n"), None);
        assert_eq!(parse_swarm_image("sandbox_image: str = \"\"\n"), None);
        assert_eq!(
            parse_swarm_image("sandbox_image: str = \"bad image\"\n"),
            None
        );
        assert_eq!(parse_swarm_image("sandbox_image_extra = \"nope\"\n"), None);
        assert_eq!(parse_swarm_image(""), None);
    }

    #[test]
    fn status_reads_swarm_image_from_install_config() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        write_file(
            &temp
                .path()
                .join("01-Swarm")
                .join("extension")
                .join("backend")
                .join("config.py"),
            "class Settings(BaseSettings):\n    sandbox_image: str = \"custom-swarm:2.0\"\n",
        );
        let fake = FakeRuntime::new(Ok("29.6.2"), &["custom-swarm:2.0"]);
        let status = collect_status(&fake, &layout);
        assert_eq!(status.swarm_image, "custom-swarm:2.0");
        assert!(status.swarm_present);
        let value = status.to_json(1);
        assert_eq!(value["swarm"]["image"], "custom-swarm:2.0");
        assert_eq!(value["swarm"]["ready"], true);
    }

    #[test]
    fn resolve_build_proxy_interprets_env_values() {
        assert_eq!(resolve_build_proxy(None), None);
        assert_eq!(
            resolve_build_proxy(Some("1")),
            Some("http://host.docker.internal:7890".to_string())
        );
        assert_eq!(
            resolve_build_proxy(Some("true")),
            Some("http://host.docker.internal:7890".to_string())
        );
        assert_eq!(
            resolve_build_proxy(Some("")),
            Some("http://host.docker.internal:7890".to_string())
        );
        assert_eq!(
            resolve_build_proxy(Some("http://127.0.0.1:7890")),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(resolve_build_proxy(Some("0")), None);
        assert_eq!(resolve_build_proxy(Some("false")), None);
        assert_eq!(resolve_build_proxy(Some("bad value")), None);
    }

    #[test]
    fn plan_swarm_build_prefers_local_dockerfile_and_orders_args() {
        let temp = Temp::new();
        let extension = swarm_tree(temp.path());

        let step = plan_swarm_build(temp.path(), "ctf-sandbox:latest", None).unwrap();
        assert_eq!(step.program, "docker");
        assert_eq!(step.cwd, extension);
        assert_eq!(step.images, vec!["ctf-sandbox:latest".to_string()]);
        let local = extension.join("sandbox").join("Dockerfile.sandbox.local");
        assert_eq!(
            step.args,
            vec![
                "build".to_string(),
                "-t".to_string(),
                "ctf-sandbox:latest".to_string(),
                "-f".to_string(),
                path_text(&local),
                path_text(&extension),
            ]
        );

        let proxied = plan_swarm_build(
            temp.path(),
            "ctf-sandbox:latest",
            Some("http://host.docker.internal:7890"),
        )
        .unwrap();
        assert_eq!(
            proxied.args,
            vec![
                "build".to_string(),
                "-t".to_string(),
                "ctf-sandbox:latest".to_string(),
                "-f".to_string(),
                path_text(&local),
                "--build-arg".to_string(),
                "HTTP_PROXY=http://host.docker.internal:7890".to_string(),
                "--build-arg".to_string(),
                "HTTPS_PROXY=http://host.docker.internal:7890".to_string(),
                path_text(&extension),
            ]
        );

        // 没有 .local 时回退 Dockerfile.sandbox。
        fs::remove_file(&local).unwrap();
        let fallback = plan_swarm_build(temp.path(), "ctf-sandbox:latest", None).unwrap();
        let plain = extension.join("sandbox").join("Dockerfile.sandbox");
        assert!(fallback.args.contains(&path_text(&plain)));

        // 两个 Dockerfile 都不存在 → 明确报错。
        fs::remove_file(&plain).unwrap();
        let err = plan_swarm_build(temp.path(), "ctf-sandbox:latest", None).unwrap_err();
        assert!(err.contains("Dockerfile"), "{err}");
    }

    #[test]
    fn plan_btfly_builds_only_missing_images() {
        let temp = Temp::new();
        let application = btfly_tree(temp.path());
        let images = application.join("images");

        // 只缺 web：只构建 web，不走 build.ps1，不重建 base。
        let one = plan_btfly_builds(temp.path(), &["ctf-agent-pi-web:0.1.0".to_string()]).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].program, "docker");
        assert_eq!(one[0].cwd, application);
        assert_eq!(
            one[0].args,
            vec![
                "build".to_string(),
                "--file".to_string(),
                path_text(&images.join("web").join("Dockerfile")),
                "--tag".to_string(),
                "ctf-agent-pi-web:0.1.0".to_string(),
                path_text(&application),
            ]
        );

        // 只缺 base + pwn：两条，base 先。
        let two = plan_btfly_builds(
            temp.path(),
            &[
                "ctf-agent-pi-pwn:0.1.0".to_string(),
                "ctf-agent-pi-base:0.1.0".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].images, vec!["ctf-agent-pi-base:0.1.0".to_string()]);
        assert_eq!(two[1].images, vec!["ctf-agent-pi-pwn:0.1.0".to_string()]);
        assert_eq!(
            two[0].args,
            vec![
                "build".to_string(),
                "--file".to_string(),
                path_text(&images.join("base").join("Dockerfile")),
                "--tag".to_string(),
                "ctf-agent-pi-base:0.1.0".to_string(),
                path_text(&application),
            ]
        );

        // 全部缺失且 build.ps1 存在：单步 powershell。
        let all_missing = btfly_image_names();
        let ps = plan_btfly_builds(temp.path(), &all_missing).unwrap();
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].program, "powershell.exe");
        assert_eq!(ps[0].cwd, application);
        assert_eq!(ps[0].images.len(), 7);
        assert_eq!(ps[0].args[0], "-NoProfile");
        assert_eq!(ps[0].args[1], "-ExecutionPolicy");
        assert_eq!(ps[0].args[2], "Bypass");
        assert_eq!(ps[0].args[3], "-File");
        assert_eq!(ps[0].args[4], path_text(&images.join("build.ps1")));
        assert_eq!(ps[0].args[5], "-Version");
        assert_eq!(ps[0].args[6], "0.1.0");

        // build.ps1 不存在：逐条 docker build，base 在最前，共 7 条。
        fs::remove_file(images.join("build.ps1")).unwrap();
        let seven = plan_btfly_builds(temp.path(), &all_missing).unwrap();
        assert_eq!(seven.len(), 7);
        assert_eq!(seven[0].images, vec!["ctf-agent-pi-base:0.1.0".to_string()]);
        assert_eq!(seven[6].images, vec!["ctf-agent-pi-misc:0.1.0".to_string()]);
        assert!(seven.iter().all(|s| s.program == "docker"));

        // 空缺失列表 → 无步骤。
        assert!(plan_btfly_builds(temp.path(), &[]).unwrap().is_empty());

        // Dockerfile 缺失 → 明确报错。
        fs::remove_file(images.join("crypto").join("Dockerfile")).unwrap();
        let err =
            plan_btfly_builds(temp.path(), &["ctf-agent-pi-crypto:0.1.0".to_string()]).unwrap_err();
        assert!(err.contains("Dockerfile"), "{err}");
    }

    #[test]
    fn prepare_reports_docker_unavailable_without_building() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        swarm_tree(temp.path());
        btfly_tree(temp.path());
        let fake = FakeRuntime::new(Err("Docker daemon 未启动或无法连接：pipe not found"), &[]);
        let value = prepare_with(&fake, &layout, "all", 100, None).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["target"], "all");
        assert_eq!(value["already_ready"], false);
        assert!(value["error"].as_str().unwrap().contains("Docker 不可用"));
        assert!(
            value["error"]
                .as_str()
                .unwrap()
                .contains("不会自动安装或启动 Docker")
        );
        assert_eq!(value["log_tail"], "");
        assert_eq!(value["steps"], json!([]));
        assert_eq!(value["status"]["docker"]["available"], false);
        assert_eq!(fake.build_count(), 0);
    }

    #[test]
    fn prepare_returns_already_ready_without_building() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        let fake = FakeRuntime::with_all_images();
        let value = prepare_with(&fake, &layout, "all", 100, None).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["already_ready"], true);
        assert_eq!(value["built"], json!([]));
        assert_eq!(value["steps"], json!([]));
        assert_eq!(value["log_tail"], "");
        assert_eq!(value["skipped"].as_array().unwrap().len(), 8);
        assert_eq!(value["status"]["all_ready"], true);
        assert_eq!(fake.build_count(), 0);

        // 只检查 swarm（已存在）时同样 already_ready，且 skipped 只含蜂群镜像。
        let value = prepare_with(&fake, &layout, "swarm", 100, None).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["already_ready"], true);
        assert_eq!(value["skipped"], json!(["ctf-sandbox:latest"]));
        assert_eq!(fake.build_count(), 0);
    }

    #[test]
    fn prepare_builds_only_missing_swarm_image() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        let extension = swarm_tree(temp.path());
        let btfly = btfly_image_names();
        let btfly_refs: Vec<&str> = btfly.iter().map(String::as_str).collect();
        let fake = FakeRuntime::new(Ok("29.6.2"), &btfly_refs);
        fake.push_outcome(ok_outcome("STEP 1/2: building ctf-sandbox\nDONE\n"));

        let value = prepare_with(
            &fake,
            &layout,
            "swarm",
            100,
            Some("http://host.docker.internal:7890"),
        )
        .unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["already_ready"], false);
        assert_eq!(value["built"], json!(["ctf-sandbox:latest"]));
        assert_eq!(value["skipped"], json!([]));
        assert_eq!(value["steps"].as_array().unwrap().len(), 1);
        assert_eq!(value["steps"][0]["ok"], true);
        assert_eq!(value["steps"][0]["target"], "swarm");
        assert_eq!(value["steps"][0]["exit"], 0);
        assert!(value["log_tail"].as_str().unwrap().contains("DONE"));
        assert_eq!(value["status"]["all_ready"], true);

        let builds = fake.builds.borrow();
        assert_eq!(builds.len(), 1);
        assert_eq!(builds[0].0, "docker");
        assert_eq!(builds[0].2, extension);
        let args = &builds[0].1;
        assert_eq!(args[0], "build");
        assert_eq!(args[1], "-t");
        assert_eq!(args[2], "ctf-sandbox:latest");
        assert!(args.contains(&"HTTP_PROXY=http://host.docker.internal:7890".to_string()));
    }

    #[test]
    fn prepare_builds_all_missing_btfly_via_build_ps1() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        let application = btfly_tree(temp.path());
        let fake = FakeRuntime::new(Ok("29.6.2"), &["ctf-sandbox:latest"]);
        fake.push_outcome(ok_outcome("Building base\nBuilding web\n"));

        let value = prepare_with(&fake, &layout, "btfly", 100, None).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["built"].as_array().unwrap().len(), 7);
        assert_eq!(value["skipped"], json!([]));
        assert_eq!(value["steps"].as_array().unwrap().len(), 1);
        assert_eq!(value["steps"][0]["ok"], true);
        assert_eq!(value["status"]["btfly"]["ready"], true);
        assert_eq!(value["status"]["swarm"]["ready"], true);

        let builds = fake.builds.borrow();
        assert_eq!(builds.len(), 1);
        assert_eq!(builds[0].0, "powershell.exe");
        assert_eq!(builds[0].2, application);
        assert_eq!(builds[0].1[3], "-File");
    }

    #[test]
    fn prepare_builds_only_missing_btfly_profiles_when_base_present() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        btfly_tree(temp.path());
        let fake = FakeRuntime::new(
            Ok("29.6.2"),
            &[
                "ctf-sandbox:latest",
                "ctf-agent-pi-base:0.1.0",
                "ctf-agent-pi-web:0.1.0",
                "ctf-agent-pi-crypto:0.1.0",
                "ctf-agent-pi-reverse:0.1.0",
                "ctf-agent-pi-forensics:0.1.0",
                "ctf-agent-pi-misc:0.1.0",
            ],
        );
        fake.push_outcome(ok_outcome("pwn built\n"));

        let value = prepare_with(&fake, &layout, "all", 100, None).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["built"], json!(["ctf-agent-pi-pwn:0.1.0"]));
        assert_eq!(value["skipped"].as_array().unwrap().len(), 7);
        assert_eq!(value["steps"].as_array().unwrap().len(), 1);
        assert_eq!(value["status"]["all_ready"], true);

        let builds = fake.builds.borrow();
        assert_eq!(builds.len(), 1);
        assert_eq!(builds[0].0, "docker");
        assert_eq!(builds[0].1[0], "build");
        assert!(builds[0].1.contains(&"ctf-agent-pi-pwn:0.1.0".to_string()));
    }

    #[test]
    fn prepare_failure_is_reported_with_redacted_log_tail() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        swarm_tree(temp.path());
        let fake = FakeRuntime::with_all_images();
        // 让蜂群镜像缺失，触发构建失败。
        fake.images.borrow_mut().remove(SWARM_DEFAULT_IMAGE);
        fake.push_outcome(fail_outcome(
            "starting build\nAPI_KEY=supersecret123\nAuthorization: Bearer abc.def.ghi\nerror: boom\n",
        ));

        let value = prepare_with(&fake, &layout, "swarm", 100, None).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["already_ready"], false);
        assert_eq!(value["built"], json!([]));
        assert_eq!(value["steps"][0]["ok"], false);
        assert_eq!(value["steps"][0]["exit"], 1);
        assert!(value["error"].as_str().unwrap().contains("构建失败"));
        assert!(value["error"].as_str().unwrap().contains("退出码 1"));
        let log = value["log_tail"].as_str().unwrap();
        assert!(log.contains("error: boom"), "{log}");
        assert!(!log.contains("supersecret123"), "{log}");
        assert!(log.contains("API_KEY=***"), "{log}");
        assert!(log.contains("Bearer ***"), "{log}");
        assert_eq!(value["status"]["swarm"]["ready"], false);
    }

    #[test]
    fn prepare_timeout_is_reported_truthfully() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        swarm_tree(temp.path());
        let fake = FakeRuntime::with_all_images();
        fake.images.borrow_mut().remove(SWARM_DEFAULT_IMAGE);
        fake.push_outcome(BuildOutcome {
            ok: false,
            exit: None,
            timed_out: true,
            seconds: 900.0,
            output: "partial output\n".to_string(),
            spawn_error: None,
        });

        let value = prepare_with(&fake, &layout, "swarm", 100, None).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["steps"][0]["timed_out"], true);
        assert!(value["error"].as_str().unwrap().contains("超时"));
        assert!(
            value["log_tail"]
                .as_str()
                .unwrap()
                .contains("partial output")
        );
        assert_eq!(value["status"]["swarm"]["ready"], false);
    }

    #[test]
    fn prepare_reports_missing_dockerfile() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        // 既无 Dockerfile 也无配置：镜像缺失但无法构建。
        let fake = FakeRuntime::new(Ok("29.6.2"), &[]);
        let value = prepare_with(&fake, &layout, "swarm", 100, None).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["already_ready"], false);
        assert!(
            value["error"]
                .as_str()
                .unwrap()
                .contains("未找到蜂群沙箱 Dockerfile"),
            "{}",
            value["error"]
        );
        assert_eq!(fake.build_count(), 0);
    }

    #[test]
    fn prepare_fails_when_build_exits_zero_but_image_still_missing() {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        swarm_tree(temp.path());
        let fake = FakeRuntime::with_all_images();
        fake.images.borrow_mut().remove(SWARM_DEFAULT_IMAGE);
        // 构建命令退出码 0，但假 runtime 不补镜像：模拟“命令成功但镜像仍未出现”。
        fake.mark_on_ok.set(false);
        fake.push_outcome(ok_outcome("build finished\n"));
        let value = prepare_with(&fake, &layout, "swarm", 100, None).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["steps"][0]["ok"], true);
        assert_eq!(value["status"]["swarm"]["ready"], false);
        assert!(
            value["error"].as_str().unwrap().contains("仍未就绪"),
            "{}",
            value["error"]
        );
    }

    #[test]
    fn sanitize_log_tail_keeps_last_forty_lines_and_redacts_secrets() {
        let mut text = String::new();
        for i in 0..100 {
            text.push_str(&format!("line {i}\n"));
        }
        let tail = sanitize_log_tail(&text);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 40);
        assert_eq!(lines[0], "line 60");
        assert_eq!(lines[39], "line 99");

        let secrets = concat!(
            "docker build -t ctf-sandbox:latest -f Dockerfile.sandbox .\n",
            "API_KEY=supersecret123 TOKEN=abc999 password: hunter2\n",
            "Authorization: Bearer abc.def.ghi\n",
            "Bearer topsecret\n",
            "OPENAI_API_KEY=\"sk-1234567890abcdef\"\n",
            "HTTP_PROXY=http://user:pass@host.docker.internal:7890\n",
            "http://host.docker.internal:7890/v1/models ok\n",
            "\u{1b}[31mERROR\u{1b}[0m build failed\n",
        );
        let out = sanitize_log_tail(secrets);
        assert!(
            out.contains("docker build -t ctf-sandbox:latest -f Dockerfile.sandbox ."),
            "{out}"
        );
        assert!(!out.contains("supersecret123"), "{out}");
        assert!(!out.contains("abc999"), "{out}");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(!out.contains("abc.def.ghi"), "{out}");
        assert!(!out.contains("topsecret"), "{out}");
        assert!(!out.contains("sk-1234567890abcdef"), "{out}");
        assert!(out.contains("API_KEY=***"), "{out}");
        assert!(out.contains("TOKEN=***"), "{out}");
        assert!(out.contains("password: ***"), "{out}");
        assert!(out.contains("Authorization: Bearer ***"), "{out}");
        assert!(out.contains("Bearer ***"), "{out}");
        assert!(
            out.contains("HTTP_PROXY=http://***@host.docker.internal:7890"),
            "{out}"
        );
        assert!(
            out.contains("http://host.docker.internal:7890/v1/models ok"),
            "{out}"
        );
        assert!(out.contains("ERROR build failed"), "{out}");
        assert!(!out.contains('\u{1b}'), "{out}");

        assert_eq!(sanitize_log_tail("   \n\n"), "");
    }

    #[test]
    fn request_validates_arguments() {
        let err = request("sandbox-status", &["extra".to_string()]).unwrap_err();
        assert!(err.to_string().contains("参数数量错误"), "{err}");
        let err = request(
            "sandbox-prepare",
            &["swarm".to_string(), "btfly".to_string()],
        )
        .unwrap_err();
        assert!(err.to_string().contains("参数数量错误"), "{err}");
        let err = request("sandbox-prepare", &["bogus".to_string()]).unwrap_err();
        assert!(err.to_string().contains("目标无效"), "{err}");
        let err = request("sandbox-unknown", &[]).unwrap_err();
        assert!(err.to_string().contains("无此沙箱命令"), "{err}");
    }
}
