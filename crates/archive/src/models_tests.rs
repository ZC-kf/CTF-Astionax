//! 模型中心 v2 单元测试：旧数据回填、enabled_models、绑定校验、绑定应用、console-ai 思考深度。

use super::*;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

static SEQ: AtomicU64 = AtomicU64::new(0);
const SECRET_A: &str = "sk-test-secret-a1";
const SECRET_B: &str = "sk-test-secret-b2";

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ccb-models-v2-{}-{}-{}",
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
                .starts_with("ccb-models-v2-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

struct Fx {
    _t: Temp,
    layout: Layout,
    secret_dir: PathBuf,
}

impl Fx {
    fn new() -> Self {
        let t = Temp::new();
        let exe = t
            .path()
            .join("02-Control")
            .join("app")
            .join("ccb-desktop.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let layout = Layout::resolve_with(&exe, None);
        assert_eq!(layout.install_root(), t.path());
        let secret_dir = t.path().join("secrets");
        Self {
            _t: t,
            layout,
            secret_dir,
        }
    }
    fn op(&self, op: &str, args: &[&str]) -> Result<Value> {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        request_at(&self.layout, &self.secret_dir, op, &owned)
    }
    fn env(&self, app: &str) -> PathBuf {
        env_path(&self.layout, app).unwrap()
    }
    fn write_env(&self, app: &str, text: &str) {
        let path = self.env(app);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
    }
    fn read_env(&self, app: &str) -> String {
        fs::read_to_string(self.env(app)).unwrap()
    }
    fn save(&self, iface: Value) -> Value {
        self.op("models-save-interface", &[&iface.to_string()])
            .unwrap()["interface"]
            .clone()
    }
    #[allow(clippy::too_many_arguments)]
    fn add_iface(
        &self,
        alias: &str,
        vendor: &str,
        protocol: &str,
        base_url: &str,
        models: &[&str],
        enabled: Option<&[&str]>,
        secret: Option<&str>,
    ) -> String {
        let mut v = iface_with(alias, vendor, protocol, base_url, models);
        if let Some(list) = enabled {
            v["enabled_models"] = json!(list);
        }
        let saved = self.save(v);
        let id = saved["id"].as_str().unwrap().to_string();
        if let Some(secret) = secret {
            self.op("models-set-secret", &[&id, secret]).unwrap();
        }
        id
    }
    fn stored(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(models_path(&self.layout)).unwrap()).unwrap()
    }
    fn write_stored(&self, value: &Value) {
        write_models(&self.layout, value).unwrap();
    }
}

fn iface_with(
    alias: &str,
    vendor: &str,
    protocol: &str,
    base_url: &str,
    model_ids: &[&str],
) -> Value {
    let models: Vec<Value> = model_ids
        .iter()
        .map(|id| json!({"id": id, "label": id}))
        .collect();
    json!({
        "id": "",
        "alias": alias,
        "vendor": vendor,
        "protocol": protocol,
        "base_url": base_url,
        "account": "测试账户",
        "group": "默认",
        "enabled": true,
        "models": models,
        "notes": ""
    })
}

struct MockSeq {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockSeq {
    fn start(responses: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handle = thread::spawn(move || {
            for (status, body) in responses {
                let started = std::time::Instant::now();
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            if stop_flag.load(Ordering::Relaxed)
                                || started.elapsed() > Duration::from_secs(10)
                            {
                                return;
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => return,
                    }
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let mut raw: Vec<u8> = Vec::new();
                let mut head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                while head_end.is_none() {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                        }
                    }
                }
                if let Some(end) = head_end {
                    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                    let content_len = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while raw.len() < end + content_len {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => raw.extend_from_slice(&buf[..n]),
                        }
                    }
                }
                captured
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&raw).to_string());
                let head = format!(
                    "HTTP/1.1 {status} MOCK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
        });
        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }
    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockSeq {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 接受连接后保持不响应，用于超时分支测试（超时由调用方传入的短超时触发）。
struct MockHang {
    port: u16,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockHang {
    fn start(hold_ms: u64) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let handle = thread::spawn(move || {
            let started = std::time::Instant::now();
            let mut held: Vec<std::net::TcpStream> = Vec::new();
            while !flag.load(Ordering::Relaxed)
                && started.elapsed() < Duration::from_millis(hold_ms)
            {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf);
                        held.push(stream);
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
            while !flag.load(Ordering::Relaxed)
                && started.elapsed() < Duration::from_millis(hold_ms)
            {
                thread::sleep(Duration::from_millis(10));
            }
            drop(held);
        });
        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }
    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for MockHang {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn request_body(req: &str) -> Value {
    let body = req.split("\r\n\r\n").nth(1).unwrap_or("");
    serde_json::from_str(body).unwrap()
}

fn chat_ok(text: &str) -> (u16, String) {
    (
        200,
        json!({"choices": [{"message": {"content": text}}], "usage": {"total_tokens": 12}})
            .to_string(),
    )
}

#[test]
fn legacy_assignments_backfill_and_enabled_models_info_are_read_only() {
    let fx = Fx::new();
    let id = fx.add_iface(
        "legacy-chat",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let mut raw = fx.stored();
    raw["apps"]["console"] =
        json!({"interface": id, "model": "deepseek-chat", "saved_ms": now(), "last_check": null});
    raw["apps"]["swarm"] = json!({"interface": id, "model": "claude-sdk/claude-opus-4-6/max", "saved_ms": now(), "last_check": null});
    raw["apps"]["btfly"] = json!({"interface": id, "model": "deepseek-reasoner", "saved_ms": now(), "last_check": null});
    fx.write_stored(&raw);
    let before = fs::read_to_string(models_path(&fx.layout)).unwrap();

    let info = fx.op("models-info", &[]).unwrap();
    // enabled_models 回填显示（旧字段保留）
    let shown = &info["interfaces"][0];
    assert_eq!(
        shown["enabled_models"],
        json!(["deepseek-chat", "deepseek-reasoner"])
    );
    assert_eq!(shown["models"][0]["id"], "deepseek-chat");
    assert!(shown.get("models").is_some());
    // console 三用途同旧 apps.console
    for role in ["agent", "assistant", "autopilot"] {
        assert_eq!(info["assignments"]["console"][role]["interface"], json!(id));
        assert_eq!(
            info["assignments"]["console"][role]["model"],
            "deepseek-chat"
        );
        assert_eq!(info["assignments"]["console"][role]["reasoning"], "off");
    }
    // swarm：旧 CLI 规格拆 backend / model / effort
    assert_eq!(
        info["assignments"]["swarm"]["models"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let row = &info["assignments"]["swarm"]["models"][0];
    assert_eq!(row["backend"], "claude-sdk");
    assert_eq!(row["interface"], Value::Null);
    assert_eq!(row["model"], "claude-opus-4-6");
    assert_eq!(row["reasoning"], "max");
    assert_eq!(row["enabled"], true);
    assert_eq!(
        info["assignments"]["swarm"]["coordinator"],
        json!({"backend":"basic"})
    );
    // btfly 默认档位由旧 apps.btfly 推导
    let profile = &info["assignments"]["btfly"]["profiles"][0];
    assert_eq!(profile["name"], "default");
    assert_eq!(profile["interface"], json!(id));
    assert_eq!(profile["model"], "deepseek-reasoner");
    assert_eq!(profile["default"], true);
    assert!(profile.get("reasoning").is_none());
    // models-info 不写盘
    assert_eq!(fs::read_to_string(models_path(&fx.layout)).unwrap(), before);
    // 旧 apps 状态保留
    assert!(info["apps"]["console"]["status"].is_object());
    assert!(info["apps"]["swarm"]["status"].is_object());
    assert!(info["apps"]["btfly"]["status"].is_object());
    assert!(info["bindings"]["console"]["roles"]["agent"].is_object());
    assert_eq!(info["bindings"]["btfly"]["reasoning_supported"], false);
    assert!(
        info["bindings"]["btfly"]["reasoning_note"]
            .as_str()
            .unwrap()
            .contains("不支持")
    );

    // 旧 api 规格 + 旧 btfly 清空
    let mut raw = fx.stored();
    raw["apps"]["swarm"] =
        json!({"interface": id, "model": "deepseek-chat", "saved_ms": now(), "last_check": null});
    raw["apps"]["btfly"] =
        json!({"interface": null, "model": null, "saved_ms": null, "last_check": null});
    raw["apps"]["console"] =
        json!({"interface": null, "model": null, "saved_ms": null, "last_check": null});
    fx.write_stored(&raw);
    let info = fx.op("models-info", &[]).unwrap();
    let row = &info["assignments"]["swarm"]["models"][0];
    assert_eq!(row["backend"], "api");
    assert_eq!(row["interface"], json!(id));
    assert_eq!(row["model"], "deepseek-chat");
    assert_eq!(row["reasoning"], "medium");
    assert_eq!(info["assignments"]["btfly"]["profiles"], json!([]));
    assert_eq!(
        info["assignments"]["console"]["assistant"],
        json!({"interface":null,"model":"","reasoning":"off"})
    );

    // codex/无 effort 回填
    let mut raw = fx.stored();
    raw["apps"]["swarm"] =
        json!({"interface": id, "model": "codex/gpt-5.4", "saved_ms": now(), "last_check": null});
    fx.write_stored(&raw);
    let info = fx.op("models-info", &[]).unwrap();
    let row = &info["assignments"]["swarm"]["models"][0];
    assert_eq!(row["backend"], "codex");
    assert_eq!(row["interface"], Value::Null);
    assert_eq!(row["model"], "gpt-5.4");
    assert_eq!(row["reasoning"], "medium");
}

#[test]
fn enabled_models_save_and_binding_membership_rejection() {
    let fx = Fx::new();
    let mut v = iface_with(
        "sel",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["m1", "m2"],
    );
    v["enabled_models"] = json!(["m2", "manual-x", "m2"]);
    let saved = fx.save(v);
    assert_eq!(saved["enabled_models"], json!(["m2", "manual-x"]));
    let id = saved["id"].as_str().unwrap().to_string();
    fx.op("models-set-secret", &[&id, SECRET_A]).unwrap();

    // 更新时不带 enabled_models 保留旧值
    let mut upd = saved.clone();
    upd.as_object_mut().unwrap().remove("enabled_models");
    upd["notes"] = json!("改备注");
    let updated = fx.save(upd);
    assert_eq!(updated["enabled_models"], json!(["m2", "manual-x"]));

    // 非法 enabled_models
    for bad in [
        json!("m1"),
        json!([1]),
        json!([""]),
        json!([{"id": "m1"}]),
        json!(["a b"]),
        json!(["x".repeat(301)]),
    ] {
        let mut v = iface_with(
            "sel-bad",
            "openai",
            "openai-chat",
            "https://api.openai.com/v1",
            &["m1"],
        );
        v["enabled_models"] = bad;
        assert!(
            fx.op("models-save-interface", &[&v.to_string()]).is_err(),
            "非法 enabled_models 应被拒绝"
        );
    }

    // enabled_models 存在但模型未列入 → 三类绑定都拒绝
    let bad_patches = [
        json!({"console":{"agent":{"interface":id,"model":"m1","reasoning":"off"}}}),
        json!({"swarm":{"models":[{"backend":"api","interface":id,"model":"m1","reasoning":"medium"}]}}),
        json!({"btfly":{"profiles":[{"name":"default","interface":id,"model":"m1","supports_images":false,"default":true}]}}),
    ];
    for patch in bad_patches {
        let mut full = patch.clone();
        full["apply"] = json!(false);
        let err = fx
            .op("models-binding-set", &[&full.to_string()])
            .unwrap_err();
        assert!(
            err.to_string().contains("已启用模型"),
            "应因未启用模型被拒绝：{err}"
        );
    }
    // 手填模型 manual-x 属于 enabled_models → 允许
    let ok = fx
        .op(
            "models-binding-set",
            &[&json!({"apply":false,"console":{"agent":{"interface":id,"model":"manual-x","reasoning":"low"}}})
                .to_string()],
        )
        .unwrap();
    assert_eq!(ok["assignments"]["console"]["agent"]["model"], "manual-x");
    assert_eq!(ok["assignments"]["console"]["agent"]["reasoning"], "low");

    // 无 enabled_models 时回退 interface.models[].id
    let legacy_id = fx.add_iface(
        "legacy-sel",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["only-a"],
        None,
        Some(SECRET_A),
    );
    let err = fx
        .op(
            "models-binding-set",
            &[&json!({"apply":false,"console":{"assistant":{"interface":legacy_id,"model":"only-b","reasoning":"off"}}})
                .to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("已启用模型"), "{err}");
    fx.op(
        "models-binding-set",
        &[&json!({"apply":false,"console":{"assistant":{"interface":legacy_id,"model":"only-a","reasoning":"off"}}})
            .to_string()],
    )
    .unwrap();
}

#[test]
fn binding_set_validates_multi_models_atomically_and_mirrors_legacy_apps() {
    let fx = Fx::new();
    let id_a = fx.add_iface(
        "ds",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let id_b = fx.add_iface(
        "oai",
        "openai",
        "responses",
        "https://api.openai.com/v1",
        &["gpt-5.4", "gpt-5.4-mini"],
        Some(&["gpt-5.4"]),
        Some(SECRET_B),
    );

    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": id_a, "model": "deepseek-reasoner", "reasoning": "high"},
            "assistant": {"interface": id_b, "model": "gpt-5.4", "reasoning": "off"}
        },
        "swarm": {
            "models": [
                {"backend": "api", "interface": id_a, "model": "deepseek-chat", "reasoning": "medium"},
                {"backend": "api", "interface": id_b, "model": "gpt-5.4", "reasoning": "low"},
                {"backend": "claude-sdk", "interface": null, "model": "claude-opus-4-6", "reasoning": "max"},
                {"backend": "codex", "model": "gpt-5.4-mini", "reasoning": "high"}
            ],
            "coordinator": {"backend": "codex", "model": "gpt-5.4", "reasoning": "high"}
        },
        "btfly": {
            "profiles": [
                {"name": "DeepSeek", "interface": id_a, "model": "deepseek-chat", "supports_images": false},
                {"name": "vision", "interface": id_b, "model": "gpt-5.4", "supports_images": true, "default": true}
            ]
        }
    });
    let out = fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["apply_requested"], false);
    let a = &out["assignments"];
    assert_eq!(a["console"]["agent"]["model"], "deepseek-reasoner");
    assert_eq!(a["console"]["agent"]["reasoning"], "high");
    assert_eq!(a["console"]["assistant"]["reasoning"], "off");
    assert_eq!(
        a["console"]["autopilot"],
        json!({"interface":null,"model":"","reasoning":"off"})
    );
    assert_eq!(a["swarm"]["models"].as_array().unwrap().len(), 4);
    assert_eq!(a["swarm"]["coordinator"]["backend"], "codex");
    assert_eq!(a["swarm"]["coordinator"]["reasoning"], "high");
    let profiles = a["btfly"]["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 2);
    assert_eq!(profiles[0]["name"], "deepseek");
    assert_eq!(profiles[0]["default"], false);
    assert_eq!(profiles[1]["name"], "vision");
    assert_eq!(profiles[1]["default"], true);
    assert!(profiles[0].get("reasoning").is_none());
    assert!(a["updated_ms"].as_u64().is_some());

    // 写盘 schema 不变，旧 apps 镜像
    let stored = fx.stored();
    assert_eq!(stored["schema"], "ccb-models/1");
    assert_eq!(stored["apps"]["console"]["interface"], json!(id_a));
    assert_eq!(stored["apps"]["console"]["model"], "deepseek-reasoner");
    assert_eq!(stored["apps"]["swarm"]["interface"], json!(id_a));
    assert_eq!(stored["apps"]["swarm"]["model"], "deepseek-chat");
    assert_eq!(stored["apps"]["btfly"]["interface"], json!(id_b));
    assert_eq!(stored["apps"]["btfly"]["model"], "gpt-5.4");
    // apply:false 不写任何 env / ccb_models.json
    assert!(!fx.env("swarm").exists());
    assert!(!fx.env("btfly").exists());
    assert!(
        !fx.layout
            .install_root()
            .join("01-Swarm")
            .join("extension")
            .join("ccb_models.json")
            .exists()
    );

    // 部分更新保持其它段；清除某用途
    let out2 = fx
        .op(
            "models-binding-set",
            &[&json!({"apply":false,"console":{"assistant":{"reasoning":"low"}}}).to_string()],
        )
        .unwrap();
    assert_eq!(
        out2["assignments"]["console"]["assistant"]["reasoning"],
        "low"
    );
    assert_eq!(
        out2["assignments"]["console"]["agent"]["model"],
        "deepseek-reasoner"
    );
    assert_eq!(
        out2["assignments"]["swarm"]["models"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        out2["assignments"]["btfly"]["profiles"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let out3 = fx
        .op(
            "models-binding-set",
            &[&json!({"apply":false,"console":{"agent":{"interface":null,"model":"","reasoning":"off"}}})
                .to_string()],
        )
        .unwrap();
    assert_eq!(
        out3["assignments"]["console"]["agent"],
        json!({"interface":null,"model":"","reasoning":"off"})
    );
    assert_eq!(
        out3["assignments"]["console"]["assistant"]["reasoning"],
        "low"
    );

    // 引用中的接口不可删除
    let del = fx.op("models-delete-interface", &[&id_a]).unwrap_err();
    assert!(del.to_string().contains("正被以下端引用"), "{del}");

    // 无 default 时自动把第一个设为默认
    let out4 = fx
        .op(
            "models-binding-set",
            &[&json!({"apply":false,"btfly":{"profiles":[
                {"name":"one","interface":id_a,"model":"deepseek-chat","supports_images":false},
                {"name":"two","interface":id_b,"model":"gpt-5.4","supports_images":true}
            ]}})
            .to_string()],
        )
        .unwrap();
    let profiles = out4["assignments"]["btfly"]["profiles"].as_array().unwrap();
    assert_eq!(profiles[0]["default"], true);
    assert_eq!(profiles[1]["default"], false);

    // 原子失败：任何非法输入都不写盘
    let before = fs::read_to_string(models_path(&fx.layout)).unwrap();
    let mut too_many_rows = Vec::new();
    for _ in 0..13 {
        too_many_rows
            .push(json!({"backend":"claude-sdk","model":"claude-opus-4-6","reasoning":"medium"}));
    }
    let mut too_many_profiles = Vec::new();
    for i in 0..9 {
        too_many_profiles.push(json!({"name": format!("p{i}"), "interface": id_a, "model": "deepseek-chat", "supports_images": false}));
    }
    let bad_patches = vec![
        json!({"apply":false,"console":{"agent":{"interface":id_a,"model":"deepseek-chat","reasoning":"max"}}}),
        json!({"apply":false,"console":{"agent":{"interface":id_a,"model":"not-enabled","reasoning":"off"}}}),
        json!({"apply":false,"console":{"agent":{"interface":"int-deadbeef","model":"x","reasoning":"off"}}}),
        json!({"apply":false,"console":{"agent":{"interface":id_a,"model":"","reasoning":"off"}}}),
        json!({"apply":false,"console":{"bogus":{"interface":id_a,"model":"deepseek-chat","reasoning":"off"}}}),
        json!({"apply":false,"swarm":{"models":[]}}),
        json!({"apply":false,"swarm":{"models": too_many_rows}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":null,"model":"deepseek-chat","reasoning":"medium"}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":id_b,"model":"gpt-5.4-mini","reasoning":"medium"}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"off"}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"claude-sdk","interface":id_a,"model":"claude-opus-4-6","reasoning":"high"}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"codex","interface":null,"model":"org/gpt","reasoning":"high"}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"medium","enabled":false}]}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"medium"}],"coordinator":{"backend":"api","model":"x","reasoning":"high"}}}),
        json!({"apply":false,"swarm":{"models":[{"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"medium"}],"coordinator":{"backend":"claude","model":"bad/model","reasoning":"high"}}}),
        json!({"apply":false,"btfly":{"profiles":[]}}),
        json!({"apply":false,"btfly":{"profiles": too_many_profiles}}),
        json!({"apply":false,"btfly":{"profiles":[{"name":"Same","interface":id_a,"model":"deepseek-chat"},{"name":"same","interface":id_a,"model":"deepseek-chat"}]}}),
        json!({"apply":false,"btfly":{"profiles":[{"name":"a","interface":id_a,"model":"deepseek-chat","default":true},{"name":"b","interface":id_a,"model":"deepseek-chat","default":true}]}}),
        json!({"apply":false,"btfly":{"profiles":[{"name":"has space","interface":id_a,"model":"deepseek-chat"}]}}),
        json!({"apply":false,"btfly":{"profiles":[{"name":"ok","interface":id_b,"model":"gpt-5.4-mini"}]}}),
        json!({"apply":false,"btfly":{"profiles":[{"name":"ok","interface":"int-deadbeef","model":"m"}]}}),
    ];
    for patch in bad_patches {
        assert!(
            fx.op("models-binding-set", &[&patch.to_string()]).is_err(),
            "应拒绝非法绑定：{patch}"
        );
        assert_eq!(
            fs::read_to_string(models_path(&fx.layout)).unwrap(),
            before,
            "失败不得写盘：{patch}"
        );
    }
    assert!(fx.op("models-binding-set", &["not json"]).is_err());
    assert!(fx.op("models-binding-set", &["[]"]).is_err());
    assert!(fx.op("models-binding-set", &[]).is_err());
    assert!(fx.op("models-binding-apply", &["a", "b"]).is_err());
    assert!(fx.op("models-binding-apply", &["[]"]).is_err());
}

#[test]
fn swarm_binding_apply_writes_ccb_models_json_and_env_without_leaking_secrets() {
    let fx = Fx::new();
    let id_a = fx.add_iface(
        "ds",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let id_b = fx.add_iface(
        "oai",
        "openai",
        "responses",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_B),
    );
    let id_c = fx.add_iface(
        "nokey",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        None,
    );
    fx.write_env(
        "swarm",
        "# 蜂群注释\nANTHROPIC_API_KEY=keep-anthropic\nCUSTOM_FLAG=keep-me\nCCB_MODEL_KEY_M9=stale\nOLD_MANAGED=stale\n",
    );
    let mut raw = fx.stored();
    raw["managed_env"] = json!({"swarm": ["CCB_MODEL_KEY_M9", "OLD_MANAGED"]});
    fx.write_stored(&raw);

    let patch = json!({
        "apply": true,
        "swarm": {
            "models": [
                {"backend":"api","interface":id_a,"model":"deepseek-reasoner","reasoning":"high"},
                {"backend":"api","interface":id_b,"model":"gpt-5.4","reasoning":"low"},
                {"backend":"claude-sdk","interface":null,"model":"claude-opus-4-6","reasoning":"max"},
                {"backend":"codex","interface":null,"model":"gpt-5.4-mini","reasoning":"medium"},
                {"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"medium","enabled":false}
            ],
            "coordinator": {"backend":"claude","model":"claude-opus-4-6","reasoning":"high"}
        }
    });
    let out = fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let swarm = &out["results"]["swarm"];
    assert_eq!(swarm["applied"], true);
    assert_eq!(swarm["restart_required"], true);
    assert_eq!(
        swarm["specs"],
        json!([
            "api/m1/high",
            "api/m2/low",
            "claude-sdk/claude-opus-4-6/max",
            "codex/gpt-5.4-mini/medium"
        ])
    );
    assert_eq!(swarm["models_count"], 4);
    assert_eq!(swarm["max_models"], 4);
    assert_eq!(swarm["missing_secret"], json!([]));
    assert_eq!(swarm["profiles"].as_array().unwrap().len(), 2);
    // 结果与 JSON 不得含密钥明文
    assert!(!out.to_string().contains(SECRET_A));
    assert!(!out.to_string().contains(SECRET_B));
    assert_eq!(out["results"]["btfly"]["skipped"], true);
    assert!(!fx.env("btfly").exists());

    let ccb_path = fx
        .layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json");
    let ccb_text = fs::read_to_string(&ccb_path).unwrap();
    assert!(!ccb_text.contains(SECRET_A));
    assert!(!ccb_text.contains(SECRET_B));
    let ccb: Value = serde_json::from_str(&ccb_text).unwrap();
    assert_eq!(ccb["schema"], "ccb-swarm-models/1");
    assert_eq!(ccb["max_models"], 4);
    let profiles = ccb["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 2);
    assert_eq!(profiles[0]["id"], "m1");
    assert_eq!(profiles[0]["interface"], json!(id_a));
    assert_eq!(profiles[0]["model"], "deepseek-reasoner");
    assert_eq!(profiles[0]["base_url"], "https://api.deepseek.com/v1");
    assert_eq!(profiles[0]["protocol"], "openai-chat");
    assert_eq!(profiles[0]["vendor"], "deepseek");
    assert_eq!(profiles[0]["reasoning"], "high");
    assert_eq!(profiles[0]["api_key_env"], "CCB_MODEL_KEY_M1");
    assert_eq!(profiles[0]["vision"], false);
    assert_eq!(profiles[1]["id"], "m2");
    assert_eq!(profiles[1]["interface"], json!(id_b));
    assert_eq!(profiles[1]["protocol"], "openai-responses");
    assert_eq!(profiles[1]["api_key_env"], "CCB_MODEL_KEY_M2");
    assert_eq!(
        ccb["coordinator"],
        json!({"backend":"claude","model":"claude-opus-4-6","reasoning":"high"})
    );

    let env = fx.read_env("swarm");
    assert!(env.contains("# 蜂群注释"));
    assert!(env.contains("CUSTOM_FLAG=keep-me"));
    assert!(env.contains("ANTHROPIC_API_KEY=keep-anthropic"));
    assert!(env.contains("CCB_MODELS_FILE=ccb_models.json"));
    assert!(env.contains(
        "SWARM_MODELS=api/m1/high,api/m2/low,claude-sdk/claude-opus-4-6/max,codex/gpt-5.4-mini/medium"
    ));
    assert!(env.contains(&format!("CCB_MODEL_KEY_M1={SECRET_A}")));
    assert!(env.contains(&format!("CCB_MODEL_KEY_M2={SECRET_B}")));
    assert!(env.contains(&format!("OPENAI_API_KEY={SECRET_A}")));
    assert!(!env.contains("CCB_MODEL_KEY_M9"));
    assert!(!env.contains("OLD_MANAGED"));
    let doc = EnvDoc::parse(&env);
    assert_eq!(doc.get("CCB_MODEL_KEY_M2").as_deref(), Some(SECRET_B));
    assert!(swarm["backup"].is_string());
    assert_eq!(out["bindings"]["swarm"]["applied"], true);

    // 第二次仅保留一个 API 行：旧托管键被清理、新密钥写入、JSON 同步
    let patch2 = json!({
        "apply": true,
        "swarm": {"models": [{"backend":"api","interface":id_b,"model":"gpt-5.4","reasoning":"medium"}]}
    });
    let out2 = fx.op("models-binding-set", &[&patch2.to_string()]).unwrap();
    assert_eq!(out2["results"]["swarm"]["specs"], json!(["api/m1/medium"]));
    let env2 = fx.read_env("swarm");
    let doc2 = EnvDoc::parse(&env2);
    assert_eq!(
        doc2.get("CCB_MODELS_FILE").as_deref(),
        Some("ccb_models.json")
    );
    assert_eq!(doc2.get("SWARM_MODELS").as_deref(), Some("api/m1/medium"));
    assert_eq!(doc2.get("CCB_MODEL_KEY_M1").as_deref(), Some(SECRET_B));
    assert_eq!(doc2.get("CCB_MODEL_KEY_M2"), None);
    assert_eq!(doc2.get("CUSTOM_FLAG").as_deref(), Some("keep-me"));
    let ccb2: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    assert_eq!(ccb2["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(ccb2["profiles"][0]["interface"], json!(id_b));
    assert_eq!(ccb2["profiles"][0]["reasoning"], "medium");

    // 缺密钥：仍写配置与 specs，但标记 missing_secret 且不写该行密钥；不伪造 applied
    let patch3 = json!({
        "apply": true,
        "swarm": {"models": [
            {"backend":"api","interface":id_a,"model":"deepseek-chat","reasoning":"medium"},
            {"backend":"api","interface":id_c,"model":"gpt-5.4","reasoning":"high"}
        ]}
    });
    let out3 = fx.op("models-binding-set", &[&patch3.to_string()]).unwrap();
    let swarm3 = &out3["results"]["swarm"];
    assert_eq!(swarm3["applied"], true);
    assert_eq!(swarm3["missing_secret"], json!([id_c]));
    assert_eq!(out3["bindings"]["swarm"]["applied"], false);
    assert_eq!(out3["bindings"]["swarm"]["missing_secret"], json!([id_c]));
    let env3 = fx.read_env("swarm");
    let doc3 = EnvDoc::parse(&env3);
    assert!(doc3.get("CCB_MODEL_KEY_M2").is_none());
    assert_eq!(doc3.get("CCB_MODEL_KEY_M1").as_deref(), Some(SECRET_A));
    assert!(!out3.to_string().contains(SECRET_A));

    // binding-apply 独立 op：先 apply:false 保存，再调用 apply
    let patch4 = json!({
        "apply": false,
        "swarm": {"models": [{"backend":"api","interface":id_b,"model":"gpt-5.4","reasoning":"max"}]}
    });
    fx.op("models-binding-set", &[&patch4.to_string()]).unwrap();
    let applied = fx.op("models-binding-apply", &["{}"]).unwrap();
    assert_eq!(applied["results"]["swarm"]["specs"], json!(["api/m1/max"]));
    assert_eq!(applied["results"]["swarm"]["restart_required"], true);
    assert_eq!(applied["results"]["btfly"]["skipped"], true);
    assert_eq!(applied["bindings"]["swarm"]["applied"], true);
    assert!(fx.op("models-binding-apply", &[]).is_ok());
}

#[test]
fn btfly_multi_profiles_env_unknown_keys_cleanup_and_external_detection() {
    let fx = Fx::new();
    let id_a = fx.add_iface(
        "ds",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let id_b = fx.add_iface(
        "vision",
        "openai",
        "openai-chat",
        "https://vision.example.com/v1",
        &["gpt-4o"],
        None,
        Some(SECRET_B),
    );
    let id_c = fx.add_iface(
        "nokey",
        "openai",
        "openai-chat",
        "https://nokey.example.com/v1",
        &["gpt-4o-mini"],
        None,
        None,
    );
    fx.write_env(
        "btfly",
        "# BTFLy 本地配置\nCTF_UPSTREAM_MODEL_BASE_URL=https://old.example.invalid/v1\nCTF_UPSTREAM_MODEL_API_KEY=old-placeholder-key\nCTF_MODEL_ID=old-model\nCTF_MODEL_INCLUDE_STREAM_USAGE=false\nCUSTOM_FLAG=keep-me\n",
    );
    let patch = json!({
        "apply": true,
        "btfly": {"profiles": [
            {"name": "DeepSeek", "interface": id_a, "model": "deepseek-chat", "supports_images": false, "default": true},
            {"name": "vision", "interface": id_b, "model": "gpt-4o", "supports_images": true}
        ]}
    });
    let out = fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let btfly = &out["results"]["btfly"];
    assert_eq!(btfly["applied"], true);
    assert_eq!(btfly["restart_required"], true);
    assert_eq!(btfly["default"], "deepseek");
    assert_eq!(btfly["ctf_models"], json!(["deepseek", "vision"]));
    assert_eq!(btfly["external_multi_model_detected"], false);
    assert_eq!(btfly["reasoning_supported"], false);
    assert!(btfly["reasoning_note"].as_str().unwrap().contains("不支持"));
    assert_eq!(btfly["missing_secret"], json!([]));
    assert!(!out.to_string().contains(SECRET_A));
    assert!(!out.to_string().contains(SECRET_B));

    let env = fx.read_env("btfly");
    let doc = EnvDoc::parse(&env);
    assert!(env.contains("# BTFLy 本地配置"));
    assert_eq!(doc.get("CUSTOM_FLAG").as_deref(), Some("keep-me"));
    assert_eq!(doc.get("CTF_MODELS").as_deref(), Some("deepseek,vision"));
    assert_eq!(doc.get("CTF_DEFAULT_MODEL").as_deref(), Some("deepseek"));
    assert_eq!(
        doc.get("CTF_MODEL_DEEPSEEK_BASE_URL").as_deref(),
        Some("https://api.deepseek.com/v1")
    );
    assert_eq!(
        doc.get("CTF_MODEL_DEEPSEEK_API_KEY").as_deref(),
        Some(SECRET_A)
    );
    assert_eq!(
        doc.get("CTF_MODEL_DEEPSEEK_ID").as_deref(),
        Some("deepseek-chat")
    );
    assert_eq!(
        doc.get("CTF_MODEL_DEEPSEEK_SUPPORTS_IMAGES").as_deref(),
        Some("false")
    );
    assert_eq!(
        doc.get("CTF_MODEL_VISION_BASE_URL").as_deref(),
        Some("https://vision.example.com/v1")
    );
    assert_eq!(
        doc.get("CTF_MODEL_VISION_API_KEY").as_deref(),
        Some(SECRET_B)
    );
    assert_eq!(doc.get("CTF_MODEL_VISION_ID").as_deref(), Some("gpt-4o"));
    assert_eq!(
        doc.get("CTF_MODEL_VISION_SUPPORTS_IMAGES").as_deref(),
        Some("true")
    );
    // 旧单模型镜像
    assert_eq!(
        doc.get("CTF_UPSTREAM_MODEL_BASE_URL").as_deref(),
        Some("https://api.deepseek.com/v1")
    );
    assert_eq!(
        doc.get("CTF_UPSTREAM_MODEL_API_KEY").as_deref(),
        Some(SECRET_A)
    );
    assert_eq!(doc.get("CTF_MODEL_ID").as_deref(), Some("deepseek-chat"));
    assert_eq!(
        doc.get("CTF_MODEL_SUPPORTS_IMAGES").as_deref(),
        Some("false")
    );
    // 已有 CTF_MODEL_INCLUDE_STREAM_USAGE=false 不被覆盖
    assert_eq!(
        doc.get("CTF_MODEL_INCLUDE_STREAM_USAGE").as_deref(),
        Some("false")
    );
    assert!(btfly["backup"].is_string());
    assert_eq!(out["bindings"]["btfly"]["applied"], true);
    assert_eq!(out["bindings"]["btfly"]["reasoning_supported"], false);

    // 改为单档位：旧档位托管键被清理，未知键仍保留
    let patch2 = json!({
        "apply": true,
        "btfly": {"profiles": [
            {"name": "solo", "interface": id_b, "model": "gpt-4o", "supports_images": true, "default": true}
        ]}
    });
    let out2 = fx.op("models-binding-set", &[&patch2.to_string()]).unwrap();
    assert_eq!(out2["results"]["btfly"]["ctf_models"], json!(["solo"]));
    let env2 = fx.read_env("btfly");
    let doc2 = EnvDoc::parse(&env2);
    assert_eq!(doc2.get("CTF_MODELS").as_deref(), Some("solo"));
    assert_eq!(doc2.get("CTF_DEFAULT_MODEL").as_deref(), Some("solo"));
    assert_eq!(
        doc2.get("CTF_MODEL_SOLO_BASE_URL").as_deref(),
        Some("https://vision.example.com/v1")
    );
    assert_eq!(
        doc2.get("CTF_MODEL_SOLO_API_KEY").as_deref(),
        Some(SECRET_B)
    );
    assert_eq!(doc2.get("CTF_MODEL_DEEPSEEK_BASE_URL"), None);
    assert_eq!(doc2.get("CTF_MODEL_DEEPSEEK_API_KEY"), None);
    assert_eq!(doc2.get("CTF_MODEL_VISION_ID"), None);
    assert_eq!(doc2.get("CUSTOM_FLAG").as_deref(), Some("keep-me"));
    assert_eq!(
        doc2.get("CTF_MODEL_INCLUDE_STREAM_USAGE").as_deref(),
        Some("false")
    );
    assert_eq!(doc2.get("CTF_MODEL_ID").as_deref(), Some("gpt-4o"));
    assert!(env2.contains("# BTFLy 本地配置"));

    // 缺密钥档位：标记 missing_secret，不写 API_KEY
    let patch3 = json!({
        "apply": true,
        "btfly": {"profiles": [
            {"name": "main", "interface": id_a, "model": "deepseek-chat", "supports_images": false, "default": true},
            {"name": "broken", "interface": id_c, "model": "gpt-4o-mini", "supports_images": false}
        ]}
    });
    let out3 = fx.op("models-binding-set", &[&patch3.to_string()]).unwrap();
    let btfly3 = &out3["results"]["btfly"];
    assert_eq!(btfly3["missing_secret"], json!([id_c]));
    assert_eq!(out3["bindings"]["btfly"]["applied"], false);
    let env3 = fx.read_env("btfly");
    let doc3 = EnvDoc::parse(&env3);
    assert_eq!(doc3.get("CTF_MODEL_BROKEN_API_KEY"), None);
    assert_eq!(
        doc3.get("CTF_MODEL_BROKEN_ID").as_deref(),
        Some("gpt-4o-mini")
    );
    assert_eq!(
        doc3.get("CTF_MODEL_MAIN_API_KEY").as_deref(),
        Some(SECRET_A)
    );
    assert!(!out3.to_string().contains(SECRET_A));

    // 外部手写 CTF_MODELS：备份并仍覆盖，返回警告与发现档位；外部旧档位键保留
    let fx2 = Fx::new();
    let id_x = fx2.add_iface(
        "solo-x",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    fx2.write_env(
        "btfly",
        "# ext\nCTF_MODELS=foo,bar\nCTF_DEFAULT_MODEL=foo\nCTF_MODEL_FOO_BASE_URL=https://foo.example/v1\nCTF_MODEL_FOO_API_KEY=ext-key\nCUSTOM_FLAG=keep-me\n",
    );
    let patch4 = json!({
        "apply": true,
        "btfly": {"profiles": [
            {"name": "one", "interface": id_x, "model": "deepseek-chat", "supports_images": false, "default": true}
        ]}
    });
    let out4 = fx2
        .op("models-binding-set", &[&patch4.to_string()])
        .unwrap();
    let btfly4 = &out4["results"]["btfly"];
    assert_eq!(btfly4["external_multi_model_detected"], true);
    assert_eq!(btfly4["discovered_profiles"], json!(["foo", "bar"]));
    assert!(btfly4["backup"].is_string());
    assert!(out4["warnings"].as_array().unwrap().iter().any(|w| {
        w.as_str()
            .is_some_and(|s| s.contains("外部") && s.contains("foo,bar"))
    }));
    let env4 = fx2.read_env("btfly");
    let doc4 = EnvDoc::parse(&env4);
    assert_eq!(doc4.get("CTF_MODELS").as_deref(), Some("one"));
    assert_eq!(doc4.get("CTF_MODEL_ONE_API_KEY").as_deref(), Some(SECRET_A));
    assert_eq!(
        doc4.get("CTF_MODEL_FOO_BASE_URL").as_deref(),
        Some("https://foo.example/v1")
    );
    assert_eq!(doc4.get("CUSTOM_FLAG").as_deref(), Some("keep-me"));
    // 首次自动补 CTF_MODEL_INCLUDE_STREAM_USAGE
    assert_eq!(
        doc4.get("CTF_MODEL_INCLUDE_STREAM_USAGE").as_deref(),
        Some("true")
    );
    // 备份内容为覆盖前的原 .env
    let backup_path = btfly4["backup"].as_str().unwrap();
    let backup = fs::read_to_string(backup_path).unwrap();
    assert!(backup.contains("CTF_MODELS=foo,bar"));
}

fn console_binding_fx(base_url: &str, protocol: &str, vendor: &str) -> (Fx, String) {
    let fx = Fx::new();
    let id = fx.add_iface(
        "console-x",
        vendor,
        protocol,
        base_url,
        &["deepseek-chat", "deepseek-reasoner", "claude-x"],
        None,
        Some(SECRET_A),
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": id, "model": "deepseek-chat", "reasoning": "high"},
            "assistant": {"interface": id, "model": "deepseek-reasoner", "reasoning": "off"}
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    (fx, id)
}

#[test]
fn console_ai_role_model_reasoning_request_and_response_fields() {
    let mock = MockSeq::start(vec![chat_ok("建议 A")]);
    let (fx, id) = console_binding_fx(&mock.base_url(), "openai-chat", "deepseek");
    let payload = json!({
        "role": "agent",
        "model": "deepseek-reasoner",
        "reasoning": "medium",
        "question": "先做什么？",
        "context": {"tasks": {"total": 2}}
    });
    let v = fx.op("console-ai", &[&payload.to_string()]).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["text"], "建议 A");
    assert_eq!(v["model"], "deepseek-reasoner");
    assert_eq!(v["interface"], json!(id));
    assert_eq!(v["role"], "agent");
    assert_eq!(v["reasoning"], "medium");
    assert_eq!(v["reasoning_applied"], true);
    assert_eq!(v["reasoning_note"], Value::Null);
    assert_eq!(v["usage"], json!({"total_tokens": 12}));
    assert!(!v.to_string().contains(SECRET_A));
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("POST /chat/completions HTTP/1.1"));
    let body = request_body(&reqs[0]);
    assert_eq!(body["model"], "deepseek-reasoner");
    assert_eq!(body["reasoning_effort"], "medium");

    // 未传 model/reasoning：使用该用途已分配值；assistant 为 off → 无 reasoning_effort
    let mock2 = MockSeq::start(vec![chat_ok("建议 B")]);
    let (fx2, id2) = console_binding_fx(&mock2.base_url(), "openai-chat", "deepseek");
    let v2 = fx2
        .op(
            "console-ai",
            &[&json!({"role":"assistant","context":{}}).to_string()],
        )
        .unwrap();
    assert_eq!(v2["model"], "deepseek-reasoner");
    assert_eq!(v2["interface"], json!(id2));
    assert_eq!(v2["role"], "assistant");
    assert_eq!(v2["reasoning"], "off");
    assert_eq!(v2["reasoning_applied"], false);
    let body2 = request_body(&mock2.requests()[0]);
    assert_eq!(body2["model"], "deepseek-reasoner");
    assert!(body2.get("reasoning_effort").is_none());

    // assistant 显式传 reasoning 覆盖
    let mock2b = MockSeq::start(vec![chat_ok("建议 C")]);
    let (fx2b, _) = console_binding_fx(&mock2b.base_url(), "openai-chat", "deepseek");
    let v2b = fx2b
        .op(
            "console-ai",
            &[&json!({"role":"assistant","reasoning":"high","context":{}}).to_string()],
        )
        .unwrap();
    assert_eq!(v2b["reasoning"], "high");
    assert_eq!(v2b["reasoning_applied"], true);
    let body2b = request_body(&mock2b.requests()[0]);
    assert_eq!(body2b["reasoning_effort"], "high");

    // 旧行为：不传 role/model/reasoning 时使用 apps.console（agent 镜像）且不加思考深度、响应不多字段
    let mock3 = MockSeq::start(vec![chat_ok("旧行为")]);
    let (fx3, id3) = console_binding_fx(&mock3.base_url(), "openai-chat", "deepseek");
    let v3 = fx3
        .op("console-ai", &[&json!({"context":{}}).to_string()])
        .unwrap();
    assert_eq!(v3["text"], "旧行为");
    assert_eq!(v3["model"], "deepseek-chat");
    assert_eq!(v3["interface"], json!(id3));
    assert!(v3.get("role").is_none());
    assert!(v3.get("reasoning").is_none());
    assert!(v3.get("reasoning_applied").is_none());
    let body3 = request_body(&mock3.requests()[0]);
    assert_eq!(body3["model"], "deepseek-chat");
    assert!(body3.get("reasoning_effort").is_none());
}

#[test]
fn console_ai_role_model_reasoning_rejections_and_responses_protocol() {
    // 参数校验与越权模型拒绝
    let mock = MockSeq::start(vec![chat_ok("不会被请求")]);
    let (fx, id) = console_binding_fx(&mock.base_url(), "openai-chat", "deepseek");
    let bad = [
        json!({"role":"bogus","context":{}}),
        json!({"role":"agent","model":"not-enabled","context":{}}),
        json!({"role":"agent","reasoning":"max","context":{}}),
        json!({"role":"assistant","model":"not-in-list","context":{}}),
    ];
    for payload in bad {
        let err = fx.op("console-ai", &[&payload.to_string()]).unwrap_err();
        assert!(
            err.to_string().contains("未在") || err.to_string().contains("无效"),
            "{payload}: {err}"
        );
    }
    assert!(mock.requests().is_empty());
    // 未分配用途被拒绝
    let err = fx
        .op(
            "console-ai",
            &[&json!({"role":"autopilot","context":{}}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("尚未分配"), "{err}");
    // 绑定里手工把 autopilot 清空后同样拒绝
    fx.op(
        "models-binding-set",
        &[&json!({"apply":false,"console":{"agent":{"interface":id,"model":"deepseek-chat","reasoning":"off"}}}).to_string()],
    )
    .unwrap();

    // responses 协议：reasoning_effort 写入请求体
    let mock_r = MockSeq::start(vec![(
        200,
        r#"{"output":[{"content":[{"type":"output_text","text":"响应建议"}]}],"usage":{"total_tokens":7}}"#
            .to_string(),
    )]);
    let (fxr, idr) = console_binding_fx(&mock_r.base_url(), "responses", "openai");
    let vr = fxr
        .op(
            "console-ai",
            &[&json!({"role":"agent","context":{}}).to_string()],
        )
        .unwrap();
    assert_eq!(vr["text"], "响应建议");
    assert_eq!(vr["model"], "deepseek-chat");
    assert_eq!(vr["interface"], json!(idr));
    assert_eq!(vr["role"], "agent");
    assert_eq!(vr["reasoning"], "high");
    assert_eq!(vr["reasoning_applied"], true);
    let reqs = mock_r.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("POST /responses HTTP/1.1"));
    let body = request_body(&reqs[0]);
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["input"][0]["role"], "system");
}

#[test]
fn console_ai_retries_once_without_reasoning_and_marks_not_applied() {
    let mock = MockSeq::start(vec![
        (
            400,
            r#"{"error":{"message":"Unsupported parameter: reasoning_effort"}}"#.to_string(),
        ),
        chat_ok("降级重试成功"),
    ]);
    let (fx, id) = console_binding_fx(&mock.base_url(), "openai-chat", "deepseek");
    let payload = json!({"role":"agent","reasoning":"high","context":{}});
    let v = fx.op("console-ai", &[&payload.to_string()]).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["text"], "降级重试成功");
    assert_eq!(v["model"], "deepseek-chat");
    assert_eq!(v["interface"], json!(id));
    assert_eq!(v["role"], "agent");
    assert_eq!(v["reasoning"], "high");
    assert_eq!(v["reasoning_applied"], false);
    let note = v["reasoning_note"].as_str().unwrap();
    assert!(note.contains("reasoning_effort"), "{note}");
    assert!(note.contains("重试"), "{note}");
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2, "应只重试一次");
    let first = request_body(&reqs[0]);
    assert_eq!(first["reasoning_effort"], "high");
    let second = request_body(&reqs[1]);
    assert!(second.get("reasoning_effort").is_none());
    assert_eq!(second["model"], "deepseek-chat");

    // 非 reasoning 相关 4xx 不重试
    let mock_nr = MockSeq::start(vec![(
        404,
        r#"{"error":{"message":"model not found"}}"#.to_string(),
    )]);
    let (fx_nr, _) = console_binding_fx(&mock_nr.base_url(), "openai-chat", "deepseek");
    let err = fx_nr
        .op(
            "console-ai",
            &[&json!({"role":"agent","context":{}}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("HTTP 404"), "{err}");
    assert_eq!(mock_nr.requests().len(), 1);
}

#[test]
fn chat_target_reads_assignments_falls_back_to_legacy_and_is_read_only() {
    let fx = Fx::new();
    let err = chat_target_at(&fx.layout, &fx.secret_dir, "agent").unwrap_err();
    assert!(err.to_string().contains("尚未配置中控台模型"), "{err}");

    let id = fx.add_iface(
        "console-target",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": id, "model": "deepseek-chat", "reasoning": "off"},
            "assistant": {"interface": id, "model": "deepseek-reasoner", "reasoning": "high"}
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let before = fs::read_to_string(models_path(&fx.layout)).unwrap();
    let target = chat_target_at(&fx.layout, &fx.secret_dir, "assistant").unwrap();
    assert_eq!(target["ok"], true);
    assert_eq!(target["interface_id"], json!(id));
    assert_eq!(target["alias"], "console-target");
    assert_eq!(target["vendor"], "deepseek");
    assert_eq!(target["protocol"], "openai-chat");
    assert_eq!(target["base_url"], "https://api.deepseek.com/v1");
    assert_eq!(target["model"], "deepseek-reasoner");
    assert_eq!(target["reasoning"], "high");
    assert_eq!(target["secret"], SECRET_A);
    // 只读：不写盘
    assert_eq!(fs::read_to_string(models_path(&fx.layout)).unwrap(), before);
    // 非法/缺省 purpose 按 agent
    let agent = chat_target_at(&fx.layout, &fx.secret_dir, "").unwrap();
    assert_eq!(agent["model"], "deepseek-chat");
    assert_eq!(agent["reasoning"], "off");
    let bogus = chat_target_at(&fx.layout, &fx.secret_dir, "nope").unwrap();
    assert_eq!(bogus["model"], "deepseek-chat");
    assert_eq!(bogus["secret"], SECRET_A);

    // 用途清空（assignments 中为 null）时回退旧 apps.console
    let id2 = fx.add_iface(
        "legacy-console",
        "openai",
        "responses",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_B),
    );
    fx.op(
        "models-binding-set",
        &[&json!({"apply":false,"console":{"agent":{"interface":null,"model":"","reasoning":"off"}}}).to_string()],
    )
    .unwrap();
    let mut raw = fx.stored();
    raw["apps"]["console"] =
        json!({"interface": id2, "model": "gpt-5.4", "saved_ms": now(), "last_check": null});
    fx.write_stored(&raw);
    let fallback = chat_target_at(&fx.layout, &fx.secret_dir, "agent").unwrap();
    assert_eq!(fallback["interface_id"], json!(id2));
    assert_eq!(fallback["alias"], "legacy-console");
    assert_eq!(fallback["model"], "gpt-5.4");
    assert_eq!(fallback["reasoning"], "off");
    assert_eq!(fallback["secret"], SECRET_B);

    // 缺密钥：中文错误且不泄露 secret
    fx.op("models-clear-secret", &[&id2]).unwrap();
    let err = chat_target_at(&fx.layout, &fx.secret_dir, "agent")
        .unwrap_err()
        .to_string();
    assert!(err.contains("接口未保存密钥"), "{err}");
    assert!(!err.contains(SECRET_A));
    assert!(!err.contains(SECRET_B));
}

#[test]
fn console_ai_unsupported_protocol_reports_reasoning_not_applied() {
    let mock = MockSeq::start(vec![(
        200,
        r#"{"content":[{"type":"text","text":"Anthropic 建议"}]}"#.to_string(),
    )]);
    let fx = Fx::new();
    let id = fx.add_iface(
        "anth",
        "anthropic",
        "anthropic-messages",
        &mock.base_url(),
        &["claude-x"],
        None,
        Some(SECRET_A),
    );
    let patch = json!({
        "apply": false,
        "console": {"autopilot": {"interface": id, "model": "claude-x", "reasoning": "high"}}
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let v = fx
        .op(
            "console-ai",
            &[&json!({"role":"autopilot","context":{}}).to_string()],
        )
        .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["text"], "Anthropic 建议");
    assert_eq!(v["role"], "autopilot");
    assert_eq!(v["model"], "claude-x");
    assert_eq!(v["reasoning"], "high");
    assert_eq!(v["reasoning_applied"], false);
    let note = v["reasoning_note"].as_str().unwrap();
    assert!(note.contains("不支持"), "{note}");
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("POST /messages HTTP/1.1"));
    let body = request_body(&reqs[0]);
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(body["model"], "claude-x");
}

#[test]
fn verified_survives_metadata_save_and_three_end_assignment_mirror() {
    let mock = MockSeq::start(vec![(
        200,
        r#"{"data":[{"id":"deepseek-chat"},{"id":"deepseek-reasoner"}]}"#.to_string(),
    )]);
    let fx = Fx::new();
    let id = fx.add_iface(
        "meta-stable",
        "deepseek",
        "openai-chat",
        &mock.base_url(),
        &["deepseek-chat", "deepseek-reasoner"],
        Some(&["deepseek-chat", "deepseek-reasoner"]),
        Some(SECRET_A),
    );
    assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);

    // 保存三端分配（凭据未变）：带入最近一次通过的检查，apps.*.last_check 不得被清空
    let patch = json!({
        "apply": true,
        "console": {
            "agent": {"interface": id, "model": "deepseek-chat", "reasoning": "off"},
            "assistant": {"interface": id, "model": "deepseek-reasoner", "reasoning": "low"}
        },
        "swarm": {"models": [
            {"backend": "api", "interface": id, "model": "deepseek-chat", "reasoning": "medium"}
        ]},
        "btfly": {"profiles": [
            {"name": "default", "interface": id, "model": "deepseek-chat", "supports_images": false, "default": true}
        ]}
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let stored = fx.stored();
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(stored["apps"][app]["interface"], json!(id), "{app}");
        assert_eq!(stored["apps"][app]["last_check"]["ok"], true, "{app}");
        assert_eq!(
            stored["apps"][app]["last_check"]["interface"],
            json!(id),
            "{app}"
        );
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }
    assert_eq!(
        info["bindings"]["console"]["roles"]["agent"]["verified"],
        true
    );
    assert_eq!(
        info["bindings"]["console"]["roles"]["assistant"]["verified"],
        true
    );

    // 保存接口元数据（别名/模型/label/enabled_models）：cred_updated_ms 不变，仍为已验证
    let mut iface = stored["interfaces"][0].clone();
    let cred_before = iface["cred_updated_ms"].as_u64().unwrap();
    let updated_before = iface["updated_ms"].as_u64().unwrap();
    thread::sleep(Duration::from_millis(5));
    iface["alias"] = json!("meta-stable-2");
    iface["models"] = json!([
        {"id": "deepseek-chat", "label": "DeepSeek Chat"},
        {"id": "deepseek-reasoner", "label": "DeepSeek Reasoner"},
        {"id": "manual-x", "label": "Manual"}
    ]);
    iface["enabled_models"] = json!(["deepseek-chat", "manual-x"]);
    let saved = fx.save(iface);
    assert_eq!(saved["alias"], "meta-stable-2");
    assert_eq!(saved["cred_updated_ms"].as_u64().unwrap(), cred_before);
    assert!(saved["updated_ms"].as_u64().unwrap() > updated_before);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
        assert_eq!(info["apps"][app]["last_check"]["ok"], true, "{app}");
    }
    assert_eq!(
        info["bindings"]["console"]["roles"]["agent"]["verified"],
        true
    );

    // 改 base_url → 凭据变更，旧检查失效；重新 apply 不再携带旧检查
    thread::sleep(Duration::from_millis(5));
    let mut moved = saved.clone();
    moved["base_url"] = json!("https://api.deepseek.com/v2");
    let moved_saved = fx.save(moved);
    let new_cred = moved_saved["cred_updated_ms"].as_u64().unwrap();
    assert_eq!(new_cred, moved_saved["updated_ms"].as_u64().unwrap());
    assert!(new_cred > cred_before);
    let info = fx.op("models-info", &[]).unwrap();
    assert_ne!(info["apps"]["console"]["status"]["state"], "verified");
    assert_eq!(info["apps"]["console"]["status"]["state"], "saved");
    assert_eq!(
        info["bindings"]["console"]["roles"]["agent"]["verified"],
        false
    );
    for app in ["swarm", "btfly"] {
        assert_ne!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }
    for app in ["console", "swarm", "btfly"] {
        let applied = fx.op("models-apply", &[app, &id, "deepseek-chat"]).unwrap();
        assert_eq!(applied["status"]["state"], "saved", "{app}");
        let stored = fx.stored();
        assert_eq!(stored["apps"][app]["last_check"], Value::Null, "{app}");
    }
}

#[test]
fn credential_changes_invalidate_while_metadata_saves_keep_verification() {
    let body = r#"{"data":[{"id":"deepseek-chat"}]}"#.to_string();
    let mock = MockSeq::start(vec![(200, body.clone()), (200, body.clone()), (200, body)]);
    let fx = Fx::new();
    let id = fx.add_iface(
        "cred-bound",
        "deepseek",
        "openai-chat",
        &mock.base_url(),
        &["deepseek-chat"],
        Some(&["deepseek-chat"]),
        Some(SECRET_A),
    );
    // 先检查再 apply：carried_last_check 保持已验证
    assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);
    for app in ["console", "swarm", "btfly"] {
        let applied = fx.op("models-apply", &[app, &id, "deepseek-chat"]).unwrap();
        assert_eq!(applied["status"]["state"], "verified", "{app}");
    }
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
        assert_eq!(info["apps"][app]["last_check"]["ok"], true, "{app}");
    }

    // 元数据保存（别名）不影响已验证
    let stored_iface = fx.stored()["interfaces"][0].clone();
    let cred_initial = stored_iface["cred_updated_ms"].as_u64().unwrap();
    thread::sleep(Duration::from_millis(5));
    let mut meta = stored_iface.clone();
    meta["alias"] = json!("cred-bound-2");
    let meta_saved = fx.save(meta);
    assert_eq!(
        meta_saved["cred_updated_ms"].as_u64().unwrap(),
        cred_initial
    );
    assert_eq!(
        fx.op("models-status", &["console"]).unwrap()["state"],
        "verified"
    );
    assert_eq!(
        fx.op("models-status", &["swarm"]).unwrap()["state"],
        "verified"
    );

    // 改 protocol → 凭据变更，三端旧检查失效
    thread::sleep(Duration::from_millis(5));
    let mut proto = meta_saved.clone();
    proto["protocol"] = json!("responses");
    let proto_saved = fx.save(proto);
    let cred_proto = proto_saved["cred_updated_ms"].as_u64().unwrap();
    assert!(cred_proto > cred_initial);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
    // 再次元数据保存不推进 cred_updated_ms
    thread::sleep(Duration::from_millis(5));
    let mut notes = proto_saved.clone();
    notes["notes"] = json!("metadata only");
    let notes_saved = fx.save(notes);
    assert_eq!(notes_saved["cred_updated_ms"].as_u64().unwrap(), cred_proto);
    assert!(
        notes_saved["updated_ms"].as_u64().unwrap() > proto_saved["updated_ms"].as_u64().unwrap()
    );
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
    // 重新检查通过 → 恢复已验证
    assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }

    // 改 vendor → 凭据变更，旧检查失效
    thread::sleep(Duration::from_millis(5));
    let mut vend = notes_saved.clone();
    vend["vendor"] = json!("openai");
    let vend_saved = fx.save(vend);
    let cred_vendor = vend_saved["cred_updated_ms"].as_u64().unwrap();
    assert!(cred_vendor > cred_proto);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
    assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }

    // 设置新密钥 → 凭据变更，旧检查失效
    thread::sleep(Duration::from_millis(5));
    fx.op("models-set-secret", &[&id, SECRET_B]).unwrap();
    let cred_secret = fx.stored()["interfaces"][0]["cred_updated_ms"]
        .as_u64()
        .unwrap();
    assert!(cred_secret > cred_vendor);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }

    // 清除密钥 → 凭据变更且缺密钥，同样不可为已验证
    thread::sleep(Duration::from_millis(5));
    fx.op("models-clear-secret", &[&id]).unwrap();
    let cred_clear = fx.stored()["interfaces"][0]["cred_updated_ms"]
        .as_u64()
        .unwrap();
    assert!(cred_clear > cred_secret);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
}

#[test]
fn legacy_interface_without_cred_updated_ms_falls_back_and_migrates_conservatively() {
    let mock = MockSeq::start(vec![(
        200,
        r#"{"data":[{"id":"deepseek-chat"}]}"#.to_string(),
    )]);
    let fx = Fx::new();
    let id = fx.add_iface(
        "legacy-cred",
        "deepseek",
        "openai-chat",
        &mock.base_url(),
        &["deepseek-chat"],
        Some(&["deepseek-chat"]),
        Some(SECRET_A),
    );
    for app in ["console", "swarm", "btfly"] {
        fx.op("models-apply", &[app, &id, "deepseek-chat"]).unwrap();
    }
    assert_eq!(fx.op("models-check", &[&id]).unwrap()["ok"], true);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }

    // 旧记录：无 cred_updated_ms，updated_ms 早于检查 → 回退 updated_ms，检查仍有效
    let mut raw = fx.stored();
    let pos = raw["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .position(|i| i["id"] == json!(id))
        .unwrap();
    raw["interfaces"][pos]
        .as_object_mut()
        .unwrap()
        .remove("cred_updated_ms");
    raw["interfaces"][pos]["updated_ms"] = json!(1_000u64);
    fx.write_stored(&raw);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }
    // 首次按新语义保存元数据：沿用旧 updated_ms 作为 cred_updated_ms
    let mut iface = raw["interfaces"][pos].clone();
    thread::sleep(Duration::from_millis(5));
    iface["alias"] = json!("legacy-cred-2");
    let saved = fx.save(iface);
    assert_eq!(saved["cred_updated_ms"].as_u64().unwrap(), 1_000);
    assert!(saved["updated_ms"].as_u64().unwrap() > 1_000);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "verified", "{app}");
    }

    // 旧记录：updated_ms 晚于检查时间（历史上元数据保存推进过）→ 不得当作已验证
    let mut raw = fx.stored();
    let pos = raw["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .position(|i| i["id"] == json!(id))
        .unwrap();
    raw["interfaces"][pos]
        .as_object_mut()
        .unwrap()
        .remove("cred_updated_ms");
    raw["interfaces"][pos]["updated_ms"] = json!(9_999_999_999_999u64);
    fx.write_stored(&raw);
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
    let mut iface = raw["interfaces"][pos].clone();
    iface["notes"] = json!("legacy stale");
    let saved = fx.save(iface);
    assert_eq!(
        saved["cred_updated_ms"].as_u64().unwrap(),
        9_999_999_999_999u64
    );
    let info = fx.op("models-info", &[]).unwrap();
    for app in ["console", "swarm", "btfly"] {
        assert_eq!(info["apps"][app]["status"]["state"], "saved", "{app}");
    }
    // carried_last_check 同样不携带过期检查
    let applied = fx
        .op("models-apply", &["swarm", &id, "deepseek-chat"])
        .unwrap();
    assert_eq!(applied["status"]["state"], "saved");
    assert_eq!(fx.stored()["apps"]["swarm"]["last_check"], Value::Null);
}

#[test]
fn swarm_coordinator_api_profile_apply_basic_and_legacy_cli_roundtrip() {
    let fx = Fx::new();
    let id = fx.add_iface(
        "deepseek",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-flash"],
        Some(&["deepseek-chat", "deepseek-flash"]),
        Some(SECRET_A),
    );
    let ccb_path = fx
        .layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json");

    // 1) 同接口同模型：复用并行模型 m1 的 profile 与密钥 env
    let patch = json!({
        "apply": true,
        "swarm": {
            "models": [{"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"max"}],
            "coordinator": {"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"high"}
        }
    });
    let out = fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let swarm = &out["results"]["swarm"];
    assert_eq!(swarm["applied"], true);
    assert_eq!(swarm["specs"], json!(["api/m1/max"]));
    assert_eq!(swarm["max_models"], 1);
    assert_eq!(swarm["models_count"], 1);
    assert_eq!(swarm["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(
        swarm["coordinator"],
        json!({"backend":"api","profile":"m1","interface":id,"model":"deepseek-chat","reasoning":"high"})
    );
    let ccb: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    assert_eq!(ccb["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(ccb["coordinator"]["profile"], "m1");
    let env = fx.read_env("swarm");
    assert!(env.contains(&format!("CCB_MODEL_KEY_M1={SECRET_A}")));
    assert!(!env.contains("CCB_MODEL_KEY_MC="));
    assert!(!out.to_string().contains(SECRET_A));
    assert!(!fs::read_to_string(&ccb_path).unwrap().contains(SECRET_A));

    // 2) 不同模型：新增独立 mc 档案与 CCB_MODEL_KEY_MC（specs 仍只列解题模型）
    let patch_mc = json!({
        "apply": true,
        "swarm": {
            "models": [{"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"max"}],
            "coordinator": {"backend":"api","interface":id,"model":"deepseek-flash","reasoning":"high"}
        }
    });
    let out_mc = fx
        .op("models-binding-set", &[&patch_mc.to_string()])
        .unwrap();
    let swarm_mc = &out_mc["results"]["swarm"];
    assert_eq!(swarm_mc["applied"], true);
    assert_eq!(swarm_mc["specs"], json!(["api/m1/max"]));
    assert_eq!(swarm_mc["max_models"], 1);
    assert_eq!(swarm_mc["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(
        swarm_mc["coordinator"],
        json!({"backend":"api","profile":"mc","interface":id,"model":"deepseek-flash","reasoning":"high"})
    );
    let ccb_mc: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    let mc = ccb_mc["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "mc")
        .unwrap();
    assert_eq!(mc["api_key_env"], "CCB_MODEL_KEY_MC");
    assert_eq!(mc["model"], "deepseek-flash");
    assert_eq!(mc["reasoning"], "high");
    assert_eq!(mc["interface"], json!(id));
    assert!(!fs::read_to_string(&ccb_path).unwrap().contains(SECRET_A));
    let env_mc = fx.read_env("swarm");
    assert!(env_mc.contains(&format!("CCB_MODEL_KEY_MC={SECRET_A}")));
    assert!(env_mc.contains("SWARM_MODELS=api/m1/max"));
    let stored = fx.stored();
    assert!(
        stored["managed_env"]["swarm"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "CCB_MODEL_KEY_MC")
    );

    // 3) 基础规则：不写协调器 profile，清理 MC 密钥 env
    let patch_basic = json!({
        "apply": true,
        "swarm": {
            "models": [{"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"max"}],
            "coordinator": {"backend":"basic"}
        }
    });
    let out_basic = fx
        .op("models-binding-set", &[&patch_basic.to_string()])
        .unwrap();
    let swarm_basic = &out_basic["results"]["swarm"];
    assert_eq!(swarm_basic["coordinator"], json!({"backend":"basic"}));
    assert_eq!(swarm_basic["profiles"].as_array().unwrap().len(), 1);
    let ccb_basic: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    assert_eq!(ccb_basic["coordinator"], json!({"backend":"basic"}));
    assert!(!fx.read_env("swarm").contains("CCB_MODEL_KEY_MC="));

    // 4) 旧 Claude CLI 配置仍可保存/读取（不静默改后端）
    let patch_cli = json!({
        "apply": false,
        "swarm": {
            "models": [{"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"max"}],
            "coordinator": {"backend":"claude","model":"claude-opus-4-6","reasoning":"high","interface":id,"profile":"mc"}
        }
    });
    let out_cli = fx
        .op("models-binding-set", &[&patch_cli.to_string()])
        .unwrap();
    assert_eq!(
        out_cli["assignments"]["swarm"]["coordinator"],
        json!({"backend":"claude","model":"claude-opus-4-6","reasoning":"high"})
    );
    let info = fx.op("models-info", &[]).unwrap();
    assert_eq!(
        info["assignments"]["swarm"]["coordinator"]["backend"],
        "claude"
    );

    // 5) 非法 API 协调器：缺接口 / 未启用模型 / 非 OpenAI 兼容协议 → 拒绝且不写盘
    let before = fs::read_to_string(models_path(&fx.layout)).unwrap();
    let bad = vec![
        json!({"apply":false,"swarm":{"coordinator":{"backend":"api","model":"deepseek-chat","reasoning":"high"}}}),
        json!({"apply":false,"swarm":{"coordinator":{"backend":"api","interface":id,"model":"not-enabled","reasoning":"high"}}}),
        json!({"apply":false,"swarm":{"coordinator":{"backend":"api","interface":id,"model":"deepseek-chat","reasoning":"off"}}}),
    ];
    for patch in bad {
        let err = fx
            .op("models-binding-set", &[&patch.to_string()])
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("蜂群协调器") || msg.contains("思考深度"),
            "错误应指向协调器：{msg}"
        );
        assert_eq!(fs::read_to_string(models_path(&fx.layout)).unwrap(), before);
    }
    let other_id = fx.add_iface(
        "anthropic",
        "anthropic",
        "anthropic-messages",
        "https://api.anthropic.com/v1",
        &["claude-sonnet"],
        Some(&["claude-sonnet"]),
        Some(SECRET_B),
    );
    let before = fs::read_to_string(models_path(&fx.layout)).unwrap();
    let proto_bad = json!({"apply":false,"swarm":{"coordinator":{"backend":"api","interface":other_id,"model":"claude-sonnet","reasoning":"high"}}});
    let err = fx
        .op("models-binding-set", &[&proto_bad.to_string()])
        .unwrap_err();
    assert!(err.to_string().contains("OpenAI 兼容协议"), "{err}");
    assert_eq!(fs::read_to_string(models_path(&fx.layout)).unwrap(), before);
}

fn file_fingerprint(path: &Path) -> (String, std::time::SystemTime) {
    let bytes = fs::read(path).unwrap();
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let hash = format!("{:x}", hasher.finalize());
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    (hash, mtime)
}

fn dir_fingerprints(dir: &Path) -> Vec<(String, String, std::time::SystemTime)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let (hash, mtime) = file_fingerprint(&path);
                out.push((entry.file_name().to_string_lossy().to_string(), hash, mtime));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn backup_names(fx: &Fx) -> Vec<String> {
    let dir = models_path(&fx.layout).parent().unwrap().to_path_buf();
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with("models.json.bak-"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[allow(clippy::too_many_arguments)]
fn add_saved_iface(
    fx: &Fx,
    alias: &str,
    vendor: &str,
    protocol: &str,
    base_url: &str,
    models: Value,
    enabled: Option<&[&str]>,
    secret: Option<&str>,
) -> String {
    let mut v = iface_with(alias, vendor, protocol, base_url, &[]);
    v["models"] = models;
    if let Some(list) = enabled {
        v["enabled_models"] = json!(list);
    }
    let saved = fx.save(v);
    let id = saved["id"].as_str().unwrap().to_string();
    if let Some(secret) = secret {
        fx.op("models-set-secret", &[&id, secret]).unwrap();
    }
    id
}

#[test]
fn models_duplicates_groups_normalized_base_url_refs_and_same_secret() {
    let fx = Fx::new();
    let a = fx.add_iface(
        "dup-a",
        "deepseek",
        "openai-chat",
        "https://API.DeepSeek.com/v1/",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let b = fx.add_iface(
        "dup-b",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let c = fx.add_iface(
        "diff-c",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_A),
    );
    let d = fx.add_iface(
        "diff-d",
        "openai",
        "openai-chat",
        "https://API.OpenAI.com/v1/",
        &["gpt-5.4"],
        None,
        Some(SECRET_B),
    );
    let e = fx.add_iface(
        "miss-e",
        "anthropic",
        "anthropic-messages",
        "https://api.anthropic.com/v1",
        &["claude-x"],
        None,
        Some(SECRET_A),
    );
    let f = fx.add_iface(
        "miss-f",
        "anthropic",
        "anthropic-messages",
        "https://api.anthropic.com/v1/",
        &["claude-x"],
        None,
        None,
    );
    let _solo = fx.add_iface(
        "solo",
        "google",
        "google",
        "https://generativelanguage.googleapis.com/v1beta",
        &["gemini-x"],
        None,
        None,
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": a, "model": "deepseek-chat", "reasoning": "high"},
            "assistant": {"interface": b, "model": "deepseek-chat", "reasoning": "off"},
            "autopilot": {"interface": a, "model": "deepseek-chat", "reasoning": "low"}
        },
        "swarm": {
            "models": [
                {"backend": "api", "interface": a, "model": "deepseek-chat", "reasoning": "medium"},
                {"backend": "api", "interface": b, "model": "deepseek-chat", "reasoning": "low"}
            ],
            "coordinator": {"backend": "api", "interface": a, "model": "deepseek-chat", "reasoning": "high"}
        },
        "btfly": {
            "profiles": [
                {"name": "default", "interface": b, "model": "deepseek-chat", "supports_images": false, "default": true}
            ]
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let before = fs::read(models_path(&fx.layout)).unwrap();
    let out = fx.op("models-duplicates", &[]).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["group_count"], 3);
    let groups = out["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    assert!(!out.to_string().contains(SECRET_A));
    assert!(!out.to_string().contains(SECRET_B));

    let deepseek = groups
        .iter()
        .find(|g| g["base_url"] == "https://api.deepseek.com/v1")
        .unwrap();
    assert_eq!(deepseek["count"], 2);
    assert_eq!(deepseek["ids"], json!([a, b]));
    assert_eq!(deepseek["aliases"], json!(["dup-a", "dup-b"]));
    assert_eq!(deepseek["same_secret"], true);
    let refs: Vec<&str> = deepseek["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in [
        "中控台 · Agent",
        "中控台 · AI 调度建议",
        "中控台 · AI 自动值守",
        "蜂群 · 模型",
        "蜂群 · 协调器",
        "BTFLy · default",
        "旧版应用 · 中控台",
    ] {
        assert!(refs.contains(&expected), "缺少引用 {expected}: {refs:?}");
    }
    let item_a = deepseek["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(a))
        .unwrap();
    assert_eq!(item_a["alias"], "dup-a");
    assert_eq!(item_a["has_secret"], true);
    assert!(
        item_a["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "中控台 · Agent")
    );
    let item_b = deepseek["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(b))
        .unwrap();
    assert!(
        item_b["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "BTFLy · default")
    );

    let openai = groups
        .iter()
        .find(|g| g["base_url"] == "https://api.openai.com/v1")
        .unwrap();
    assert_eq!(openai["ids"], json!([c, d]));
    assert_eq!(openai["same_secret"], false);

    let anthropic = groups
        .iter()
        .find(|g| g["base_url"] == "https://api.anthropic.com/v1")
        .unwrap();
    assert_eq!(anthropic["ids"], json!([e, f]));
    assert_eq!(anthropic["same_secret"], Value::Null);
    assert_eq!(fs::read(models_path(&fx.layout)).unwrap(), before);
    assert!(fx.op("models-duplicates", &["x"]).is_err());
}

#[test]
fn models_merge_dry_run_requires_secret_choice_and_does_not_write() {
    let fx = Fx::new();
    let t = add_saved_iface(
        &fx,
        "tgt",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1/",
        json!([{"id": "m1", "label": "TARGET-M1"}, {"id": "m2", "label": "TARGET-M2"}]),
        Some(&["m1", "m2"]),
        Some(SECRET_A),
    );
    let s = add_saved_iface(
        &fx,
        "src",
        "deepseek",
        "openai-chat",
        "https://API.DeepSeek.com/v1",
        json!([{"id": "m2", "label": "SOURCE-M2"}, {"id": "m3", "label": "SOURCE-M3"}]),
        Some(&["m2", "m3"]),
        Some(SECRET_B),
    );
    let other = fx.add_iface(
        "other",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_A),
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": s, "model": "m3", "reasoning": "high"},
            "assistant": {"interface": t, "model": "m1", "reasoning": "off"}
        },
        "swarm": {
            "models": [
                {"backend": "api", "interface": s, "model": "m3", "reasoning": "medium"},
                {"backend": "api", "interface": t, "model": "m1", "reasoning": "low"}
            ],
            "coordinator": {"backend": "api", "interface": s, "model": "m3", "reasoning": "high"}
        },
        "btfly": {
            "profiles": [
                {"name": "default", "interface": s, "model": "m3", "supports_images": false, "default": true}
            ]
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();

    let err = fx
        .op(
            "models-merge",
            &[&json!({"target_id": t, "source_ids": [t, s]}).to_string()],
        )
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "合并接口会改变密钥：请明确选择保留哪一个密钥"
    );

    let models_before = fs::read(models_path(&fx.layout)).unwrap();
    let (models_hash, models_mtime) = file_fingerprint(&models_path(&fx.layout));
    let secrets_before = dir_fingerprints(&fx.secret_dir);
    let backups_before = backup_names(&fx);

    let preview = fx
        .op(
            "models-merge",
            &[&json!({
                "target_id": t,
                "source_ids": [t, s],
                "keep_secret_from": t
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(preview["ok"], true);
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["target"]["id"], json!(t));
    assert_eq!(preview["target"]["alias"], "tgt");
    assert_eq!(
        preview["target"]["base_url"],
        "https://api.deepseek.com/v1/"
    );
    assert_eq!(preview["models_union"], json!(["m1", "m2", "m3"]));
    assert_eq!(
        preview["target"]["enabled_models"],
        json!(["m1", "m2", "m3"])
    );
    let merged_m2 = preview["target"]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m2")
        .unwrap();
    assert_eq!(merged_m2["label"], "TARGET-M2");
    assert_eq!(
        preview["sources"],
        json!([{"id": s, "alias": "src", "has_secret": true}])
    );
    assert_eq!(preview["same_secret"], false);
    assert_eq!(preview["requires_secret_choice"], true);
    assert_eq!(preview["backup"], Value::Null);
    assert!(
        preview["alias_history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "src")
    );
    let refs: Vec<&str> = preview["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(refs.contains(&"中控台 · AI 调度建议"), "{refs:?}");
    assert!(refs.contains(&"中控台 · Agent"), "{refs:?}");
    let remapped: Vec<&str> = preview["remapped_refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in [
        "中控台 · Agent",
        "蜂群 · 模型",
        "蜂群 · 协调器",
        "BTFLy · default",
    ] {
        assert!(
            remapped.contains(&expected),
            "缺少待重映射引用 {expected}: {remapped:?}"
        );
    }
    assert!(preview["warnings"].is_array());
    assert!(!preview.to_string().contains(SECRET_A));
    assert!(!preview.to_string().contains(SECRET_B));

    // 预演与 apply:true 但未明确 dry_run:false 都不写盘、不写密钥
    let apply_only = fx
        .op(
            "models-merge",
            &[&json!({
                "target_id": t,
                "source_ids": [s],
                "keep_secret_from": t,
                "apply": true
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(apply_only["dry_run"], true);
    assert!(
        apply_only["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("dry_run"))
    );
    assert_eq!(fs::read(models_path(&fx.layout)).unwrap(), models_before);
    assert_eq!(
        file_fingerprint(&models_path(&fx.layout)),
        (models_hash, models_mtime)
    );
    assert_eq!(dir_fingerprints(&fx.secret_dir), secrets_before);
    assert_eq!(backup_names(&fx), backups_before);

    // source_ids 不含 target 也接受；keep_secret_from 指向 source 时提示密钥切换
    let from_source = fx
        .op(
            "models-merge",
            &[&json!({
                "target_id": t,
                "source_ids": [s],
                "keep_secret_from": s
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(from_source["dry_run"], true);
    assert!(
        from_source["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("密钥"))
    );

    // 校验错误
    let err = fx
        .op(
            "models-merge",
            &[&json!({"target_id": t, "source_ids": [other], "keep_secret_from": t}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("base_url"), "{err}");
    let err = fx
        .op(
            "models-merge",
            &[&json!({"target_id": t, "source_ids": [t], "keep_secret_from": t}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("待合并"), "{err}");
    let err = fx
        .op(
            "models-merge",
            &[
                &json!({"target_id": t, "source_ids": [t, s], "keep_secret_from": other})
                    .to_string(),
            ],
        )
        .unwrap_err();
    assert!(err.to_string().contains("keep_secret_from"), "{err}");
    let err = fx
        .op(
            "models-merge",
            &[&json!({"target_id": t, "source_ids": [t, s], "keep_secret_from": t, "keep_alias": "other"}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("别名"), "{err}");
    let err = fx
        .op(
            "models-merge",
            &[&json!({"target_id": t, "source_ids": [t, s], "keep_secret_from": t, "keep_alias": "Bad Alias"}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("别名"), "{err}");
    assert!(fx.op("models-merge", &["not json"]).is_err());
    assert!(fx.op("models-merge", &["[]"]).is_err());
    assert!(fx.op("models-merge", &[]).is_err());
}

#[test]
fn models_merge_apply_merges_interfaces_remaps_refs_and_secret() {
    let fx = Fx::new();
    let t = add_saved_iface(
        &fx,
        "tgt",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1/",
        json!([{"id": "m1", "label": "TARGET-M1"}, {"id": "m2", "label": "TARGET-M2"}]),
        Some(&["m1", "m2"]),
        Some(SECRET_A),
    );
    let s = add_saved_iface(
        &fx,
        "src",
        "deepseek",
        "openai-chat",
        "https://API.DeepSeek.com/v1",
        json!([{"id": "m2", "label": "SOURCE-M2"}, {"id": "m3", "label": "SOURCE-M3"}]),
        Some(&["m2", "m3"]),
        Some(SECRET_B),
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": s, "model": "m3", "reasoning": "high"},
            "assistant": {"interface": t, "model": "m1", "reasoning": "off"},
            "autopilot": {"interface": s, "model": "m3", "reasoning": "low"}
        },
        "swarm": {
            "models": [
                {"backend": "api", "interface": s, "model": "m3", "reasoning": "medium"},
                {"backend": "api", "interface": t, "model": "m1", "reasoning": "low"}
            ],
            "coordinator": {"backend": "api", "interface": s, "model": "m3", "reasoning": "high"}
        },
        "btfly": {
            "profiles": [
                {"name": "default", "interface": s, "model": "m3", "supports_images": false, "default": true},
                {"name": "backup", "interface": t, "model": "m1", "supports_images": false, "default": false}
            ]
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let mut raw = fx.stored();
    raw["checks"][t.as_str()] = json!({
        "ok": true, "class": "ok", "http_status": 200, "checked_ms": now(),
        "models_found": 2, "detail": "连接正常"
    });
    raw["checks"][s.as_str()] = json!({
        "ok": true, "class": "ok", "checked_ms": now()
    });
    raw["interfaces"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|i| i["id"] == json!(t))
        .unwrap()["cred_updated_ms"] = json!(1);
    raw["apps"]["custom"] = json!({"interface": s, "model": "m3"});
    fx.write_stored(&raw);

    let before_bytes = fs::read(models_path(&fx.layout)).unwrap();
    let result = fx
        .op(
            "models-merge",
            &[&json!({
                "target_id": t,
                "source_ids": [t, s],
                "keep_alias": "merged-alias",
                "keep_secret_from": s,
                "dry_run": false
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["dry_run"], false);
    assert_eq!(result["target"]["id"], json!(t));
    assert_eq!(result["target"]["alias"], "merged-alias");
    assert_eq!(result["target"]["base_url"], "https://api.deepseek.com/v1/");
    assert_eq!(result["models_union"], json!(["m1", "m2", "m3"]));
    assert_eq!(
        result["target"]["enabled_models"],
        json!(["m1", "m2", "m3"])
    );
    assert_eq!(result["removed_ids"], json!([s]));
    let remapped: Vec<&str> = result["remapped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in [
        "中控台 · Agent",
        "中控台 · AI 自动值守",
        "蜂群 · 模型",
        "蜂群 · 协调器",
        "BTFLy · default",
        "旧版应用 · 中控台",
        "旧版应用 · custom",
    ] {
        assert!(
            remapped.contains(&expected),
            "缺少重映射标记 {expected}: {remapped:?}"
        );
    }
    assert!(!result.to_string().contains(SECRET_A));
    assert!(!result.to_string().contains(SECRET_B));
    let backup = result["backup"].as_str().unwrap().to_string();
    assert!(Path::new(&backup).is_file(), "备份文件不存在：{backup}");
    assert!(backup.contains("models.json.bak-"));
    assert_eq!(fs::read(&backup).unwrap(), before_bytes);
    assert!(result["warnings"].is_array());
    // 未请求 apply 时不写 env / ccb_models.json
    assert!(!fx.env("swarm").exists());
    assert!(!fx.env("btfly").exists());
    assert!(
        !fx.layout
            .install_root()
            .join("01-Swarm")
            .join("extension")
            .join("ccb_models.json")
            .exists()
    );

    let stored = fx.stored();
    assert_eq!(stored["schema"], "ccb-models/1");
    let interfaces = stored["interfaces"].as_array().unwrap();
    assert_eq!(interfaces.len(), 1);
    let tgt = &interfaces[0];
    assert_eq!(tgt["id"], json!(t));
    assert_eq!(tgt["alias"], "merged-alias");
    assert_eq!(tgt["base_url"], "https://api.deepseek.com/v1/");
    assert_eq!(tgt["models"].as_array().unwrap().len(), 3);
    let m2 = tgt["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m2")
        .unwrap();
    assert_eq!(m2["label"], "TARGET-M2");
    assert_eq!(tgt["enabled_models"], json!(["m1", "m2", "m3"]));
    let history: Vec<&str> = tgt["alias_history"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(history.contains(&"src"), "{history:?}");
    assert!(history.contains(&"tgt"), "{history:?}");
    assert!(tgt["cred_updated_ms"].as_u64().unwrap() > 1);
    assert!(tgt["updated_ms"].as_u64().is_some());
    assert_eq!(tgt["has_secret"], true);
    assert!(stored["checks"].get(t.as_str()).is_none());
    assert!(stored["checks"].get(s.as_str()).is_none());

    // 密钥复制到 target、source 密钥文件删除
    assert!(fx.secret_dir.join(format!("{t}.bin")).is_file());
    assert!(!fx.secret_dir.join(format!("{s}.bin")).exists());
    assert_eq!(read_secret(&fx.secret_dir, &t).unwrap(), SECRET_B);

    // 存储的 assignments 与 legacy apps.*.interface 均重映射到 target
    let a = &stored["assignments"];
    for role in ["agent", "assistant", "autopilot"] {
        assert_eq!(a["console"][role]["interface"], json!(t), "{role}");
    }
    for row in a["swarm"]["models"].as_array().unwrap() {
        assert_eq!(row["interface"], json!(t));
    }
    assert_eq!(a["swarm"]["coordinator"]["backend"], "api");
    assert_eq!(a["swarm"]["coordinator"]["interface"], json!(t));
    for profile in a["btfly"]["profiles"].as_array().unwrap() {
        assert_eq!(profile["interface"], json!(t));
    }
    assert_eq!(stored["apps"]["console"]["interface"], json!(t));
    assert_eq!(stored["apps"]["swarm"]["interface"], json!(t));
    assert_eq!(stored["apps"]["btfly"]["interface"], json!(t));
    assert_eq!(stored["apps"]["custom"]["interface"], json!(t));
}

#[test]
fn models_merge_apply_syncs_bindings_and_keeps_same_secret_verification() {
    let fx = Fx::new();
    let t = add_saved_iface(
        &fx,
        "tgt",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        json!([{"id": "m1"}, {"id": "m2"}]),
        Some(&["m1", "m2"]),
        Some(SECRET_A),
    );
    let s = add_saved_iface(
        &fx,
        "src",
        "deepseek",
        "openai-chat",
        "https://API.DeepSeek.com/v1/",
        json!([{"id": "m2"}, {"id": "m3"}]),
        Some(&["m2", "m3"]),
        Some(SECRET_A),
    );
    let patch = json!({
        "apply": false,
        "console": {
            "agent": {"interface": s, "model": "m3", "reasoning": "medium"}
        },
        "swarm": {
            "models": [
                {"backend": "api", "interface": s, "model": "m3", "reasoning": "medium"}
            ],
            "coordinator": {"backend": "api", "interface": s, "model": "m3", "reasoning": "high"}
        },
        "btfly": {
            "profiles": [
                {"name": "default", "interface": s, "model": "m3", "supports_images": false, "default": true}
            ]
        }
    });
    fx.op("models-binding-set", &[&patch.to_string()]).unwrap();
    let mut raw = fx.stored();
    raw["interfaces"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|i| i["id"] == json!(t))
        .unwrap()["cred_updated_ms"] = json!(1);
    raw["checks"][t.as_str()] = json!({
        "ok": true, "class": "ok", "http_status": 200, "checked_ms": now(),
        "models_found": 2, "detail": "连接正常"
    });
    fx.write_stored(&raw);

    let result = fx
        .op(
            "models-merge",
            &[&json!({
                "target_id": t,
                "source_ids": [t, s],
                "dry_run": false,
                "apply": true
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["dry_run"], false);
    assert_eq!(result["apply_applied"], true);
    assert_eq!(result["apply"]["console"]["ok"], true);
    assert_eq!(result["apply"]["swarm"]["applied"], true);
    assert_eq!(result["apply"]["btfly"]["applied"], true);
    assert!(!result.to_string().contains(SECRET_A));
    let backup = result["backup"].as_str().unwrap().to_string();
    assert!(Path::new(&backup).is_file());

    let stored = fx.stored();
    let tgt = find_interface(&stored, &t).unwrap();
    // 同密钥默认保留 target 密钥且不改变 cred 验证
    assert_eq!(tgt["cred_updated_ms"], json!(1));
    assert!(stored["checks"].get(t.as_str()).is_some());
    assert!(stored["checks"].get(s.as_str()).is_none());
    assert!(!fx.secret_dir.join(format!("{s}.bin")).exists());
    assert_eq!(read_secret(&fx.secret_dir, &t).unwrap(), SECRET_A);

    let a = &stored["assignments"];
    assert_eq!(a["console"]["agent"]["interface"], json!(t));
    assert_eq!(a["swarm"]["models"][0]["interface"], json!(t));
    assert_eq!(a["swarm"]["coordinator"]["interface"], json!(t));
    assert_eq!(a["btfly"]["profiles"][0]["interface"], json!(t));

    let swarm_env = fx.read_env("swarm");
    assert!(
        swarm_env.contains("SWARM_MODELS=api/m1/medium"),
        "{swarm_env}"
    );
    let btfly_env = fx.read_env("btfly");
    assert!(btfly_env.contains("CTF_MODEL_ID=m3"), "{btfly_env}");
    let ccb_path = fx
        .layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json");
    let ccb: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    assert_eq!(ccb["coordinator"]["interface"], json!(t));
    assert_eq!(ccb["coordinator"]["model"], "m3");
}

#[test]
fn models_check_draft_list_fallback_auth_and_read_only() {
    let fx = Fx::new();
    // 1) /models 200 列表成功
    let mock = MockSeq::start(vec![(
        200,
        r#"{"data":[{"id":"m1"},{"id":"m2"}]}"#.to_string(),
    )]);
    let v = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1",
                "alias": "draft"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["class"], "ok");
    assert_eq!(v["label"], "连接正常");
    assert_eq!(v["list_ok"], true);
    assert_eq!(v["chat_ok"], false);
    assert_eq!(v["models_found"], 2);
    let ids: Vec<&str> = v["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["m1", "m2"]);
    assert_eq!(v["http_status"], 200);
    assert_eq!(v["chat_status"], Value::Null);
    assert!(v["latency_ms"].as_u64().is_some());
    assert!(v["detail"].as_str().unwrap().contains("2"));
    assert!(v["note"].as_str().unwrap().contains("模型列表"));
    assert!(!v.to_string().contains(SECRET_A));
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("GET /models HTTP/1.1"));
    let lower = reqs[0].to_ascii_lowercase();
    assert!(lower.contains(&format!(
        "authorization: bearer {}",
        SECRET_A.to_ascii_lowercase()
    )));

    // 2) /models 404 后回退 POST /chat/completions 200 成功
    let mock2 = MockSeq::start(vec![
        (404, r#"{"error":"not found"}"#.to_string()),
        (
            200,
            r#"{"choices":[{"message":{"content":"pong"}}]}"#.to_string(),
        ),
    ]);
    let v2 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock2.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v2["ok"], true);
    assert_eq!(v2["class"], "ok");
    assert_eq!(v2["label"], "连接正常");
    assert_eq!(v2["list_ok"], false);
    assert_eq!(v2["chat_ok"], true);
    assert_eq!(v2["models_found"], Value::Null);
    assert_eq!(v2["http_status"], 404);
    assert_eq!(v2["chat_status"], 200);
    let note = v2["note"].as_str().unwrap();
    assert!(note.contains("模型列表不可用，对话可用"), "{note}");
    assert!(v2["detail"].as_str().unwrap().contains("模型列表不可用"));
    assert!(!v2.to_string().contains(SECRET_A));
    let reqs2 = mock2.requests();
    assert_eq!(reqs2.len(), 2);
    assert!(reqs2[0].starts_with("GET /models HTTP/1.1"));
    assert!(reqs2[1].starts_with("POST /chat/completions HTTP/1.1"));
    let body = request_body(&reqs2[1]);
    assert_eq!(body["model"], "m1");
    assert_eq!(body["max_tokens"], 8);
    assert_eq!(body["stream"], false);
    assert_eq!(body["messages"][0]["content"], "ping");
    let post_lower = reqs2[1].to_ascii_lowercase();
    assert!(post_lower.contains("content-type: application/json"));
    assert!(post_lower.contains("authorization: bearer"));

    // 3) responses 协议回退 POST /responses
    let mock_r = MockSeq::start(vec![
        (404, "{}".to_string()),
        (200, r#"{"id":"resp_1"}"#.to_string()),
    ]);
    let vr = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock_r.base_url(),
                "protocol": "responses",
                "vendor": "openai",
                "api_key": SECRET_A,
                "model": "gpt-5.4"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(vr["ok"], true);
    assert_eq!(vr["list_ok"], false);
    assert_eq!(vr["chat_ok"], true);
    assert_eq!(vr["chat_status"], 200);
    assert!(
        vr["note"]
            .as_str()
            .unwrap()
            .contains("模型列表不可用，对话可用")
    );
    let reqs_r = mock_r.requests();
    assert_eq!(reqs_r.len(), 2);
    assert!(reqs_r[1].starts_with("POST /responses HTTP/1.1"));
    let body_r = request_body(&reqs_r[1]);
    assert_eq!(body_r["model"], "gpt-5.4");
    assert_eq!(body_r["input"], "ping");
    assert_eq!(body_r["max_output_tokens"], 8);
    assert_eq!(body_r["stream"], false);

    // 4) 认证失败不假成功：/models 401 不误报 ok
    let mock3 = MockSeq::start(vec![(401, r#"{"error":"invalid api key"}"#.to_string())]);
    let v3 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock3.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v3["ok"], false);
    assert_eq!(v3["class"], "auth");
    assert_eq!(v3["label"], "认证失败");
    assert_eq!(v3["list_ok"], false);
    assert_eq!(v3["chat_ok"], false);
    assert_eq!(v3["http_status"], 401);
    assert_eq!(v3["chat_status"], Value::Null);
    assert_eq!(mock3.requests().len(), 1);
    assert!(!v3.to_string().contains(SECRET_A));

    // 5) /models 404 + chat 401：沿用 chat 的认证失败分类
    let mock4 = MockSeq::start(vec![
        (404, "{}".to_string()),
        (401, r#"{"error":"bad key"}"#.to_string()),
    ]);
    let v4 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock4.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v4["ok"], false);
    assert_eq!(v4["class"], "auth");
    assert_eq!(v4["list_ok"], false);
    assert_eq!(v4["chat_ok"], false);
    assert_eq!(v4["http_status"], 404);
    assert_eq!(v4["chat_status"], 401);
    assert_eq!(mock4.requests().len(), 2);
    assert!(!v4.to_string().contains(SECRET_A));

    // 6) 404 且未提供 model：失败且不发起对话请求
    let mock5 = MockSeq::start(vec![(404, "{}".to_string())]);
    let v5 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock5.base_url(),
                "protocol": "openai-chat",
                "api_key": SECRET_A
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v5["ok"], false);
    assert_eq!(v5["list_ok"], false);
    assert_eq!(v5["chat_ok"], false);
    assert_eq!(v5["http_status"], 404);
    assert_eq!(mock5.requests().len(), 1);
    assert!(v5["note"].as_str().unwrap().contains("未提供 model"));

    // 7) 使用已保存密钥测试，且 models.json / secret_dir 哈希与修改时间不变
    let mock6 = MockSeq::start(vec![(200, r#"{"data":[{"id":"m1"}]}"#.to_string())]);
    let saved_id = fx.add_iface(
        "draft-saved",
        "deepseek",
        "openai-chat",
        &mock6.base_url(),
        &["m1"],
        None,
        Some(SECRET_A),
    );
    let (models_hash, models_mtime) = file_fingerprint(&models_path(&fx.layout));
    let secrets_before = dir_fingerprints(&fx.secret_dir);
    let v6 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "interface_id": saved_id,
                "base_url": mock6.base_url()
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v6["ok"], true);
    assert_eq!(v6["list_ok"], true);
    assert_eq!(v6["models_found"], 1);
    assert!(!v6.to_string().contains(SECRET_A));
    assert_eq!(
        file_fingerprint(&models_path(&fx.layout)),
        (models_hash, models_mtime)
    );
    assert_eq!(dir_fingerprints(&fx.secret_dir), secrets_before);
    let stored = fx.stored();
    assert!(stored["checks"].get(saved_id.as_str()).is_none());

    // 8) vendor headers 与参数拒绝
    let mock7 = MockSeq::start(vec![(200, r#"{"data":[{"id":"claude-x"}]}"#.to_string())]);
    let v7 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock7.base_url(),
                "protocol": "anthropic-messages",
                "vendor": "anthropic",
                "api_key": SECRET_A,
                "model": "claude-x"
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v7["ok"], true);
    let header_req = mock7.requests()[0].to_ascii_lowercase();
    assert!(header_req.contains("x-api-key:"));
    assert!(header_req.contains("anthropic-version: 2023-06-01"));
    assert!(!header_req.contains("authorization:"));
    let err = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": "http://example.com/v1",
                "api_key": SECRET_A
            })
            .to_string()],
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("本机地址") || err.to_string().contains("https"),
        "{err}"
    );
    let err = fx
        .op(
            "models-check-draft",
            &[&json!({"base_url": mock.base_url()}).to_string()],
        )
        .unwrap_err();
    assert!(err.to_string().contains("api_key"), "{err}");
    assert!(fx.op("models-check-draft", &["not json"]).is_err());
    assert!(fx.op("models-check-draft", &["[]"]).is_err());
    assert!(fx.op("models-check-draft", &[]).is_err());
}

#[test]
fn models_check_draft_refuses_saved_secret_for_changed_base_url() {
    let fx = Fx::new();
    let id = fx.add_iface(
        "saved-key",
        "deepseek",
        "openai-chat",
        "https://api.example.test/v1",
        &["m1"],
        None,
        Some(SECRET_A),
    );
    let err = fx
        .op(
            "models-check-draft",
            &[&json!({
                "interface_id": id,
                "base_url": "https://other.example.test/v1",
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": "",
                "model": "m1"
            })
            .to_string()],
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("接口地址已修改"),
        "changed base_url must not reuse saved secret: {err}"
    );
}

#[test]
fn models_check_draft_probe_reports_tool_and_reasoning_capabilities_without_writing() {
    let fx = Fx::new();
    let mock = MockSeq::start(vec![
        (404, "{}".to_string()),
        (200, r#"{"choices":[{"message":{"content":"pong"}}]}"#.to_string()),
        (
            200,
            r#"{"choices":[{"message":{"tool_calls":[{"id":"call_1","type":"function","function":{"name":"ccb_ping","arguments":"{\"value\":\"ping\"}"}}]}}]}"#.to_string(),
        ),
        (
            200,
            r#"{"choices":[{"message":{"content":"pong","reasoning_content":"short thought"}}]}"#.to_string(),
        ),
    ]);
    let before_models = fs::read(models_path(&fx.layout)).ok();
    let v = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1",
                "probe": true
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["chat_ok"], true);
    assert_eq!(v["tools_ok"], true);
    assert_eq!(v["reasoning_effort"], "accepted");
    assert_eq!(v["probe_model"], "m1");
    assert!(v["probe_checked_ms"].as_u64().is_some());
    assert!(!v.to_string().contains(SECRET_A));
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 4);
    assert!(reqs[0].starts_with("GET /models HTTP/1.1"));
    assert!(reqs[1].starts_with("POST /chat/completions HTTP/1.1"));
    let tools_body = request_body(&reqs[2]);
    assert_eq!(tools_body["model"], "m1");
    assert!(tools_body["tools"][0]["function"]["name"] == "ccb_ping");
    assert_eq!(tools_body["tool_choice"], "auto");
    assert_eq!(tools_body["stream"], false);
    let reasoning_body = request_body(&reqs[3]);
    assert_eq!(reasoning_body["model"], "m1");
    assert_eq!(reasoning_body["reasoning_effort"], "low");
    assert_eq!(reasoning_body["max_tokens"], 16);
    assert_eq!(fs::read(models_path(&fx.layout)).ok(), before_models);

    let mock2 = MockSeq::start(vec![
        (404, "{}".to_string()),
        (
            200,
            r#"{"choices":[{"message":{"content":"pong"}}]}"#.to_string(),
        ),
        (400, r#"{"error":"tools are not supported"}"#.to_string()),
        (
            400,
            r#"{"error":"unsupported parameter reasoning_effort"}"#.to_string(),
        ),
    ]);
    let v2 = fx
        .op(
            "models-check-draft",
            &[&json!({
                "base_url": mock2.base_url(),
                "protocol": "openai-chat",
                "vendor": "deepseek",
                "api_key": SECRET_A,
                "model": "m1",
                "probe": true
            })
            .to_string()],
        )
        .unwrap();
    assert_eq!(v2["ok"], true);
    assert_eq!(v2["tools_ok"], false);
    assert_eq!(v2["reasoning_effort"], "rejected");
    assert_eq!(mock2.requests().len(), 4);
    assert!(!v2.to_string().contains(SECRET_A));
}

// ---------------------------------------------------------------------------
// V-P1-15 余额自动识别、查询与缓存（models-balance，mock HTTP）
// ---------------------------------------------------------------------------

fn balance_ok_body(total: &str) -> String {
    json!({
        "is_available": true,
        "balance_infos": [{
            "currency": "CNY",
            "total_balance": total,
            "granted_balance": "10.00",
            "topped_up_balance": "100.00"
        }]
    })
    .to_string()
}

fn secret_fp_for_test(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hex(&hasher.finalize()).chars().take(16).collect()
}

#[test]
fn balance_parse_deepseek_response_and_rejects_malformed() {
    let body = br#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"110.00","granted_balance":"10.00","topped_up_balance":"100.00"}]}"#;
    let (available, balances, low) = parse_deepseek_balance(body).unwrap();
    assert_eq!(available, Some(true));
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0]["currency"], "CNY");
    assert_eq!(balances[0]["total"], "110.00");
    assert_eq!(balances[0]["granted"], "10.00");
    assert_eq!(balances[0]["topped_up"], "100.00");
    assert!(!low);

    // 多币种、数值型 total、低额阈值边界（CNY 低于 5 才标记）
    let multi = json!({"balance_infos":[
        {"currency":"CNY","total_balance":4.99},
        {"currency":"USD","total_balance":"20.00"}
    ]});
    let (available, balances, low) = parse_deepseek_balance(multi.to_string().as_bytes()).unwrap();
    assert_eq!(available, None);
    assert_eq!(balances.len(), 2);
    assert_eq!(balances[0]["total"], "4.99");
    assert_eq!(balances[1]["currency"], "USD");
    assert!(low);
    let boundary = json!({"balance_infos":[{"currency":"CNY","total_balance":"5.00"}]});
    assert!(
        !parse_deepseek_balance(boundary.to_string().as_bytes())
            .unwrap()
            .2
    );

    // 非法响应全部报错，不返回伪余额
    for bad in [
        b"not json".as_slice(),
        br#"[]"#.as_slice(),
        br#"{"balance_infos":[]}"#.as_slice(),
        br#"{"balance_infos":"x"}"#.as_slice(),
        br#"{"is_available":"yes","balance_infos":[{"currency":"CNY","total_balance":"1.00"}]}"#
            .as_slice(),
        br#"{"balance_infos":[{"currency":"C N Y","total_balance":"1.00"}]}"#.as_slice(),
        br#"{"balance_infos":[{"currency":"CNY","total_balance":"abc"}]}"#.as_slice(),
        br#"{"balance_infos":[{"currency":"CNY","total_balance":"-1"}]}"#.as_slice(),
    ] {
        assert!(
            parse_deepseek_balance(bad).is_err(),
            "应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn balance_provider_recognizes_only_official_deepseek_host() {
    assert_eq!(
        identify_balance_provider("https://api.deepseek.com/v1"),
        Some("deepseek")
    );
    assert_eq!(
        identify_balance_provider("https://API.DEEPSEEK.COM:443/v1"),
        Some("deepseek")
    );
    assert_eq!(
        identify_balance_provider("https://api.deepseek.com"),
        Some("deepseek")
    );
    for bad in [
        "https://api.deepseek.com.evil.example/v1",
        "https://evil.example/api.deepseek.com",
        "https://api.deepseek.com@evil.example/v1",
        "ftp://api.deepseek.com/v1",
        "api.deepseek.com",
        "",
    ] {
        assert_eq!(identify_balance_provider(bad), None, "{bad}");
    }
    assert_eq!(
        DEEPSEEK_BALANCE_URL,
        "https://api.deepseek.com/user/balance"
    );
}

#[test]
fn balance_deepseek_groups_by_key_merges_aliases_parses_and_caches() {
    let fx = Fx::new();
    let _id1 = fx.add_iface(
        "ds-one",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let _id2 = fx.add_iface(
        "ds-two",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let _id3 = fx.add_iface(
        "ds-three",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let _id4 = fx.add_iface(
        "ds-other-key",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_B),
    );
    let _id5 = fx.add_iface(
        "openai-main",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_A),
    );
    // 识别按 host：供应商标成 custom 但地址是官方 DeepSeek 也识别并合并别名
    let _id6 = fx.add_iface(
        "ds-custom-vendor",
        "custom",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let models_before = fs::read_to_string(models_path(&fx.layout)).unwrap();
    let mock = MockSeq::start(vec![
        (200, balance_ok_body("12.34")),
        (200, balance_ok_body("7.00")),
    ]);
    let endpoint = format!("{}/user/balance", mock.base_url());
    let v = models_balance_at_with(
        &fx.layout,
        &fx.secret_dir,
        "{}",
        Some(endpoint.as_str()),
        1000,
    )
    .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["ttl_ms"], BALANCE_TTL_MS);
    let wallets = v["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 3);
    let a = &wallets[0];
    assert_eq!(a["provider"], "deepseek");
    assert_eq!(a["provider_label"], "DeepSeek");
    assert_eq!(a["source"], "自动 · DeepSeek");
    assert_eq!(a["status"], "ok");
    assert_eq!(a["http_status"], 200);
    assert_eq!(
        a["aliases"],
        json!(["ds-one", "ds-two", "ds-three", "ds-custom-vendor"])
    );
    assert_eq!(a["interface_ids"].as_array().unwrap().len(), 4);
    let fp_a = secret_fp_for_test(SECRET_A);
    assert_eq!(a["key_fp"], json!(fp_a));
    assert_eq!(a["balances"][0]["currency"], "CNY");
    assert_eq!(a["balances"][0]["total"], "12.34");
    assert_eq!(a["balances"][0]["granted"], "10.00");
    assert_eq!(a["balances"][0]["topped_up"], "100.00");
    assert_eq!(a["is_available"], true);
    assert_eq!(a["low_balance"], false);
    assert_eq!(a["cached"], false);
    let checked_a = a["checked_ms"].as_u64().unwrap();
    assert_eq!(
        a["expires_ms"].as_u64().unwrap(),
        checked_a + BALANCE_TTL_MS
    );
    assert!(a["age_ms"].is_u64());
    let b = &wallets[1];
    assert_eq!(b["status"], "ok");
    assert_eq!(b["key_fp"], json!(secret_fp_for_test(SECRET_B)));
    assert_eq!(b["aliases"], json!(["ds-other-key"]));
    assert_eq!(b["balances"][0]["total"], "7.00");
    let c = &wallets[2];
    assert_eq!(c["status"], "unsupported");
    assert_eq!(c["aliases"], json!(["openai-main"]));
    assert!(c["source"].is_null());
    let detail = c["detail"].as_str().unwrap();
    assert!(detail.contains("暂不支持自动查询"), "{detail}");
    assert!(detail.contains("openai"), "{detail}");
    assert_eq!(c["balances"], json!([]));

    // 两个可查询钱包各请求一次，路径与鉴权头正确；响应与缓存均不含 Key 明文
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2);
    for req in &reqs {
        assert!(req.starts_with("GET /user/balance HTTP/1.1"), "{req}");
    }
    let lower0 = reqs[0].to_ascii_lowercase();
    assert!(lower0.contains(&format!(
        "authorization: bearer {}",
        SECRET_A.to_ascii_lowercase()
    )));
    let lower1 = reqs[1].to_ascii_lowercase();
    assert!(lower1.contains(&format!(
        "authorization: bearer {}",
        SECRET_B.to_ascii_lowercase()
    )));
    let text = v.to_string();
    assert!(!text.contains(SECRET_A));
    assert!(!text.contains(SECRET_B));
    assert!(!text.contains("Bearer"));
    assert_eq!(
        fs::read_to_string(models_path(&fx.layout)).unwrap(),
        models_before
    );
    let cache_text = fs::read_to_string(balance_cache_path(&fx.layout)).unwrap();
    assert!(!cache_text.contains(SECRET_A));
    assert!(!cache_text.contains(SECRET_B));
    assert!(cache_text.contains(&fp_a));
    let entries = read_balance_cache(&fx.layout);
    assert_eq!(entries.len(), 2);
    let entry_a = entries
        .get(&format!("deepseek:{fp_a}"))
        .expect("缓存应带 DeepSeek 钱包条目");
    assert_eq!(entry_a["provider"], "deepseek");
    assert_eq!(entry_a["key_fp"], json!(fp_a));
    assert!(entry_a.get("key").is_none());
    assert!(entry_a.get("secret").is_none());

    // 缓存有效期内直接复用，不再发 HTTP
    let cached = models_balance_at_with(
        &fx.layout,
        &fx.secret_dir,
        "{}",
        Some(endpoint.as_str()),
        1000,
    )
    .unwrap();
    assert_eq!(mock.requests().len(), 2);
    assert_eq!(cached["wallets"][0]["cached"], true);
    assert_eq!(
        cached["wallets"][0]["checked_ms"].as_u64().unwrap(),
        checked_a
    );

    // 过期后重新查询；余额低于 5 元如实标记 low_balance
    let mut entries = read_balance_cache(&fx.layout);
    for entry in entries.values_mut() {
        entry["expires_ms"] = json!(1);
    }
    write_balance_cache(&fx.layout, &entries).unwrap();
    let mock2 = MockSeq::start(vec![
        (200, balance_ok_body("3.50")),
        (200, balance_ok_body("8.00")),
    ]);
    let endpoint2 = format!("{}/user/balance", mock2.base_url());
    let expired = models_balance_at_with(
        &fx.layout,
        &fx.secret_dir,
        "{}",
        Some(endpoint2.as_str()),
        1000,
    )
    .unwrap();
    assert_eq!(mock2.requests().len(), 2);
    assert_eq!(expired["wallets"][0]["cached"], false);
    assert_eq!(expired["wallets"][0]["low_balance"], true);
    assert_eq!(expired["wallets"][0]["balances"][0]["total"], "3.50");
    assert_eq!(expired["wallets"][1]["low_balance"], false);
    assert_eq!(expired["wallets"][1]["balances"][0]["total"], "8.00");

    // force=true 绕过缓存
    let mock3 = MockSeq::start(vec![
        (200, balance_ok_body("20.00")),
        (200, balance_ok_body("21.00")),
    ]);
    let endpoint3 = format!("{}/user/balance", mock3.base_url());
    let forced = models_balance_at_with(
        &fx.layout,
        &fx.secret_dir,
        r#"{"force":true}"#,
        Some(endpoint3.as_str()),
        1000,
    )
    .unwrap();
    assert_eq!(mock3.requests().len(), 2);
    assert_eq!(forced["wallets"][0]["cached"], false);
    assert_eq!(forced["wallets"][0]["balances"][0]["total"], "20.00");
    assert_eq!(forced["wallets"][1]["balances"][0]["total"], "21.00");
}

#[test]
fn balance_branches_no_key_unsupported_auth_bad_response_network_and_timeout() {
    // 缺 Key / 非白名单平台 / 自定义地址：生产入口（无 override）不发任何请求
    let fx = Fx::new();
    fx.add_iface(
        "ds-nokey",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        None,
    );
    fx.add_iface(
        "openai-main",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_B),
    );
    fx.add_iface(
        "ds-evil-addr",
        "deepseek",
        "openai-chat",
        "https://evil.example/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let mock_unused = MockSeq::start(vec![(200, balance_ok_body("99.00"))]);
    let unused_endpoint = format!("{}/user/balance", mock_unused.base_url());
    let v = models_balance_at_with(
        &fx.layout,
        &fx.secret_dir,
        "{}",
        Some(unused_endpoint.as_str()),
        1000,
    )
    .unwrap();
    let wallets = v["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 3);
    assert_eq!(wallets[0]["status"], "no_key");
    assert_eq!(wallets[0]["status_label"], "未保存密钥");
    let no_key_detail = wallets[0]["detail"].as_str().unwrap();
    assert!(no_key_detail.contains("尚未保存密钥"), "{no_key_detail}");
    assert!(wallets[0]["checked_ms"].is_null());
    assert_eq!(wallets[1]["status"], "unsupported");
    assert!(
        wallets[1]["detail"]
            .as_str()
            .unwrap()
            .contains("暂不支持自动查询")
    );
    assert!(
        wallets[1]["detail"]
            .as_str()
            .unwrap()
            .contains("api.openai.com")
    );
    assert_eq!(wallets[2]["status"], "unsupported");
    assert!(
        wallets[2]["detail"]
            .as_str()
            .unwrap()
            .contains("evil.example"),
        "非白名单地址不得被请求：{}",
        wallets[2]["detail"]
    );
    assert!(mock_unused.requests().is_empty());
    assert!(!balance_cache_path(&fx.layout).exists());
    assert!(!v.to_string().contains(SECRET_A));
    assert!(!v.to_string().contains(SECRET_B));

    // 401：中文原因 + HTTP 状态；错误响应体里的 Key 被脱敏，错误结果也会缓存
    let fx_auth = Fx::new();
    fx_auth.add_iface(
        "ds-auth",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let mock401 = MockSeq::start(vec![(
        401,
        format!(r#"{{"error":"invalid api key {SECRET_A}"}}"#),
    )]);
    let ep401 = format!("{}/user/balance", mock401.base_url());
    let auth = models_balance_at_with(
        &fx_auth.layout,
        &fx_auth.secret_dir,
        "{}",
        Some(ep401.as_str()),
        1000,
    )
    .unwrap();
    let w = &auth["wallets"][0];
    assert_eq!(w["status"], "auth");
    assert_eq!(w["status_label"], "认证失败（API Key 无效或已过期）");
    assert_eq!(w["http_status"], 401);
    assert!(w["detail"].as_str().unwrap().contains("HTTP 401"));
    assert_eq!(w["balances"], json!([]));
    assert!(w["low_balance"].is_null());
    assert!(!auth.to_string().contains(SECRET_A));
    let auth_cache = fs::read_to_string(balance_cache_path(&fx_auth.layout)).unwrap();
    assert!(!auth_cache.contains(SECRET_A));
    let auth_cached = models_balance_at_with(
        &fx_auth.layout,
        &fx_auth.secret_dir,
        "{}",
        Some(ep401.as_str()),
        1000,
    )
    .unwrap();
    assert_eq!(mock401.requests().len(), 1);
    assert_eq!(auth_cached["wallets"][0]["cached"], true);
    assert_eq!(auth_cached["wallets"][0]["status"], "auth");

    // 200 但响应格式异常：不伪造余额
    let fx_bad = Fx::new();
    fx_bad.add_iface(
        "ds-bad",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let mock_bad = MockSeq::start(vec![(200, r#"{"unexpected":true}"#.to_string())]);
    let ep_bad = format!("{}/user/balance", mock_bad.base_url());
    let bad = models_balance_at_with(
        &fx_bad.layout,
        &fx_bad.secret_dir,
        "{}",
        Some(ep_bad.as_str()),
        1000,
    )
    .unwrap();
    let w = &bad["wallets"][0];
    assert_eq!(w["status"], "bad_response");
    assert_eq!(w["status_label"], "响应格式异常");
    assert_eq!(w["http_status"], 200);
    assert_eq!(w["balances"], json!([]));
    assert!(w["detail"].as_str().unwrap().contains("余额响应异常"));

    // 超时：短超时注入 + 挂起 mock
    let fx_timeout = Fx::new();
    fx_timeout.add_iface(
        "ds-timeout",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let hang = MockHang::start(5000);
    let ep_timeout = format!("{}/user/balance", hang.base_url());
    let started = std::time::Instant::now();
    let timeout = models_balance_at_with(
        &fx_timeout.layout,
        &fx_timeout.secret_dir,
        "{}",
        Some(ep_timeout.as_str()),
        1000,
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(9));
    let w = &timeout["wallets"][0];
    assert_eq!(w["status"], "timeout");
    assert_eq!(w["status_label"], "查询超时");
    assert!(w["http_status"].is_null());
    assert!(w["checked_ms"].is_u64());
    let detail = w["detail"].as_str().unwrap();
    assert!(detail.contains("超时"), "{detail}");
    assert!(!timeout.to_string().contains(SECRET_A));

    // 网络错误：连接被拒绝的本地端口
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let fx_net = Fx::new();
    fx_net.add_iface(
        "ds-net",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let ep_net = format!("http://127.0.0.1:{port}/user/balance");
    let network = models_balance_at_with(
        &fx_net.layout,
        &fx_net.secret_dir,
        "{}",
        Some(ep_net.as_str()),
        500,
    )
    .unwrap();
    let w = &network["wallets"][0];
    assert_eq!(w["status"], "network");
    assert_eq!(w["status_label"], "网络错误");
    assert!(w["http_status"].is_null());
    assert!(w["detail"].as_str().unwrap().contains("网络"));
    assert!(!network.to_string().contains(SECRET_A));
}

#[test]
fn balance_op_validates_args_and_handles_unsupported_without_network() {
    let fx = Fx::new();
    fx.add_iface(
        "openai-main",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        None,
    );
    let v = fx.op("models-balance", &[]).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["ttl_ms"], BALANCE_TTL_MS);
    assert_eq!(v["wallets"].as_array().unwrap().len(), 1);
    assert_eq!(v["wallets"][0]["status"], "unsupported");
    let v = fx.op("models-balance", &["{}"]).unwrap();
    assert_eq!(v["wallets"][0]["status"], "unsupported");
    assert!(fx.op("models-balance", &["[]"]).is_err());
    assert!(fx.op("models-balance", &["not json"]).is_err());
    assert!(fx.op("models-balance", &[r#"{"force":"yes"}"#]).is_err());
    assert!(fx.op("models-balance", &["{}", "extra"]).is_err());
}

// ---------------------------------------------------------------------------
// V-P1-17 模型能力批量探测与回填（models-probe-batch，mock HTTP）
// ---------------------------------------------------------------------------

#[test]
fn probe_batch_requires_confirm_and_lists_untested_candidates() {
    let fx = Fx::new();
    let mock = MockSeq::start(vec![chat_ok("never called")]);
    let base = mock.base_url();
    let id1 = fx.add_iface(
        "probe-one",
        "deepseek",
        "openai-chat",
        &base,
        &["m1"],
        None,
        Some(SECRET_A),
    );
    let id2 = fx.add_iface(
        "probe-two",
        "deepseek",
        "openai-chat",
        &base,
        &["m2"],
        None,
        Some(SECRET_A),
    );
    let id3 = fx.add_iface(
        "probe-done",
        "deepseek",
        "openai-chat",
        &base,
        &["m3"],
        None,
        Some(SECRET_A),
    );
    let id4 = fx.add_iface(
        "probe-nosecret",
        "deepseek",
        "openai-chat",
        &base,
        &["m4"],
        None,
        None,
    );
    let id5 = fx.add_iface(
        "probe-responses",
        "openai",
        "responses",
        &base,
        &["m5"],
        None,
        Some(SECRET_A),
    );
    // 已探测：tools_ok 且 cap_checked_ms 晚于 cred_updated_ms
    let mut raw = fx.stored();
    for iface in raw["interfaces"].as_array_mut().unwrap() {
        if iface["id"] == json!(id3) {
            iface["models"][0]["tools_ok"] = json!(true);
            iface["models"][0]["reasoning_effort"] = json!("accepted");
            iface["models"][0]["cap_checked_ms"] = json!(now() + 10_000);
        }
    }
    fx.write_stored(&raw);
    let v = fx.op("models-probe-batch", &[]).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["authorized"], false);
    assert_eq!(v["confirm_required"], true);
    assert_eq!(v["count"], 2);
    assert_eq!(v["limit"], PROBE_BATCH_LIMIT);
    let candidates = v["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["interface_id"], json!(id1));
    assert_eq!(candidates[0]["model"], "m1");
    assert_eq!(candidates[0]["reason"], "尚未探测工具能力");
    assert_eq!(candidates[1]["interface_id"], json!(id2));
    let skipped = v["skipped"].as_array().unwrap();
    let reason_of = |id: &str| {
        skipped
            .iter()
            .find(|s| s["interface_id"] == json!(id))
            .map(|s| s["reason"].as_str().unwrap().to_string())
    };
    assert_eq!(reason_of(&id3).as_deref(), Some("已探测，无需重复"));
    assert_eq!(reason_of(&id4).as_deref(), Some("尚未保存密钥，无法探测"));
    assert_eq!(
        reason_of(&id5).as_deref(),
        Some("协议不支持能力探测（仅 OpenAI Chat）")
    );
    // dry-run 和显式 confirm:false 都不发任何请求
    assert!(mock.requests().is_empty());
    let v2 = fx
        .op("models-probe-batch", &[r#"{"confirm":false}"#])
        .unwrap();
    assert_eq!(v2["dry_run"], true);
    assert!(mock.requests().is_empty());
    // 参数校验
    assert!(fx.op("models-probe-batch", &["not json"]).is_err());
    assert!(
        fx.op("models-probe-batch", &[r#"{"confirm":"yes"}"#])
            .is_err()
    );
    assert!(fx.op("models-probe-batch", &["{}", "x"]).is_err());
    // 没有候选时 confirm 也不发请求
    let fx2 = Fx::new();
    let mock2 = MockSeq::start(vec![chat_ok("unused")]);
    fx2.add_iface(
        "none",
        "openai",
        "openai-chat",
        &mock2.base_url(),
        &["m1"],
        None,
        None,
    );
    let none = fx2
        .op("models-probe-batch", &[r#"{"confirm":true}"#])
        .unwrap();
    assert_eq!(none["count"], 0);
    assert_eq!(none["results"], json!([]));
    assert_eq!(none["succeeded"], 0);
    assert!(mock2.requests().is_empty());
}

#[test]
fn probe_batch_partial_failure_keeps_successes_and_backfills_optional_fields() {
    let fx = Fx::new();
    let tools_ok_body = json!({
        "choices": [{
            "message": {"tool_calls": [{
                "id": "call_1",
                "type": "function",
                "function": {"name": "ccb_ping", "arguments": "{\"value\":\"ping\"}"}
            }]},
            "finish_reason": "tool_calls"
        }]
    })
    .to_string();
    let reasoning_ok_body = json!({
        "choices": [{"message": {"content": "pong", "reasoning_content": "thinking"}}],
        "usage": {"completion_tokens_details": {"reasoning_tokens": 2}}
    })
    .to_string();
    let mock = MockSeq::start(vec![
        (200, tools_ok_body),
        (200, reasoning_ok_body),
        (500, r#"{"error":"server down"}"#.to_string()),
        (500, r#"{"error":"server down"}"#.to_string()),
        (400, r#"{"error":"tools are not supported"}"#.to_string()),
        (
            400,
            r#"{"error":"unsupported parameter reasoning_effort"}"#.to_string(),
        ),
    ]);
    let base = mock.base_url();
    let id1 = fx.add_iface(
        "batch-one",
        "deepseek",
        "openai-chat",
        &base,
        &["m1"],
        None,
        Some(SECRET_A),
    );
    let id2 = fx.add_iface(
        "batch-two",
        "deepseek",
        "openai-chat",
        &base,
        &["m2"],
        None,
        Some(SECRET_B),
    );
    let id3 = fx.add_iface(
        "batch-three",
        "deepseek",
        "openai-chat",
        &base,
        &["m3"],
        None,
        Some(SECRET_A),
    );
    let v = fx
        .op("models-probe-batch", &[r#"{"confirm":true}"#])
        .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["dry_run"], false);
    assert_eq!(v["authorized"], true);
    assert_eq!(v["count"], 3);
    assert_eq!(v["succeeded"], 2);
    assert_eq!(v["failed"], 1);
    assert_eq!(v["updated"], 2);
    assert_eq!(v["remaining"], 0);
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["interface_id"], json!(id1));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["tools_ok"], true);
    assert_eq!(results[0]["reasoning_effort"], "accepted");
    assert!(results[0]["cap_checked_ms"].as_u64().is_some());
    assert_eq!(results[1]["interface_id"], json!(id2));
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["status"], "failed");
    assert!(results[1]["tools_ok"].is_null());
    assert!(results[1]["cap_checked_ms"].is_null());
    assert_eq!(results[2]["interface_id"], json!(id3));
    assert_eq!(results[2]["ok"], true);
    assert_eq!(results[2]["tools_ok"], false);
    assert_eq!(results[2]["reasoning_effort"], "rejected");
    assert!(results[2]["cap_checked_ms"].as_u64().is_some());
    assert!(!v.to_string().contains(SECRET_A));
    assert!(!v.to_string().contains(SECRET_B));

    // 请求仅为最小能力探测（每接口 2 次 POST /chat/completions）
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 6);
    for req in &reqs {
        assert!(req.starts_with("POST /chat/completions HTTP/1.1"));
    }
    let first_body = request_body(&reqs[0]);
    assert_eq!(first_body["model"], "m1");
    assert_eq!(first_body["tools"][0]["function"]["name"], "ccb_ping");
    assert_eq!(first_body["stream"], false);
    let second_body = request_body(&reqs[1]);
    assert_eq!(second_body["model"], "m1");
    assert_eq!(second_body["reasoning_effort"], "low");
    assert_eq!(request_body(&reqs[2])["model"], "m2");
    assert_eq!(request_body(&reqs[4])["model"], "m3");

    // 部分失败不回滚：成功项已写入 models.json，失败项未写能力字段
    let stored = fx.stored();
    let model_of = |id: &str| {
        stored["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == json!(id))
            .unwrap()["models"][0]
            .clone()
    };
    let m1 = model_of(&id1);
    assert_eq!(m1["tools_ok"], true);
    assert_eq!(m1["reasoning_effort"], "accepted");
    assert!(m1["cap_checked_ms"].as_u64().is_some());
    let m2 = model_of(&id2);
    assert!(m2.get("tools_ok").is_none());
    assert!(m2.get("cap_checked_ms").is_none());
    assert!(m2.get("reasoning_effort").is_none());
    let m3 = model_of(&id3);
    assert_eq!(m3["tools_ok"], false);
    assert_eq!(m3["reasoning_effort"], "rejected");
    assert!(m3["cap_checked_ms"].as_u64().is_some());
    let stored_text = fs::read_to_string(models_path(&fx.layout)).unwrap();
    assert!(!stored_text.contains(SECRET_A));
    assert!(!stored_text.contains(SECRET_B));

    // 再次 dry-run：只剩余失败项，说明成功项没有被回滚
    let plan = fx
        .op("models-probe-batch", &[r#"{"confirm":false}"#])
        .unwrap();
    let remaining = plan["candidates"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["interface_id"], json!(id2));
    assert_eq!(remaining[0]["model"], "m2");
    assert!(
        remaining[0]["reason"]
            .as_str()
            .unwrap()
            .contains("尚未探测")
    );
}

#[test]
fn probe_batch_timeout_marks_failed_and_does_not_write() {
    let fx = Fx::new();
    let hang = MockHang::start(5000);
    let id = fx.add_iface(
        "probe-hang",
        "deepseek",
        "openai-chat",
        &hang.base_url(),
        &["m1"],
        None,
        Some(SECRET_A),
    );
    let started = std::time::Instant::now();
    let v = models_probe_batch_core(&fx.layout, &fx.secret_dir, true, 1000).unwrap();
    assert!(started.elapsed() < Duration::from_secs(9));
    assert_eq!(v["succeeded"], 0);
    assert_eq!(v["failed"], 1);
    let r = &v["results"][0];
    assert_eq!(r["interface_id"], json!(id));
    assert_eq!(r["ok"], false);
    assert_eq!(r["status"], "failed");
    assert!(r["tools_ok"].is_null());
    assert!(!v.to_string().contains(SECRET_A));
    let stored = fx.stored();
    let model = &stored["interfaces"][0]["models"][0];
    assert!(model.get("tools_ok").is_none());
    assert!(model.get("cap_checked_ms").is_none());
    assert!(model.get("reasoning_effort").is_none());
}

#[test]
fn credential_change_clears_capability_fields_and_marks_old_probe_stale() {
    let fx = Fx::new();
    let mut iface = iface_with(
        "cap-cred",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
    );
    iface["models"][0]["chat_ok"] = json!(true);
    iface["models"][0]["tools_ok"] = json!(true);
    iface["models"][0]["reasoning_effort"] = json!("accepted");
    iface["models"][0]["cap_checked_ms"] = json!(now());
    let saved = fx.save(iface);
    let id = saved["id"].as_str().unwrap().to_string();
    fx.op("models-set-secret", &[&id, SECRET_A]).unwrap();
    // 仅改备注：保留旧能力字段
    let mut same = saved.clone();
    same["notes"] = json!("备注变更");
    let kept = fx.save(same);
    assert_eq!(kept["models"][0]["tools_ok"], true);
    assert_eq!(kept["models"][0]["reasoning_effort"], "accepted");
    assert!(kept["models"][0]["cap_checked_ms"].as_u64().is_some());
    // 修改地址（凭证变更）→ 能力字段被清除，重新标为未测
    let mut changed = kept.clone();
    changed["base_url"] = json!("https://api.deepseek.com/v2");
    let fresh = fx.save(changed);
    assert!(fresh["models"][0].get("tools_ok").is_none());
    assert!(fresh["models"][0].get("chat_ok").is_none());
    assert!(fresh["models"][0].get("reasoning_effort").is_none());
    assert!(fresh["models"][0].get("cap_checked_ms").is_none());
    assert!(
        fresh["cred_updated_ms"].as_u64().unwrap() >= kept["cred_updated_ms"].as_u64().unwrap()
    );
    // 旧数据中 cap_checked_ms 早于 cred_updated_ms：列为过期候选
    let mut raw = fx.stored();
    for i in raw["interfaces"].as_array_mut().unwrap() {
        if i["id"] == json!(id) {
            i["models"][0]["tools_ok"] = json!(true);
            i["models"][0]["cap_checked_ms"] = json!(1);
            i["cred_updated_ms"] = json!(2);
        }
    }
    fx.write_stored(&raw);
    let plan = fx.op("models-probe-batch", &[]).unwrap();
    let candidates = plan["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["interface_id"], json!(id));
    assert!(candidates[0]["reason"].as_str().unwrap().contains("过期"));
}

// ---------------------------------------------------------------------------
// V-P1-16 多厂商余额解析/聚合、内置价格表、billing-overview 与自动计费
// ---------------------------------------------------------------------------

#[test]
fn balance_parses_moonshot_siliconflow_and_openrouter_with_validation() {
    let moon = json!({
        "code": 0,
        "status": true,
        "data": {
            "available_balance": "12.34",
            "voucher_balance": "2.00",
            "cash_balance": "10.34"
        }
    });
    let (available, balances, low) = parse_moonshot_balance(moon.to_string().as_bytes()).unwrap();
    assert_eq!(available, Some(true));
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0]["currency"], "CNY");
    assert_eq!(balances[0]["total"], "12.34");
    assert_eq!(balances[0]["granted"], "2.00");
    assert_eq!(balances[0]["topped_up"], "10.34");
    assert!(!low);
    let low_moon = json!({"data": {"available_balance": "3.00"}});
    let (_, _, low) = parse_moonshot_balance(low_moon.to_string().as_bytes()).unwrap();
    assert!(low);

    let sf = json!({
        "code": 20000,
        "message": "Ok",
        "status": true,
        "data": {"balance": "88.88", "chargeBalance": "80.00"}
    });
    let (available, balances, low) = parse_siliconflow_balance(sf.to_string().as_bytes()).unwrap();
    assert_eq!(available, Some(true));
    assert_eq!(balances[0]["currency"], "CNY");
    assert_eq!(balances[0]["total"], "88.88");
    assert_eq!(balances[0]["topped_up"], "80.00");
    assert!(!low);

    let or = json!({
        "data": {"total_credits": "50.50", "total_usage": "12.25"}
    });
    let (available, balances, low) = parse_openrouter_balance(or.to_string().as_bytes()).unwrap();
    assert_eq!(available, None);
    assert_eq!(balances[0]["currency"], "USD");
    assert_eq!(balances[0]["total"], "38.25");
    assert_eq!(balances[0]["total_credits"], "50.50");
    assert_eq!(balances[0]["total_usage"], "12.25");
    assert!(!low);

    // 非法响应全部如实报错，不返回伪余额
    for bad in [
        b"not json".as_slice(),
        br#"[]"#.as_slice(),
        br#"{"status":false,"data":{"available_balance":"1.00"}}"#.as_slice(),
        br#"{"code":1,"data":{"available_balance":"1.00"}}"#.as_slice(),
        br#"{"data":{"available_balance":"abc"}}"#.as_slice(),
        br#"{"data":{"available_balance":"-1.00"}}"#.as_slice(),
        br#"{"data":{}}"#.as_slice(),
    ] {
        assert!(
            parse_moonshot_balance(bad).is_err(),
            "moonshot 应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }
    for bad in [
        b"not json".as_slice(),
        br#"{"status":false,"data":{"balance":"1.00"}}"#.as_slice(),
        br#"{"code":123,"data":{"balance":"1.00"}}"#.as_slice(),
        br#"{"data":{"balance":"-1"}}"#.as_slice(),
        br#"{"data":{"balance":"NaN"}}"#.as_slice(),
        br#"{"data":{}}"#.as_slice(),
    ] {
        assert!(
            parse_siliconflow_balance(bad).is_err(),
            "siliconflow 应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }
    for bad in [
        b"not json".as_slice(),
        br#"[]"#.as_slice(),
        br#"{"data":{}}"#.as_slice(),
        br#"{"data":{"total_credits":"abc","total_usage":"1.00"}}"#.as_slice(),
        br#"{"data":{"total_credits":"1.00","total_usage":"-1.00"}}"#.as_slice(),
    ] {
        assert!(
            parse_openrouter_balance(bad).is_err(),
            "openrouter 应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }
    // total_usage 缺省视为 0.00（新账户尚未消费）
    let (_, balances, _) =
        parse_openrouter_balance(br#"{"data":{"total_credits":"1.00"}}"#).unwrap();
    assert_eq!(balances[0]["total"], "1.00");
}

#[test]
fn balance_four_providers_dedupe_same_vendor_keys_and_aggregate_exactly() {
    let fx = Fx::new();
    let id_ds_a = fx.add_iface(
        "ds-a",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let id_ds_b = fx.add_iface(
        "ds-b",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_B),
    );
    let id_moon = fx.add_iface(
        "kimi-main",
        "custom",
        "openai-chat",
        "https://api.moonshot.cn/v1",
        &["moonshot-v1-8k"],
        None,
        Some(SECRET_A),
    );
    let id_sf = fx.add_iface(
        "silicon-main",
        "custom",
        "openai-chat",
        "https://api.siliconflow.cn/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_B),
    );
    let id_or = fx.add_iface(
        "openrouter-main",
        "custom",
        "openai-chat",
        "https://openrouter.ai/api/v1",
        &["openrouter/auto"],
        None,
        Some(SECRET_A),
    );
    let _ = (id_ds_a, id_ds_b, id_moon, id_sf, id_or);

    let ds_mock = MockSeq::start(vec![
        (200, balance_ok_body("0.10")),
        (200, balance_ok_body("0.20")),
    ]);
    let moon_mock = MockSeq::start(vec![(
        200,
        json!({"code": 0, "data": {"available_balance": "12.34"}}).to_string(),
    )]);
    let sf_mock = MockSeq::start(vec![(
        200,
        json!({"code": 20000, "data": {"balance": "88.88"}}).to_string(),
    )]);
    let or_mock = MockSeq::start(vec![(
        200,
        json!({"data": {"total_credits": "50.50", "total_usage": "12.25"}}).to_string(),
    )]);
    let ds_ep = format!("{}/user/balance", ds_mock.base_url());
    let moon_ep = format!("{}/v1/users/me/balance", moon_mock.base_url());
    let sf_ep = format!("{}/v1/user/info", sf_mock.base_url());
    let or_ep = format!("{}/api/v1/credits", or_mock.base_url());
    let overrides = BalanceEndpoints {
        deepseek: Some(ds_ep.as_str()),
        moonshot: Some(moon_ep.as_str()),
        siliconflow: Some(sf_ep.as_str()),
        openrouter: Some(or_ep.as_str()),
    };
    let v = models_balance_at_with_endpoints(
        &fx.layout,
        &fx.secret_dir,
        r#"{"force":true}"#,
        &overrides,
        2000,
    )
    .unwrap();
    let wallets = v["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 5);
    assert_eq!(ds_mock.requests().len(), 2);
    assert_eq!(moon_mock.requests().len(), 1);
    assert_eq!(sf_mock.requests().len(), 1);
    assert_eq!(or_mock.requests().len(), 1);

    // 凭证级 wallets 仍保留同厂商不同 Key 各自查询结果（逐接口展示用），但聚合按厂商去重只计一次
    let a = &wallets[0];
    assert_eq!(a["provider"], "deepseek");
    assert_eq!(a["aliases"], json!(["ds-a"]));
    assert_eq!(a["key_fp"], json!(secret_fp_for_test(SECRET_A)));
    assert_eq!(a["is_official"], true);
    assert_eq!(a["pricing_vendor"], "deepseek");
    assert_eq!(a["endpoint"], DEEPSEEK_BALANCE_URL);
    assert_eq!(a["balances"][0]["total"], "0.10");
    assert_eq!(a["wallet_group_id"], "wallet:deepseek");
    let b = &wallets[1];
    assert_eq!(b["aliases"], json!(["ds-b"]));
    assert_eq!(b["key_fp"], json!(secret_fp_for_test(SECRET_B)));
    assert_eq!(b["balances"][0]["total"], "0.20");

    let m = &wallets[2];
    assert_eq!(m["provider"], "moonshot");
    assert_eq!(m["provider_label"], "Moonshot Kimi");
    assert_eq!(m["is_official"], true);
    assert_eq!(m["pricing_vendor"], "moonshot");
    assert_eq!(m["endpoint"], MOONSHOT_BALANCE_URL);
    assert_eq!(m["balances"][0]["currency"], "CNY");
    assert_eq!(m["balances"][0]["total"], "12.34");
    let s = &wallets[3];
    assert_eq!(s["provider"], "siliconflow");
    assert_eq!(s["provider_label"], "SiliconFlow");
    assert_eq!(s["is_official"], true);
    // 硅基流动已纳入内置价格表（扩展国产厂商价目）
    assert_eq!(s["pricing_vendor"], "siliconflow");
    assert_eq!(s["endpoint"], SILICONFLOW_BALANCE_URL);
    assert_eq!(s["balances"][0]["total"], "88.88");
    let o = &wallets[4];
    assert_eq!(o["provider"], "openrouter");
    assert_eq!(o["provider_label"], "OpenRouter");
    assert_eq!(o["is_official"], true);
    assert!(o["pricing_vendor"].is_null());
    assert_eq!(o["endpoint"], OPENROUTER_BALANCE_URL);
    assert_eq!(o["balances"][0]["currency"], "USD");
    assert_eq!(o["balances"][0]["total"], "38.25");

    // 钱包去重分组：DeepSeek 两个不同 Key 按厂商并为 1 个钱包，只计一次（取首个成功读数 0.10，不累加 0.20）
    let wallet_groups = v["wallet_groups"].as_array().unwrap();
    assert_eq!(wallet_groups.len(), 4);
    let ds_group = &wallet_groups[0];
    assert_eq!(ds_group["provider"], "deepseek");
    assert_eq!(ds_group["dedupe"], "vendor");
    assert_eq!(ds_group["merged_wallets"], 2);
    assert_eq!(ds_group["merged_interfaces"], 2);
    assert_eq!(ds_group["counted"], true);
    assert_eq!(
        ds_group["representative_key_fp"],
        json!(secret_fp_for_test(SECRET_A))
    );
    assert_eq!(ds_group["balances"][0]["total"], "0.10");
    assert_eq!(ds_group["key_fps"].as_array().unwrap().len(), 2);
    assert!(
        ds_group["merged_reason"]
            .as_str()
            .unwrap()
            .contains("不同 Key")
    );
    assert_eq!(wallet_groups[1]["provider"], "moonshot");
    assert_eq!(wallet_groups[1]["dedupe"], "key_fp");
    assert_eq!(wallet_groups[1]["merged_wallets"], 1);
    assert_eq!(wallet_groups[2]["provider"], "siliconflow");
    assert_eq!(wallet_groups[3]["provider"], "openrouter");

    // 接口级余额：逐接口一条，共用同一钱包的接口标记 shared
    let interfaces = v["interfaces"].as_array().unwrap();
    assert_eq!(interfaces.len(), 5);
    let iface_by_alias = |alias: &str| {
        interfaces
            .iter()
            .find(|row| row["alias"] == json!(alias))
            .unwrap_or_else(|| panic!("缺少接口 {alias}"))
    };
    assert_eq!(iface_by_alias("ds-a")["balances"][0]["total"], "0.10");
    assert_eq!(iface_by_alias("ds-b")["balances"][0]["total"], "0.20");
    assert_eq!(iface_by_alias("kimi-main")["balances"][0]["total"], "12.34");
    assert_eq!(
        iface_by_alias("silicon-main")["balances"][0]["total"],
        "88.88"
    );
    assert_eq!(iface_by_alias("ds-a")["wallet_group_id"], "wallet:deepseek");
    assert_eq!(iface_by_alias("ds-a")["shared_by"], 1);

    // 聚合：按去重钱包组累计，CNY = 0.10（DeepSeek 只计一次）+12.34+88.88 = 101.32
    let aggregates = v["aggregates"].as_array().unwrap();
    assert_eq!(aggregates.len(), 2);
    let cny = &aggregates[0];
    assert_eq!(cny["currency"], "CNY");
    assert_eq!(cny["total"], "101.32");
    assert_eq!(cny["complete"], true);
    assert_eq!(cny["failed"], 0);
    let accounts = cny["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 3);
    assert_eq!(accounts[0]["provider"], "deepseek");
    assert_eq!(accounts[0]["total"], "0.10");
    assert_eq!(accounts[0]["aliases"], json!(["ds-a", "ds-b"]));
    assert_eq!(accounts[0]["merged_wallets"], 2);
    assert_eq!(accounts[0]["merged_interfaces"], 2);
    assert_eq!(accounts[1]["provider"], "moonshot");
    assert_eq!(accounts[1]["total"], "12.34");
    assert_eq!(accounts[2]["provider"], "siliconflow");
    assert_eq!(accounts[2]["total"], "88.88");
    let usd = &aggregates[1];
    assert_eq!(usd["currency"], "USD");
    assert_eq!(usd["total"], "38.25");
    assert_eq!(usd["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(usd["accounts"][0]["provider"], "openrouter");

    // 顶层 total / total_cny / low 与去重计数
    assert_eq!(v["total"]["CNY"], "101.32");
    assert_eq!(v["total"]["USD"], "38.25");
    assert_eq!(v["total_cny_text"], "101.32");
    assert!((v["total_cny"].as_f64().unwrap() - 101.32).abs() < 1e-9);
    assert_eq!(v["low"], false);
    assert_eq!(v["has_cny_balance"], true);
    assert_eq!(v["low_threshold_cny"], 5.0);
    assert_eq!(v["deduped"]["interfaces"], 5);
    assert_eq!(v["deduped"]["wallets"], 5);
    assert_eq!(v["deduped"]["wallet_groups"], 4);
    assert_eq!(v["deduped"]["merged_wallets"], 1);
    assert_eq!(v["deduped"]["merged_keys"], 1);
    assert!(
        v["deduped"]["policy"]
            .as_str()
            .unwrap()
            .contains("按厂商聚合成 1 个钱包")
    );

    let text = v.to_string();
    assert!(!text.contains(SECRET_A));
    assert!(!text.contains(SECRET_B));
    let cache_text = fs::read_to_string(balance_cache_path(&fx.layout)).unwrap();
    assert!(!cache_text.contains(SECRET_A));
    assert!(!cache_text.contains(SECRET_B));
}

#[test]
fn balance_aggregate_marks_incomplete_when_any_wallet_failed() {
    let fx = Fx::new();
    let _ok = fx.add_iface(
        "ds-a",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let _nokey = fx.add_iface(
        "kimi-nokey",
        "custom",
        "openai-chat",
        "https://api.moonshot.cn/v1",
        &["moonshot-v1-8k"],
        None,
        None,
    );
    let mock = MockSeq::start(vec![(200, balance_ok_body("6.00"))]);
    let ep = format!("{}/user/balance", mock.base_url());
    let overrides = BalanceEndpoints {
        deepseek: Some(ep.as_str()),
        ..BalanceEndpoints::default()
    };
    let v = models_balance_at_with_endpoints(
        &fx.layout,
        &fx.secret_dir,
        r#"{"force":true}"#,
        &overrides,
        2000,
    )
    .unwrap();
    let wallets = v["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 2);
    assert_eq!(wallets[1]["status"], "no_key");
    assert_eq!(wallets[1]["is_official"], true);
    assert_eq!(wallets[1]["pricing_vendor"], "moonshot");
    let agg = v["aggregates"].as_array().unwrap();
    assert_eq!(agg.len(), 1);
    assert_eq!(agg[0]["currency"], "CNY");
    assert_eq!(agg[0]["total"], "6.00");
    assert_eq!(agg[0]["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(agg[0]["failed"], 1);
    assert_eq!(agg[0]["complete"], false);
}

#[test]
fn billing_pricing_table_is_consistent_with_json_and_official_hosts() {
    let table = crate::billing::PRICING_TABLE;
    assert!(table.len() >= 14);
    assert_eq!(crate::billing::PRICING_VERSION, "builtin-2026-12");
    let expected_hosts = [
        ("deepseek", "api.deepseek.com", true),
        ("openai", "api.openai.com", true),
        ("anthropic", "api.anthropic.com", true),
        ("google", "generativelanguage.googleapis.com", true),
        ("qwen", "dashscope.aliyuncs.com", true),
        ("zhipu", "open.bigmodel.cn", true),
        ("moonshot", "api.moonshot.cn", true),
        ("minimax", "api.minimax.chat", true),
        ("doubao", "ark.cn-beijing.volces.com", true),
        ("qianfan", "qianfan.baidubce.com", true),
        ("hunyuan", "hunyuan.tencentcloudapi.com", true),
        ("siliconflow", "api.siliconflow.cn", true),
        ("spark", "spark-api-open.xf-yun.com", true),
        ("yi", "api.lingyiwanwu.com", true),
        ("openrouter", "openrouter.ai", false),
    ];
    for (vendor, host, in_table) in expected_hosts {
        let url = format!("https://{host}/v1");
        assert!(crate::billing::is_official_base_url(&url), "{host}");
        let identified = crate::billing::identify_vendor_by_base_url(&url);
        if in_table {
            let entry = identified.unwrap_or_else(|| panic!("缺少厂商 {vendor}"));
            assert_eq!(entry.vendor, vendor);
            assert!(entry.official_hosts.contains(&host));
        } else {
            assert!(identified.is_none(), "{host} 仅用于余额查询");
        }
    }
    for vendor in [
        "deepseek",
        "qwen",
        "zhipu",
        "moonshot",
        "minimax",
        "siliconflow",
        "qianfan",
        "hunyuan",
        "doubao",
        "spark",
        "yi",
    ] {
        assert!(
            table.iter().any(|v| v.vendor == vendor),
            "缺少国产厂商 {vendor}"
        );
    }
    let json = crate::billing::pricing_json();
    let vendors = json.as_array().unwrap();
    assert_eq!(vendors.len(), table.len());
    let mut total_models = 0usize;
    for (idx, vendor) in table.iter().enumerate() {
        assert!(!vendor.vendor_label.trim().is_empty());
        assert!(!vendor.currency.is_empty());
        assert!(
            vendor.source_url.trim().starts_with("http"),
            "{} 缺少官方来源 URL",
            vendor.vendor
        );
        assert!(!vendor.updated.trim().is_empty(), "{}", vendor.vendor);
        assert!((2..=4).contains(&vendor.models.len()), "{}", vendor.vendor);
        assert!(!vendor.official_hosts.is_empty());
        let vj = &vendors[idx];
        assert_eq!(vj["vendor"], vendor.vendor);
        assert_eq!(vj["vendor_label"], vendor.vendor_label);
        assert_eq!(vj["currency"], vendor.currency);
        assert_eq!(vj["official_hosts"], json!(vendor.official_hosts));
        assert_eq!(vj["source_url"], vendor.source_url);
        assert_eq!(vj["updated"], vendor.updated);
        assert_eq!(vj["verified"], vendor.verified);
        assert_eq!(vj["origin"], "builtin");
        let model_json = vj["models"].as_array().unwrap();
        assert_eq!(model_json.len(), vendor.models.len());
        for (midx, model) in vendor.models.iter().enumerate() {
            total_models += 1;
            assert!(!model.model.trim().is_empty());
            assert!(!model.note.trim().is_empty());
            // 允许免费档（输入/输出同为 0 且注明免费）；其余必须有正价
            let free_tier =
                model.input_micros == 0 && model.output_micros == 0 && model.note.contains("免费");
            assert!(
                free_tier || model.input_micros > 0,
                "{}/{}",
                vendor.vendor,
                model.model
            );
            assert!(
                free_tier || model.output_micros > 0,
                "{}/{}",
                vendor.vendor,
                model.model
            );
            let matched = crate::billing::pricing_model(vendor.vendor, model.model)
                .unwrap_or_else(|| panic!("{}/{}", vendor.vendor, model.model));
            assert_eq!(matched.input_micros, model.input_micros);
            assert_eq!(matched.output_micros, model.output_micros);
            let mj = &model_json[midx];
            assert_eq!(mj["model"], model.model);
            assert_eq!(mj["currency"], vendor.currency);
            assert_eq!(mj["verified"], vendor.verified);
            assert_eq!(mj["origin"], "builtin");
            assert_eq!(mj["source_url"], vendor.source_url);
            assert_eq!(mj["updated"], vendor.updated);
            assert_eq!(
                mj["input_per_million"].as_f64(),
                Some(model.input_micros as f64 / 1_000_000.0)
            );
            assert_eq!(
                mj["output_per_million"].as_f64(),
                Some(model.output_micros as f64 / 1_000_000.0)
            );
            assert!(mj.get("cache_read_per_million").is_some());
            assert!(mj.get("cache_write_per_million").is_some());
            assert!(mj.get("reasoning_per_million").is_some());
            assert_eq!(mj["note"], model.note);
            let base = format!("https://{}/v1", vendor.official_hosts[0]);
            assert!(
                crate::billing::pricing_match(&base, model.model).is_some(),
                "{}/{}",
                vendor.vendor,
                model.model
            );
        }
    }
    assert!(total_models >= 16);
    // 扩展国产厂商价格抽查（人民币 / 百万 token 微单位）
    let spark_ultra = crate::billing::pricing_model("spark", "4.0Ultra").unwrap();
    assert_eq!(spark_ultra.input_micros, 800_000);
    assert_eq!(spark_ultra.output_micros, 800_000);
    let yi_lightning = crate::billing::pricing_model("yi", "yi-lightning").unwrap();
    assert_eq!(yi_lightning.input_micros, 990_000);
    assert_eq!(yi_lightning.output_micros, 990_000);
    let sf_v32 = crate::billing::pricing_model("siliconflow", "deepseek-ai/DeepSeek-V3.2").unwrap();
    assert_eq!(sf_v32.input_micros, 4_000_000);
    assert_eq!(sf_v32.output_micros, 6_000_000);
    assert_eq!(sf_v32.cache_read_micros, 400_000);
    assert!(
        crate::billing::pricing_lookup(
            &std::env::temp_dir().join("ccb-pricing-nonexistent-dir"),
            "spark",
            "4.0Ultra"
        )
        .is_some_and(|(_, _, currency, source)| currency == "CNY" && source == "builtin")
    );
    assert!(
        crate::billing::pricing_match("https://api.deepseek.com/v1", "no-such-model").is_none()
    );
    assert!(
        crate::billing::pricing_match("https://relay.example.com/v1", "deepseek-chat").is_none()
    );
    assert!(
        crate::billing::pricing_match("https://api.deepseek.com.evil.example/v1", "deepseek-chat")
            .is_none()
    );
    assert!(!crate::billing::is_official_base_url(
        "https://relay.example.com/v1"
    ));
}

#[test]
fn billing_overview_returns_catalog_official_interfaces_and_ledger_shape() {
    let fx = Fx::new();
    let id_ds = fx.add_iface(
        "ds-official",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-unknown"],
        Some(&["deepseek-chat", "deepseek-unknown"]),
        Some(SECRET_A),
    );
    let id_oai = fx.add_iface(
        "oai-official",
        "openai",
        "responses",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_B),
    );
    let id_relay = fx.add_iface(
        "relay-custom",
        "deepseek",
        "openai-chat",
        "https://relay.example.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let v = fx.op("billing-overview", &[]).unwrap();
    assert_eq!(v["ok"], true);
    assert!(v["now_ms"].as_u64().is_some());
    assert_eq!(v["pricing_version"], "builtin-2026-12");
    let pricing = v["pricing"].as_array().unwrap();
    assert!(pricing.len() >= 8);
    assert_eq!(pricing[0]["official_hosts"], json!(["api.deepseek.com"]));
    assert_eq!(v["official"]["total_interfaces"], 3);
    assert_eq!(v["official"]["official_interfaces"], 2);
    let interfaces = v["official"]["interfaces"].as_array().unwrap();
    assert_eq!(interfaces.len(), 3);
    let by_id = |id: &str| {
        interfaces
            .iter()
            .find(|i| i["id"] == json!(id))
            .unwrap_or_else(|| panic!("缺少接口 {id}"))
    };
    let ds = by_id(&id_ds);
    assert_eq!(ds["alias"], "ds-official");
    assert_eq!(ds["provider"], "deepseek");
    assert_eq!(ds["host"], "api.deepseek.com");
    assert_eq!(ds["is_official"], true);
    assert_eq!(ds["pricing_vendor"], "deepseek");
    assert_eq!(ds["matched_models"], json!(["deepseek-chat"]));
    let oai = by_id(&id_oai);
    assert_eq!(oai["host"], "api.openai.com");
    assert_eq!(oai["is_official"], true);
    assert_eq!(oai["pricing_vendor"], "openai");
    assert_eq!(oai["matched_models"], json!(["gpt-5.4"]));
    let relay = by_id(&id_relay);
    assert_eq!(relay["host"], "relay.example.com");
    assert_eq!(relay["is_official"], false);
    assert!(relay["pricing_vendor"].is_null());
    assert_eq!(relay["matched_models"], json!([]));

    let auto = &v["auto_billing"];
    assert_eq!(auto["observed_requests"], 0);
    assert_eq!(auto["prompt_tokens"], 0);
    assert_eq!(auto["completion_tokens"], 0);
    assert_eq!(auto["total_tokens"], 0);
    assert_eq!(auto["costs"], json!({"CNY": 0, "USD": 0}));
    assert_eq!(auto["unknown_requests"], 0);
    assert!(auto["last_ms"].is_null());
    assert_eq!(auto["entries"], json!([]));
    assert!(!v.to_string().contains(SECRET_A));
    assert!(!v.to_string().contains(SECRET_B));

    // 参数校验：空/对象均可，非法 JSON 或非对象报错
    assert!(fx.op("billing-overview", &["{}"]).is_ok());
    assert!(fx.op("billing-overview", &["[]"]).is_err());
    assert!(fx.op("billing-overview", &["{"]).is_err());
}

#[test]
fn auto_billing_records_check_draft_usage_only_for_official_matched_models() {
    let fx = Fx::new();
    let draft = |base: &str, model: &str, probe: bool| {
        json!({
            "base_url": base,
            "protocol": "openai-chat",
            "vendor": "deepseek",
            "api_key": SECRET_A,
            "alias": "ds-draft",
            "model": model,
            "probe": probe
        })
        .to_string()
    };
    let mock = MockSeq::start(vec![
        (404, "{}".to_string()),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong"}}],
                "usage": {"prompt_tokens": 1000, "completion_tokens": 500}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "choices": [{"message": {"tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "ccb_ping", "arguments": "{\"value\":\"ping\"}"}
                }]}}],
                "usage": {"prompt_tokens": 2000, "completion_tokens": 100}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong", "reasoning_content": "short thought"}}],
                "usage": {"prompt_tokens": 3000, "completion_tokens": 200}
            })
            .to_string(),
        ),
    ]);
    let body = draft(&mock.base_url(), "deepseek-chat", true);
    let v = models_check_draft_with(
        &fx.layout,
        &fx.secret_dir,
        &body,
        Some("https://api.deepseek.com/v1"),
    )
    .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["tools_ok"], true);
    assert_eq!(v["reasoning_effort"], "accepted");
    assert_eq!(mock.requests().len(), 4);

    let ledger_path = fx.layout.settings_dir().join("auto-billing.json");
    assert!(ledger_path.is_file());
    let raw = fs::read_to_string(&ledger_path).unwrap();
    assert!(!raw.contains(SECRET_A));
    assert!(!raw.contains("pong"));
    assert!(!raw.contains("short thought"));
    assert!(!raw.contains("ccb_ping"));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(doc["schema"], "ccb-auto-billing/1");
    assert_eq!(doc["observed_requests"], 3);
    assert_eq!(doc["prompt_tokens"], 6000);
    assert_eq!(doc["completion_tokens"], 800);
    assert_eq!(doc["total_tokens"], 6800);
    assert_eq!(doc["costs"]["CNY"], 18_400);
    assert_eq!(doc["costs"]["USD"], 0);
    assert_eq!(doc["unknown_requests"], 0);
    assert!(doc["last_ms"].as_u64().is_some());
    let entries = doc["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["interface_id"], "");
    assert_eq!(entries[0]["alias"], "ds-draft");
    assert_eq!(entries[0]["vendor"], "deepseek");
    assert_eq!(entries[0]["model"], "deepseek-chat");
    assert_eq!(entries[0]["prompt_tokens"], 3000);
    assert_eq!(entries[0]["completion_tokens"], 200);
    assert_eq!(entries[0]["cost_micros"], 7600);
    assert_eq!(entries[0]["currency"], "CNY");
    assert_eq!(entries[0]["matched"], true);
    assert_eq!(entries[1]["cost_micros"], 4800);
    assert_eq!(entries[2]["cost_micros"], 6000);

    // 非官方中转：即使拿到 usage 也不入账，不伪造费用
    let mock2 = MockSeq::start(vec![
        (404, "{}".to_string()),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong"}}],
                "usage": {"prompt_tokens": 1000, "completion_tokens": 500}
            })
            .to_string(),
        ),
    ]);
    let v2 = models_check_draft_with(
        &fx.layout,
        &fx.secret_dir,
        &draft(&mock2.base_url(), "deepseek-chat", false),
        None,
    )
    .unwrap();
    assert_eq!(v2["ok"], true);
    assert_eq!(mock2.requests().len(), 2);
    let doc2: Value = serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(doc2["observed_requests"], 3);
    assert_eq!(doc2["costs"]["CNY"], 18_400);

    // 官方 host 但模型未知：计入 unknown_requests，cost_micros=0，不伪造费用
    let mock3 = MockSeq::start(vec![
        (404, "{}".to_string()),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong"}}],
                "usage": {"prompt_tokens": 1000, "completion_tokens": 500}
            })
            .to_string(),
        ),
    ]);
    let v3 = models_check_draft_with(
        &fx.layout,
        &fx.secret_dir,
        &draft(&mock3.base_url(), "deepseek-unknown-xyz", false),
        Some("https://api.deepseek.com/v1"),
    )
    .unwrap();
    assert_eq!(v3["ok"], true);
    let doc3: Value = serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(doc3["observed_requests"], 4);
    assert_eq!(doc3["unknown_requests"], 1);
    assert_eq!(doc3["prompt_tokens"], 7000);
    assert_eq!(doc3["completion_tokens"], 1300);
    assert_eq!(doc3["total_tokens"], 8300);
    assert_eq!(doc3["costs"]["CNY"], 18_400);
    let entries3 = doc3["entries"].as_array().unwrap();
    assert_eq!(entries3.len(), 4);
    assert_eq!(entries3[0]["model"], "deepseek-unknown-xyz");
    assert_eq!(entries3[0]["matched"], false);
    assert_eq!(entries3[0]["cost_micros"], 0);
    assert_eq!(entries3[0]["currency"], "CNY");

    // 只有 total_tokens、没有输入/输出拆分：不猜测、不记 0 元请求
    let mock4 = MockSeq::start(vec![
        (404, "{}".to_string()),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong"}}],
                "usage": {"total_tokens": 42}
            })
            .to_string(),
        ),
    ]);
    let v4 = models_check_draft_with(
        &fx.layout,
        &fx.secret_dir,
        &draft(&mock4.base_url(), "deepseek-chat", false),
        Some("https://api.deepseek.com/v1"),
    )
    .unwrap();
    assert_eq!(v4["ok"], true);
    let doc4: Value = serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(doc4["observed_requests"], 4);
    assert_eq!(doc4["unknown_requests"], 1);

    // billing-overview 读回同一台账
    let overview = fx.op("billing-overview", &["{}"]).unwrap();
    assert_eq!(overview["auto_billing"]["observed_requests"], 4);
    assert_eq!(overview["auto_billing"]["unknown_requests"], 1);
    assert_eq!(overview["auto_billing"]["costs"]["CNY"], 18_400);
    assert_eq!(
        overview["auto_billing"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn auto_billing_probe_batch_records_usage_and_ledger_caps_entries() {
    let fx = Fx::new();
    let mock = MockSeq::start(vec![
        (
            200,
            json!({
                "choices": [{"message": {"tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "ccb_ping", "arguments": "{}"}
                }]}}],
                "usage": {"prompt_tokens": 500, "completion_tokens": 100}
            })
            .to_string(),
        ),
        (
            200,
            json!({
                "choices": [{"message": {"content": "pong", "reasoning_content": "t"}}],
                "usage": {"prompt_tokens": 300, "completion_tokens": 50}
            })
            .to_string(),
        ),
    ]);
    let id = fx.add_iface(
        "probe-bill",
        "deepseek",
        "openai-chat",
        &mock.base_url(),
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let v = models_probe_batch_core_with(
        &fx.layout,
        &fx.secret_dir,
        true,
        5000,
        Some("https://api.deepseek.com/v1"),
    )
    .unwrap();
    assert_eq!(v["succeeded"], 1);
    assert_eq!(v["failed"], 0);
    let ledger_path = fx.layout.settings_dir().join("auto-billing.json");
    let raw = fs::read_to_string(&ledger_path).unwrap();
    assert!(!raw.contains(SECRET_A));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(doc["observed_requests"], 2);
    assert_eq!(doc["prompt_tokens"], 800);
    assert_eq!(doc["completion_tokens"], 150);
    assert_eq!(doc["total_tokens"], 950);
    assert_eq!(doc["costs"]["CNY"], 2800);
    assert_eq!(doc["unknown_requests"], 0);
    assert_eq!(doc["entries"].as_array().unwrap().len(), 2);
    assert_eq!(doc["entries"][0]["interface_id"], json!(id));
    assert_eq!(doc["entries"][0]["alias"], "probe-bill");
    assert_eq!(doc["entries"][0]["model"], "deepseek-chat");
    assert_eq!(doc["entries"][0]["cost_micros"], 1000);
    assert_eq!(doc["entries"][1]["cost_micros"], 1800);

    // 连续入账：累计精确、entries 只保留最近 20 条
    for _ in 0..22 {
        let entry = crate::billing::record_usage(
            &fx.layout,
            "https://api.deepseek.com/v1",
            "iface-x",
            "alias-x",
            "deepseek-chat",
            &json!({"prompt_tokens": 1000, "completion_tokens": 0}),
        )
        .unwrap();
        assert!(entry.is_some());
    }
    let doc2: Value = serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(doc2["observed_requests"], 24);
    assert_eq!(doc2["prompt_tokens"], 22_800);
    assert_eq!(doc2["completion_tokens"], 150);
    assert_eq!(doc2["total_tokens"], 22_950);
    assert_eq!(doc2["costs"]["CNY"], 46_800);
    let entries = doc2["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 20);
    assert_eq!(entries[0]["alias"], "alias-x");
    assert_eq!(entries[0]["cost_micros"], 2000);

    // 非官方地址直接忽略，不写盘
    let ignored = crate::billing::record_usage(
        &fx.layout,
        "https://relay.example.com/v1",
        "iface-y",
        "alias-y",
        "deepseek-chat",
        &json!({"prompt_tokens": 1000, "completion_tokens": 0}),
    )
    .unwrap();
    assert!(ignored.is_none());
    let doc3: Value = serde_json::from_str(&fs::read_to_string(&ledger_path).unwrap()).unwrap();
    assert_eq!(doc3["observed_requests"], 24);
    assert_eq!(doc3["costs"]["CNY"], 46_800);
    assert!(!fs::read_to_string(&ledger_path).unwrap().contains(SECRET_A));
}

// ---------------------------------------------------------------------------
// V-P1-17 模型中心配置变更自动同步（swarm/btfly/.env/ccb_models.json）与真实同步状态
// ---------------------------------------------------------------------------

fn three_end_binding_patch(id: &str, model: &str) -> Value {
    json!({
        "apply": true,
        "console": {
            "agent": {"interface": id, "model": model, "reasoning": "off"}
        },
        "swarm": {
            "models": [{"backend": "api", "interface": id, "model": model, "reasoning": "medium"}]
        },
        "btfly": {
            "profiles": [{"name": "main", "interface": id, "model": model, "supports_images": false, "default": true}]
        }
    })
}

fn ccb_models_path(fx: &Fx) -> PathBuf {
    fx.layout
        .install_root()
        .join("01-Swarm")
        .join("extension")
        .join("ccb_models.json")
}

#[test]
fn interface_save_and_secret_change_auto_sync_all_three_ends_truthfully() {
    let fx = Fx::new();
    let id = fx.add_iface(
        "ds",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let out = fx
        .op(
            "models-binding-set",
            &[&three_end_binding_patch(&id, "deepseek-chat").to_string()],
        )
        .unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["sync"]["state"], "synced");
    assert_eq!(out["sync"]["synced"], true);
    assert_eq!(out["sync"]["apps"]["console"]["applied"], true);
    assert_eq!(out["sync"]["apps"]["swarm"]["applied"], true);
    assert_eq!(out["sync"]["apps"]["btfly"]["applied"], true);
    assert_eq!(out["results"]["swarm"]["applied"], true);
    assert_eq!(out["results"]["btfly"]["applied"], true);
    assert!(!out.to_string().contains(SECRET_A));

    let ccb_path = ccb_models_path(&fx);
    let ccb: Value = serde_json::from_str(&fs::read_to_string(&ccb_path).unwrap()).unwrap();
    assert_eq!(ccb["profiles"][0]["model"], "deepseek-chat");
    assert_eq!(
        ccb["profiles"][0]["base_url"],
        "https://api.deepseek.com/v1"
    );
    let swarm_before = fx.read_env("swarm");
    assert!(swarm_before.contains("CCB_MODELS_FILE=ccb_models.json"));
    assert!(swarm_before.contains(SECRET_A));
    let btfly_before = EnvDoc::parse(&fx.read_env("btfly"));
    assert_eq!(btfly_before.get("CTF_MODELS").as_deref(), Some("main"));
    assert_eq!(
        btfly_before.get("CTF_MODEL_MAIN_BASE_URL").as_deref(),
        Some("https://api.deepseek.com/v1")
    );
    assert_eq!(
        btfly_before.get("CTF_MODEL_MAIN_API_KEY").as_deref(),
        Some(SECRET_A)
    );

    // 保存接口（最新配置改为 v2）后自动同步三端，无需手动点“应用分配”
    let mut iface = fx.stored()["interfaces"][0].clone();
    iface["base_url"] = json!("https://api.deepseek.com/v2");
    let saved = fx
        .op("models-save-interface", &[&iface.to_string()])
        .unwrap();
    assert_eq!(saved["ok"], true);
    assert_eq!(
        saved["interface"]["base_url"],
        "https://api.deepseek.com/v2"
    );
    assert_eq!(saved["sync"]["attempted"], true);
    assert_eq!(saved["sync"]["ok"], true);
    assert_eq!(saved["sync"]["state"], "synced");
    assert_eq!(saved["sync"]["synced"], true);
    assert!(!saved.to_string().contains(SECRET_A));
    let ccb_text = fs::read_to_string(&ccb_path).unwrap();
    assert!(!ccb_text.contains(SECRET_A));
    let ccb2: Value = serde_json::from_str(&ccb_text).unwrap();
    assert_eq!(
        ccb2["profiles"][0]["base_url"],
        "https://api.deepseek.com/v2"
    );
    let swarm_text = fx.read_env("swarm");
    assert!(swarm_text.contains(SECRET_A));
    assert!(swarm_text.contains("CCB_MODELS_FILE=ccb_models.json"));
    let btfly_after = EnvDoc::parse(&fx.read_env("btfly"));
    assert_eq!(
        btfly_after.get("CTF_MODEL_MAIN_BASE_URL").as_deref(),
        Some("https://api.deepseek.com/v2")
    );
    assert_eq!(
        btfly_after.get("CTF_MODEL_MAIN_API_KEY").as_deref(),
        Some(SECRET_A)
    );

    // 清除密钥：自动同步会移除环境里的密钥，且如实返回 synced=false，不假装成功
    let cleared = fx.op("models-clear-secret", &[&id]).unwrap();
    assert_eq!(cleared["ok"], true);
    assert_eq!(cleared["has_secret"], false);
    assert_eq!(cleared["sync"]["attempted"], true);
    assert_eq!(cleared["sync"]["ok"], true);
    assert_eq!(cleared["sync"]["synced"], false);
    assert_ne!(cleared["sync"]["state"], "synced");
    assert!(cleared["sync"]["apps"]["swarm"]["applied"] == false);
    assert!(cleared["sync"]["apps"]["btfly"]["applied"] == false);
    let swarm_cleared = EnvDoc::parse(&fx.read_env("swarm"));
    assert!(swarm_cleared.get("CCB_MODEL_KEY_M1").is_none());
    assert!(!fx.read_env("swarm").contains(SECRET_A));
    let btfly_cleared = EnvDoc::parse(&fx.read_env("btfly"));
    assert!(btfly_cleared.get("CTF_MODEL_MAIN_API_KEY").is_none());
    assert!(!fx.read_env("btfly").contains(SECRET_A));

    // 重新写入新密钥：自动同步恢复，三端环境变量随最新密钥更新
    let set = fx.op("models-set-secret", &[&id, SECRET_B]).unwrap();
    assert_eq!(set["ok"], true);
    assert_eq!(set["sync"]["attempted"], true);
    assert_eq!(set["sync"]["synced"], true);
    assert_eq!(set["sync"]["state"], "synced");
    assert!(!set.to_string().contains(SECRET_B));
    let swarm_new = EnvDoc::parse(&fx.read_env("swarm"));
    assert_eq!(swarm_new.get("CCB_MODEL_KEY_M1").as_deref(), Some(SECRET_B));
    assert_eq!(
        EnvDoc::parse(&fx.read_env("btfly"))
            .get("CTF_MODEL_MAIN_API_KEY")
            .as_deref(),
        Some(SECRET_B)
    );
    assert!(!fs::read_to_string(&ccb_path).unwrap().contains(SECRET_B));

    // binding-apply 幂等：重复调用不改变环境内容且仍回报 synced
    let env_once = fx.read_env("swarm");
    let btfly_once = fx.read_env("btfly");
    let apply1 = fx.op("models-binding-apply", &[]).unwrap();
    let apply2 = fx.op("models-binding-apply", &["{}"]).unwrap();
    assert_eq!(apply1["ok"], true);
    assert_eq!(apply2["ok"], true);
    assert_eq!(apply1["sync"]["synced"], true);
    assert_eq!(apply2["sync"]["synced"], true);
    assert_eq!(fx.read_env("swarm"), env_once);
    assert_eq!(fx.read_env("btfly"), btfly_once);
}

#[test]
fn legacy_models_apply_reports_real_sync_state_and_console_sync() {
    let fx = Fx::new();
    let id = fx.add_iface(
        "ds",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat", "deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let setup = fx
        .op(
            "models-binding-set",
            &[&three_end_binding_patch(&id, "deepseek-chat").to_string()],
        )
        .unwrap();
    assert_eq!(setup["sync"]["synced"], true);

    // 与分配一致：旧版单端保存后仍报告 synced，且识别环境依赖 ccb_models.json
    let same = fx
        .op("models-apply", &["swarm", &id, "deepseek-chat"])
        .unwrap();
    assert_eq!(same["ok"], true);
    assert_eq!(same["sync"]["app"], "swarm");
    assert_eq!(same["sync"]["env_written"], true);
    assert_eq!(same["sync"]["assignments_reflected"], true);
    assert_eq!(same["sync"]["bindings_applied"], true);
    assert_eq!(same["sync"]["requires_ccb_models"], true);
    assert_eq!(same["sync"]["synced"], true);
    assert!(same["sync"]["env_path"].is_string());
    assert!(!same.to_string().contains(SECRET_A));

    // 换模型导致与已保存的「应用分配」不一致：env 已写但 synced=false 并给出警告
    let mismatch = fx
        .op("models-apply", &["swarm", &id, "deepseek-reasoner"])
        .unwrap();
    assert_eq!(mismatch["ok"], true);
    assert_eq!(mismatch["sync"]["env_written"], true);
    assert_eq!(mismatch["sync"]["assignments_reflected"], false);
    assert_eq!(mismatch["sync"]["synced"], false);
    let warnings = mismatch["sync"]["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|s| s.contains("应用分配"))),
        "{warnings:?}"
    );

    // 中控台：不写 .env，同步状态来自是否反映到应用分配
    let console_same = fx
        .op("models-apply", &["console", &id, "deepseek-chat"])
        .unwrap();
    assert_eq!(console_same["ok"], true);
    assert_eq!(console_same["sync"]["app"], "console");
    assert_eq!(console_same["sync"]["env_written"], false);
    assert_eq!(console_same["sync"]["assignments_reflected"], true);
    assert_eq!(console_same["sync"]["synced"], true);
    let console_mismatch = fx
        .op("models-apply", &["console", &id, "deepseek-reasoner"])
        .unwrap();
    assert_eq!(console_mismatch["sync"]["assignments_reflected"], false);
    assert_eq!(console_mismatch["sync"]["synced"], false);
    assert!(
        console_mismatch["sync"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().is_some_and(|s| s.contains("应用分配")))
    );
}

#[test]
fn console_ai_records_usage_only_when_official_host() {
    let mock = MockSeq::start(vec![(
        200,
        json!({
            "choices": [{"message": {"content": "建议 X"}}],
            "usage": {"prompt_tokens": 1000, "completion_tokens": 200}
        })
        .to_string(),
    )]);
    let (fx, id) = console_binding_fx(&mock.base_url(), "openai-chat", "deepseek");
    let payload = json!({"role": "agent", "context": {}}).to_string();
    let v = console_ai_at_with_billing_base(
        &fx.layout,
        &fx.secret_dir,
        &payload,
        Some("https://api.deepseek.com/v1"),
    )
    .unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["text"], "建议 X");
    assert_eq!(v["model"], "deepseek-chat");
    let ledger_path = fx.layout.settings_dir().join("auto-billing.json");
    let raw = fs::read_to_string(&ledger_path).unwrap();
    assert!(!raw.contains(SECRET_A));
    assert!(!raw.contains("建议 X"));
    let doc: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(doc["observed_requests"], 1);
    assert_eq!(doc["prompt_tokens"], 1000);
    assert_eq!(doc["completion_tokens"], 200);
    assert_eq!(doc["total_tokens"], 1200);
    assert_eq!(doc["costs"]["CNY"], 3600);
    assert_eq!(doc["entries"][0]["interface_id"], json!(id));
    assert_eq!(doc["entries"][0]["alias"], "console-x");
    assert_eq!(doc["entries"][0]["vendor"], "deepseek");
    assert_eq!(doc["entries"][0]["model"], "deepseek-chat");
    assert_eq!(doc["entries"][0]["cost_micros"], 3600);
    assert_eq!(doc["entries"][0]["matched"], true);

    // 非官方中转：console-ai 仍正常返回，但不计入自动计费台账
    let mock2 = MockSeq::start(vec![(
        200,
        json!({
            "choices": [{"message": {"content": "建议 Y"}}],
            "usage": {"prompt_tokens": 1000, "completion_tokens": 200}
        })
        .to_string(),
    )]);
    let (fx2, _) = console_binding_fx(&mock2.base_url(), "openai-chat", "deepseek");
    let v2 = fx2
        .op(
            "console-ai",
            &[&json!({"role": "agent", "context": {}}).to_string()],
        )
        .unwrap();
    assert_eq!(v2["ok"], true);
    assert_eq!(v2["text"], "建议 Y");
    assert!(!fx2.layout.settings_dir().join("auto-billing.json").exists());
    let overview = crate::billing::auto_billing_overview(&fx2.layout);
    assert_eq!(overview["observed_requests"], 0);
    assert_eq!(overview["costs"]["CNY"], 0);
}

// ---------------------------------------------------------------------------
// 钱包去重 / 接口级余额 / 在线价目解析与缓存刷新
// ---------------------------------------------------------------------------

const DEEPSEEK_PRICING_HTML: &str = r#"<html><body>
<table><tr><td>忽略的表格</td></tr></table>
<table style="text-align:center"><tr><td colspan="3" style="text-align:center">模型</td><td>deepseek-flash<sup>(1)</sup></td><td>deepseek-v4-pro</td></tr><tr><td colspan="3">模型版本</td><td>DeepSeek-V4.1-Flash-1214</td><td>DeepSeek-V4-Pro-0813</td></tr><tr><td rowspan="6">价格<sup>(2)</sup></td><td rowspan="2">百万tokens输入<br>（缓存命中）</td><td>空闲时段</td><td>0.02元</td><td>0.15元</td></tr><tr><td>高峰时段</td><td>0.04元</td><td>0.30元</td></tr><tr><td rowspan="2">百万tokens输入<br>（缓存未命中）</td><td>空闲时段</td><td>1元</td><td>4.5元</td></tr><tr><td>高峰时段</td><td>2元</td><td>9.0元</td></tr><tr><td rowspan="2">百万tokens输出</td><td>空闲时段</td><td>4元</td><td>13.5元</td></tr><tr><td>高峰时段</td><td>8元</td><td>27.0元</td></tr><tr><td colspan="3">并发限制</td><td>2500</td><td>500</td></tr></table>
</body></html>"#;

const OPENROUTER_MODELS_JSON: &str = r#"{
  "data": [
    {"id":"deepseek/deepseek-chat","pricing":{"prompt":"0.00000025","completion":"0.00000095","input_cache_read":"0.00000013"}},
    {"id":"qwen/qwen-max","pricing":{"prompt":"0.0000012","completion":"0.000006"}},
    {"id":"z-ai/glm-4.6","pricing":{"prompt":"0.0000004","completion":"0.0000016","input_cache_write":"0.0000005"}},
    {"id":"~deepseek/ignored","pricing":{"prompt":"0.00000001","completion":"0.00000001"}},
    {"id":"unknown/x","pricing":{"prompt":"0.00000001","completion":"0.00000001"}},
    {"id":"moonshotai/kimi-k2","pricing":{"prompt":"bad","completion":"0.000001"}}
  ]
}"#;

#[test]
fn balance_same_vendor_three_interfaces_dedupe_low_threshold_and_unknown_totals() {
    let fx = Fx::new();
    let id1 = fx.add_iface(
        "ds-1",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_A),
    );
    let id2 = fx.add_iface(
        "ds-2",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-reasoner"],
        None,
        Some(SECRET_A),
    );
    let id3 = fx.add_iface(
        "ds-3",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        Some(SECRET_B),
    );
    let id4 = fx.add_iface(
        "kimi-1",
        "custom",
        "openai-chat",
        "https://api.moonshot.cn/v1",
        &["moonshot-v1-8k"],
        None,
        Some(SECRET_B),
    );
    let _ = (id1, id2, id3, id4);
    let ds_mock = MockSeq::start(vec![
        (200, balance_ok_body("10.00")), // Key A：ds-1 与 ds-2 共用
        (200, balance_ok_body("10.00")), // Key B：ds-3（同厂商另一凭证，同一钱包只计一次）
    ]);
    let moon_mock = MockSeq::start(vec![(
        200,
        json!({"code": 0, "data": {"available_balance": "2.50"}}).to_string(),
    )]);
    let ds_ep = format!("{}/user/balance", ds_mock.base_url());
    let moon_ep = format!("{}/v1/users/me/balance", moon_mock.base_url());
    let overrides = BalanceEndpoints {
        deepseek: Some(ds_ep.as_str()),
        moonshot: Some(moon_ep.as_str()),
        ..BalanceEndpoints::default()
    };
    let v = models_balance_at_with_endpoints(
        &fx.layout,
        &fx.secret_dir,
        r#"{"force":true}"#,
        &overrides,
        2000,
    )
    .unwrap();
    assert_eq!(ds_mock.requests().len(), 2);
    assert_eq!(moon_mock.requests().len(), 1);

    // 钱包仍是凭证级（同 Key 的 ds-1/ds-2 合并为一个钱包，ds-3 另一个钱包）
    let wallets = v["wallets"].as_array().unwrap();
    assert_eq!(wallets.len(), 3);
    assert_eq!(wallets[0]["aliases"], json!(["ds-1", "ds-2"]));
    assert_eq!(wallets[0]["interface_count"], 2);
    assert_eq!(wallets[1]["aliases"], json!(["ds-3"]));
    assert_eq!(wallets[2]["provider"], "moonshot");

    // 接口级余额：4 个接口各自列示（ds-1/ds-2 共用同一钱包标记 shared）
    let interfaces = v["interfaces"].as_array().unwrap();
    assert_eq!(interfaces.len(), 4);
    let by_alias = |alias: &str| {
        interfaces
            .iter()
            .find(|row| row["alias"] == json!(alias))
            .unwrap_or_else(|| panic!("缺少接口 {alias}"))
    };
    assert_eq!(by_alias("ds-1")["shared_by"], 2);
    assert_eq!(by_alias("ds-1")["shared"], true);
    assert_eq!(by_alias("ds-2")["shared_by"], 2);
    assert_eq!(by_alias("ds-3")["shared_by"], 1);
    assert_eq!(by_alias("ds-1")["wallet_group_id"], "wallet:deepseek");
    assert_eq!(by_alias("ds-1")["balances"][0]["total"], "10.00");
    assert_eq!(by_alias("ds-3")["balances"][0]["total"], "10.00");
    assert_eq!(by_alias("kimi-1")["balances"][0]["total"], "2.50");
    assert_eq!(by_alias("kimi-1")["provider"], "moonshot");

    // 同厂商 3 个接口（同 Key/不同 Key）只计一次 DeepSeek 10.00，再加 Moonshot 2.50 = 12.50
    let groups = v["wallet_groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["provider"], "deepseek");
    assert_eq!(groups[0]["dedupe"], "vendor");
    assert_eq!(groups[0]["merged_wallets"], 2);
    assert_eq!(groups[0]["merged_interfaces"], 3);
    assert_eq!(groups[0]["counted"], true);
    assert_eq!(groups[0]["balances"][0]["total"], "10.00");
    assert_eq!(groups[1]["provider"], "moonshot");
    assert_eq!(groups[1]["dedupe"], "key_fp");
    assert_eq!(groups[1]["merged_wallets"], 1);
    assert_eq!(groups[1]["merged_interfaces"], 1);
    assert_eq!(v["deduped"]["interfaces"], 4);
    assert_eq!(v["deduped"]["wallets"], 3);
    assert_eq!(v["deduped"]["wallet_groups"], 2);
    assert_eq!(v["deduped"]["merged_wallets"], 1);
    assert_eq!(v["deduped"]["merged_keys"], 1);
    assert_eq!(v["deduped"]["notes"].as_array().unwrap().len(), 1);
    assert!(
        v["deduped"]["notes"][0]
            .as_str()
            .unwrap()
            .contains("deepseek")
            || v["deduped"]["notes"][0]
                .as_str()
                .unwrap()
                .contains("DeepSeek")
    );

    // 顶层 total / total_cny / low（去重后可加总：10.00 + 2.50）
    assert_eq!(v["total"]["CNY"], "12.50");
    assert_eq!(v["total"]["USD"], Value::Null);
    assert!((v["total_cny"].as_f64().unwrap() - 12.5).abs() < 1e-9);
    assert_eq!(v["total_cny_text"], "12.50");
    assert_eq!(v["has_cny_balance"], true);
    assert_eq!(v["low"], false);
    let aggregates = v["aggregates"].as_array().unwrap();
    assert_eq!(aggregates.len(), 1);
    assert_eq!(aggregates[0]["total"], "12.50");
    assert_eq!(aggregates[0]["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(aggregates[0]["deduped"], true);

    // 低余额阈值：< 5 元 low=true 且 total_cny 可数值化；= 5.00 不标低
    for (total, expected_low) in [("3.50", true), ("4.99", true), ("5.00", false)] {
        let fx_low = Fx::new();
        fx_low.add_iface(
            "ds-low",
            "deepseek",
            "openai-chat",
            "https://api.deepseek.com/v1",
            &["deepseek-chat"],
            None,
            Some(SECRET_A),
        );
        let mock = MockSeq::start(vec![(200, balance_ok_body(total))]);
        let ep = format!("{}/user/balance", mock.base_url());
        let low_v = models_balance_at_with(
            &fx_low.layout,
            &fx_low.secret_dir,
            "{}",
            Some(ep.as_str()),
            2000,
        )
        .unwrap();
        assert_eq!(low_v["low"], expected_low, "total={total}");
        assert_eq!(
            low_v["total_cny"],
            json!(total.parse::<f64>().unwrap()),
            "total={total}"
        );
        assert_eq!(low_v["wallet_groups"][0]["dedupe"], "key_fp");
        assert_eq!(low_v["wallet_groups"][0]["merged_interfaces"], 1);
        assert_eq!(low_v["interfaces"].as_array().unwrap().len(), 1);
        assert_eq!(low_v["low_threshold_cny"], 5.0);
    }

    // 全部失败/未知：total_cny 省略为 null（不把未知余额当 0 假装完整），low=false
    let fx_unknown = Fx::new();
    fx_unknown.add_iface(
        "openai-main",
        "openai",
        "openai-chat",
        "https://api.openai.com/v1",
        &["gpt-5.4"],
        None,
        Some(SECRET_A),
    );
    fx_unknown.add_iface(
        "ds-nokey",
        "deepseek",
        "openai-chat",
        "https://api.deepseek.com/v1",
        &["deepseek-chat"],
        None,
        None,
    );
    let unknown = fx_unknown.op("models-balance", &["{}"]).unwrap();
    assert_eq!(unknown["ok"], true);
    assert!(unknown["total_cny"].is_null());
    assert!(unknown["total_cny_text"].is_null());
    assert_eq!(unknown["has_cny_balance"], false);
    assert_eq!(unknown["low"], false);
    assert_eq!(unknown["total"], json!({}));
    assert!(unknown["aggregates"].as_array().unwrap().is_empty());
    let unknown_groups = unknown["wallet_groups"].as_array().unwrap();
    assert_eq!(unknown_groups.len(), 2);
    assert_eq!(unknown_groups[0]["counted"], false);
    assert_eq!(unknown_groups[0]["merged_wallets"], 1);
    assert_eq!(unknown["interfaces"].as_array().unwrap().len(), 2);
    assert_eq!(unknown["deduped"]["interfaces"], 2);
    assert_eq!(unknown["deduped"]["wallets"], 2);
}

#[test]
fn pricing_online_parsers_accept_public_formats_and_reject_malformed() {
    // OpenRouter 公开模型价目 JSON（USD/每 token → USD/百万 token 微单位）
    let quotes =
        crate::billing::parse_openrouter_models(OPENROUTER_MODELS_JSON.as_bytes(), "2026-12-27")
            .unwrap();
    assert_eq!(quotes.len(), 3);
    let ds = quotes.iter().find(|q| q.vendor == "deepseek").unwrap();
    assert_eq!(ds.model, "deepseek-chat");
    assert_eq!(ds.currency, "USD");
    assert_eq!(ds.input_micros, 250_000);
    assert_eq!(ds.output_micros, 950_000);
    assert_eq!(ds.cache_read_micros, 130_000);
    assert!(ds.note.contains("OpenRouter"));
    let qwen = quotes.iter().find(|q| q.vendor == "qwen").unwrap();
    assert_eq!(qwen.model, "qwen-max");
    assert_eq!(qwen.input_micros, 1_200_000);
    assert_eq!(qwen.output_micros, 6_000_000);
    let zhipu = quotes.iter().find(|q| q.vendor == "zhipu").unwrap();
    assert_eq!(zhipu.model, "glm-4.6");
    assert_eq!(zhipu.input_micros, 400_000);
    assert_eq!(zhipu.output_micros, 1_600_000);
    assert_eq!(zhipu.cache_write_micros, 500_000);
    // `~` 影子条目、未知厂商、非法价格均被跳过
    assert!(!quotes.iter().any(|q| q.model.contains("ignored")));
    assert!(!quotes.iter().any(|q| q.model == "x"));
    assert!(!quotes.iter().any(|q| q.model == "kimi-k2"));
    for bad in [
        b"not json".as_slice(),
        br#"{"data":[]}"#.as_slice(),
        br#"{"data":[{"id":"deepseek/x"}]}"#.as_slice(),
        br#"{"data":[{"id":"unknown/only","pricing":{"prompt":"0.000001","completion":"0.000001"}}]}"#
            .as_slice(),
        br#"{"data":[{"id":"deepseek/x","pricing":{"prompt":"-1","completion":"0.000001"}}]}"#
            .as_slice(),
    ] {
        assert!(
            crate::billing::parse_openrouter_models(bad, "2026-12-27").is_err(),
            "应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }

    // DeepSeek 官方价目页 HTML：取高峰时段价，注明空闲时段价与缓存命中价
    let ds_quotes =
        crate::billing::parse_deepseek_pricing_html(DEEPSEEK_PRICING_HTML.as_bytes(), "2026-12-27")
            .unwrap();
    assert_eq!(ds_quotes.len(), 2);
    let flash = &ds_quotes[0];
    assert_eq!(flash.vendor, "deepseek");
    assert_eq!(flash.model, "deepseek-flash");
    assert_eq!(flash.currency, "CNY");
    assert_eq!(flash.input_micros, 2_000_000);
    assert_eq!(flash.output_micros, 8_000_000);
    assert_eq!(flash.cache_read_micros, 40_000);
    assert!(flash.note.contains("高峰时段"), "{}", flash.note);
    assert!(
        flash.note.contains("空闲时段 输入 1.00 元 / 输出 4.00 元"),
        "{}",
        flash.note
    );
    assert!(
        flash.note.contains("缓存命中 0.04 元/百万 tokens"),
        "{}",
        flash.note
    );
    let pro = &ds_quotes[1];
    assert_eq!(pro.model, "deepseek-v4-pro");
    assert_eq!(pro.input_micros, 9_000_000);
    assert_eq!(pro.output_micros, 27_000_000);
    assert_eq!(pro.cache_read_micros, 300_000);
    for bad in [
        b"not html".as_slice(),
        b"<table><tr><td>no price</td></tr></table>".as_slice(),
        "<table><tr><td>百万tokens输入</td></tr><tr><td>百万tokens输出</td></tr></table>".as_bytes(),
        "<table><tr><td>模型</td><td>m</td></tr><tr><td>百万tokens输入</td><td>abc</td></tr><tr><td>百万tokens输出</td><td>abc</td></tr></table>".as_bytes(),
    ] {
        assert!(
            crate::billing::parse_deepseek_pricing_html(bad, "2026-12-27").is_err(),
            "应拒绝：{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn pricing_online_refresh_caches_ttl_preserves_old_snapshot_and_merges_effective_json() {
    let fx = Fx::new();
    let ds_mock = MockSeq::start(vec![(200, DEEPSEEK_PRICING_HTML.to_string())]);
    let or_mock = MockSeq::start(vec![(200, OPENROUTER_MODELS_JSON.to_string())]);
    let ds_url: &'static str =
        Box::leak(format!("{}/pricing", ds_mock.base_url()).into_boxed_str());
    let or_url: &'static str =
        Box::leak(format!("{}/api/v1/models", or_mock.base_url()).into_boxed_str());
    let sources = [
        crate::billing::PricingSource {
            id: "test_deepseek",
            label: "测试 DeepSeek 官方页",
            url: ds_url,
            kind: crate::billing::PricingSourceKind::DeepSeekPricingHtml,
            official: true,
        },
        crate::billing::PricingSource {
            id: "test_openrouter",
            label: "测试 OpenRouter 公开价目",
            url: or_url,
            kind: crate::billing::PricingSourceKind::OpenRouterModelsJson,
            official: false,
        },
    ];
    let before = now();
    let info =
        crate::billing::refresh_pricing_with_sources(&fx.layout.settings_dir(), &sources, 2000);
    assert_eq!(info["status"], "ok");
    assert_eq!(info["stale"], false);
    assert_eq!(info["cached"], true);
    assert_eq!(info["ttl_ms"], crate::billing::PRICING_REFRESH_TTL_MS);
    assert!(info["ttl_ms"].as_u64().unwrap() >= 6 * 60 * 60 * 1000);
    assert_eq!(info["timeout_ms"], crate::billing::PRICING_FETCH_TIMEOUT_MS);
    assert!((5000..=8000).contains(&info["timeout_ms"].as_u64().unwrap()));
    let checked = info["checked_ms"].as_u64().unwrap();
    assert!(checked >= before);
    assert_eq!(
        info["expires_ms"].as_u64().unwrap(),
        checked + crate::billing::PRICING_REFRESH_TTL_MS
    );
    let srcs = info["sources"].as_array().unwrap();
    assert_eq!(srcs.len(), 2);
    assert_eq!(srcs[0]["status"], "ok");
    assert_eq!(srcs[0]["models"], 2);
    assert_eq!(srcs[1]["status"], "ok");
    assert_eq!(srcs[1]["models"], 3);
    assert_eq!(ds_mock.requests().len(), 1);
    assert_eq!(or_mock.requests().len(), 1);
    let cache_path = fx
        .layout
        .settings_dir()
        .join(crate::billing::PRICING_CACHE_FILE);
    let cache: Value = serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(cache["schema"], "ccb-pricing-cache/1");

    // 有效价目：内嵌基线仍在，在线快照叠加（官方来源 verified=true；OpenRouter 参考 verified=false）
    let effective = crate::billing::pricing_json_effective(&fx.layout.settings_dir());
    let vendors = effective.as_array().unwrap();
    assert_eq!(vendors.len(), crate::billing::PRICING_TABLE.len());
    let vendor = |id: &str| {
        vendors
            .iter()
            .find(|v| v["vendor"] == json!(id))
            .unwrap_or_else(|| panic!("缺少厂商 {id}"))
    };
    let ds_models = vendor("deepseek")["models"].as_array().unwrap();
    assert!(
        ds_models
            .iter()
            .any(|m| m["model"] == "deepseek-chat" && m["origin"] == "builtin")
    );
    let flash = ds_models
        .iter()
        .find(|m| m["model"] == "deepseek-flash")
        .unwrap();
    assert_eq!(flash["origin"], "online");
    assert_eq!(flash["verified"], true);
    assert_eq!(flash["currency"], "CNY");
    assert_eq!(flash["input_per_million"].as_f64(), Some(2.0));
    assert_eq!(flash["output_per_million"].as_f64(), Some(8.0));
    let glm = vendor("zhipu")["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model"] == "glm-4.6" && m["origin"] == "online")
        .unwrap();
    assert_eq!(glm["verified"], false);
    assert_eq!(glm["currency"], "USD");
    assert_eq!(glm["input_per_million"].as_f64(), Some(0.4));

    // 自动计费：官方在线快照优先（deepseek-flash）；非官方 OpenRouter 参考价不参与官方计费
    assert_eq!(
        crate::billing::pricing_lookup(&fx.layout.settings_dir(), "deepseek", "deepseek-flash"),
        Some((2_000_000, 8_000_000, "CNY".to_string(), "online"))
    );
    assert_eq!(
        crate::billing::pricing_lookup(&fx.layout.settings_dir(), "zhipu", "glm-4.6"),
        Some((4_000_000, 16_000_000, "CNY".to_string(), "builtin"))
    );
    let ledger_entry = crate::billing::record_usage_in(
        &fx.layout.settings_dir(),
        "https://api.deepseek.com/v1",
        "iface-1",
        "ds-online",
        "deepseek-flash",
        &json!({"prompt_tokens": 1000, "completion_tokens": 1000}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(ledger_entry["matched"], true);
    assert_eq!(ledger_entry["price_source"], "online");
    assert_eq!(ledger_entry["cost_micros"], 10_000);
    assert_eq!(ledger_entry["currency"], "CNY");

    // 刷新失败：保留旧快照、状态标 error/stale，不伪造成功
    let fail_mock = MockSeq::start(vec![(500, "oops".to_string()), (500, "oops".to_string())]);
    let fail_ds: &'static str =
        Box::leak(format!("{}/pricing", fail_mock.base_url()).into_boxed_str());
    let fail_or: &'static str =
        Box::leak(format!("{}/api/v1/models", fail_mock.base_url()).into_boxed_str());
    let failing = [
        crate::billing::PricingSource {
            id: "test_deepseek",
            label: "测试 DeepSeek 官方页",
            url: fail_ds,
            kind: crate::billing::PricingSourceKind::DeepSeekPricingHtml,
            official: true,
        },
        crate::billing::PricingSource {
            id: "test_openrouter",
            label: "测试 OpenRouter 公开价目",
            url: fail_or,
            kind: crate::billing::PricingSourceKind::OpenRouterModelsJson,
            official: false,
        },
    ];
    let info2 =
        crate::billing::refresh_pricing_with_sources(&fx.layout.settings_dir(), &failing, 2000);
    assert_eq!(info2["status"], "error");
    assert_eq!(info2["stale"], true);
    assert_eq!(info2["cached"], true);
    assert_eq!(info2["checked_ms"].as_u64().unwrap(), checked);
    assert_eq!(
        info2["expires_ms"].as_u64().unwrap(),
        checked + crate::billing::PRICING_REFRESH_TTL_MS
    );
    assert!(info2["detail"].as_str().unwrap().contains("失败"));
    assert_eq!(info2["sources"][0]["status"], "error");
    assert_eq!(info2["sources"][0]["models"], 2);
    let effective_after = crate::billing::pricing_json_effective(&fx.layout.settings_dir());
    let ds_after = effective_after
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["vendor"] == "deepseek")
        .unwrap();
    assert!(
        ds_after["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["model"] == "deepseek-flash" && m["origin"] == "online")
    );
    let cache_after: Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(cache_after["status"], "error");
    assert_eq!(
        cache_after["sources"][0]["quotes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 缓存过期：状态 stale，但仍展示上次成功快照
    let mut expired = cache_after.clone();
    expired["status"] = json!("ok");
    expired["expires_ms"] = json!(1);
    fs::write(&cache_path, serde_json::to_vec_pretty(&expired).unwrap()).unwrap();
    let stale = crate::billing::pricing_refresh_info_at(&fx.layout.settings_dir(), now());
    assert_eq!(stale["status"], "stale");
    assert_eq!(stale["stale"], true);
    assert_eq!(stale["cached"], true);

    // billing-overview 默认 {} 完全离线读基线+缓存，不触发网络；参数类型错误报错
    let overview = fx.op("billing-overview", &["{}"]).unwrap();
    assert_eq!(overview["pricing_refresh"]["refreshed_sync"], false);
    assert_eq!(overview["pricing_refresh"]["auto_refresh_started"], false);
    assert_eq!(overview["pricing_refresh"]["status"], "stale");
    assert_eq!(
        overview["pricing"].as_array().unwrap().len(),
        crate::billing::PRICING_TABLE.len()
    );
    assert!(
        fx.op("billing-overview", &[r#"{"refresh":"yes"}"#])
            .is_err()
    );
    assert!(
        fx.op("billing-overview", &[r#"{"auto_refresh":1}"#])
            .is_err()
    );
}
