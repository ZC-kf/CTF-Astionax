use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const EXE: &str = env!("CARGO_BIN_EXE_ccb-archive-host");

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ccb-local-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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
                .starts_with("ccb-local-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn call(root: &Path, op: &str, args: &[&str]) -> Output {
    let mut child = Command::new(EXE)
        .args(["local-request", op])
        .env("CCB_DATA_ROOT", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let body = serde_json::to_vec(args).unwrap();
    child.stdin.take().unwrap().write_all(&body).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn local_request_boot_resolve_and_error_contract() {
    let t = Temp::new();
    let out = call(&t.0, "boot-resolve", &["0"]);
    assert!(out.status.success(), "{out:?}");
    let first: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(first["action"], "open");
    assert_eq!(first["created"], true);
    assert_eq!(first["external"], false);
    let id = first["workspace_id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 32);
    let workspace = first["workspace"].as_str().unwrap().to_string();
    assert!(Path::new(&workspace).join(".ccb").is_file());
    assert!(t.0.join("settings").join("preferences.json").is_file());

    // 缺省参数等同于 recording=0，二次启动重开同编号
    let out = call(&t.0, "boot-resolve", &[]);
    assert!(out.status.success(), "{out:?}");
    let second: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(second["action"], "open");
    assert_eq!(second["created"], false);
    assert_eq!(second["workspace_id"], json!(id));

    let out = call(&t.0, "storage-info", &[]);
    assert!(out.status.success(), "{out:?}");
    let info: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(info["data_root"], t.0.to_string_lossy().as_ref());
    assert_eq!(info["workspace_id"], json!(id));
    assert_eq!(info["custom"]["recordings"], false);

    // 参数错误：exit 2 + stderr 单行 JSON error
    let out = call(&t.0, "storage-set-dir", &["recordings"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr.lines().last().unwrap();
    let err: Value = serde_json::from_str(line).unwrap();
    assert!(err["error"].as_str().is_some());

    // 未知 op
    let out = call(&t.0, "no-such-op", &[]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let err: Value = serde_json::from_str(stderr.lines().last().unwrap()).unwrap();
    assert!(err["error"].as_str().unwrap().contains("无此"));

    // 非法 JSON 输入
    let mut child = Command::new(EXE)
        .args(["local-request", "storage-info"])
        .env("CCB_DATA_ROOT", &t.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"not-json").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}
