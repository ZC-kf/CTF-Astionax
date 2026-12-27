use super::*;
use crate::tools::Host;
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

struct Fixture {
    layout: Layout,
    secret: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir()
            .join(format!(
                "ccb-harness-control-{}-{}",
                std::process::id(),
                store::now_ms()
            ))
            .join(store::random_hex());
        fs::create_dir_all(&base).unwrap();
        let layout = Layout::from_base(&base);
        let secret = base.join("secret");
        let root = base.join("workspace");
        fs::create_dir_all(&secret).unwrap();
        fs::create_dir_all(&root).unwrap();
        // 指向关闭端口，避免状态测试命中本机真实的 BTFLy 默认端口
        let btfly_ws = layout.install_root().join("03-BTFly").join("workspace");
        fs::create_dir_all(&btfly_ws).unwrap();
        fs::write(
            btfly_ws.join("daemon.json"),
            r#"{"baseUrl":"http://127.0.0.1:1"}"#,
        )
        .unwrap();
        Self {
            layout,
            secret,
            root,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            layout: &self.layout,
            secret_dir: self.secret.as_path(),
            root: self.root.as_path(),
            workspace_id: "default",
            archive: None,
            archive_lock: None,
        }
    }

    fn settings_dir(&self) -> PathBuf {
        self.layout.settings_dir()
    }
}

#[test]
fn parse_tasks_accepts_common_shapes_and_statuses() {
    let rows = json!([
        {"id": "t1", "status": "running"},
        {"task_id": "t2", "status": "paused"},
        {"taskId": "t3", "status": "settled"},
        {"id": 42, "state": "failed"},
        {"task": {"id": "t5", "status": "running"}},
        "garbage",
        {"id": "t7"},
        {"status": "running"}
    ]);
    let summary = parse_tasks(&rows).unwrap();
    assert_eq!(
        summary,
        json!({"total": 6, "running": 2, "paused": 1, "done": 2})
    );
    assert_eq!(
        parse_task_rows(&rows).unwrap(),
        vec![
            TaskRow {
                id: "t1".into(),
                status: "running".into()
            },
            TaskRow {
                id: "t2".into(),
                status: "paused".into()
            },
            TaskRow {
                id: "t3".into(),
                status: "settled".into()
            },
            TaskRow {
                id: "42".into(),
                status: "failed".into()
            },
            TaskRow {
                id: "t5".into(),
                status: "running".into()
            },
            TaskRow {
                id: "t7".into(),
                status: "unknown".into()
            },
        ]
    );

    for shape in [
        json!({"tasks": rows}),
        json!({"data": rows}),
        json!({"data": {"tasks": rows}}),
        json!({"tasks": {"items": rows}}),
        json!({"items": rows}),
        json!({"ok": true, "list": rows}),
    ] {
        let parsed = parse_tasks(&shape).unwrap();
        assert_eq!(parsed, summary, "shape {shape}");
    }

    let empty = parse_tasks(&json!({"tasks": []})).unwrap();
    assert_eq!(
        empty,
        json!({"total": 0, "running": 0, "paused": 0, "done": 0})
    );
    assert_eq!(parse_tasks(&json!([])).unwrap(), empty);

    assert!(parse_tasks(&json!("bad")).is_none());
    assert!(parse_tasks(&json!({})).is_none());
    assert!(parse_tasks(&json!({"tasks": "not-array"})).is_none());
    assert!(parse_tasks(&Value::Null).is_none());

    let mixed = parse_tasks(&json!([
        {"id": "a", "status": "provisioning"},
        {"id": "b", "status": "queued"},
        {"id": "c", "status": "cancelled"},
        {"id": "d", "status": "PAUSED"}
    ]))
    .unwrap();
    assert_eq!(
        mixed,
        json!({"total": 4, "running": 2, "paused": 1, "done": 1})
    );
}

#[test]
fn platform_status_hides_token_and_parses_fields() {
    let fx = Fixture::new();
    let dir = fx.settings_dir();
    fs::create_dir_all(&dir).unwrap();
    let token = "tok-super-secret-1234567890";
    fs::write(
        dir.join("platform.json"),
        json!({
            "schema": "ccb-platform/1",
            "base_url": "https://ctf.example.com",
            "token": token,
            "auto_sync": true,
            "last_sync_ms": 1_700_000_000_123u64,
            "last_error": format!("同步失败：Bearer {token} 被拒绝"),
            "swarm_direct": false,
        })
        .to_string(),
    )
    .unwrap();
    let st = platform_status(&fx.layout);
    assert_eq!(st["configured"], true);
    assert_eq!(st["auto_sync"], true);
    assert_eq!(st["last_sync_ms"], 1_700_000_000_123u64);
    assert_eq!(st["swarm_direct"], false);
    let err = st["last_error"].as_str().unwrap();
    assert!(!err.contains(token), "last_error 泄露令牌：{err}");
    assert!(err.contains("***") || err.contains("[已隐藏]"), "{err}");
    assert!(!st.to_string().contains(token));

    // schema 不符或文件缺失：未配置
    fs::write(
        dir.join("platform.json"),
        r#"{"schema":"other/1","auto_sync":true,"base_url":"https://x"}"#,
    )
    .unwrap();
    let bad = platform_status(&fx.layout);
    assert_eq!(bad["configured"], false);
    assert_eq!(bad["auto_sync"], false);
    assert!(bad["last_sync_ms"].is_null());
    assert_eq!(bad["swarm_direct"], "unknown");

    let missing = Fixture::new();
    let empty = platform_status(&missing.layout);
    assert_eq!(empty["configured"], false);
    assert!(empty["last_error"].is_null());
}

#[test]
fn control_status_at_is_read_only_and_tolerates_missing_services() {
    let fx = Fixture::new();
    let host = fx.host();
    let st = control_status_at(&host).unwrap();
    assert_eq!(st["ok"], true);
    assert!(st["at_ms"].as_u64().unwrap() > 0);

    let console = &st["systems"]["console"];
    assert_eq!(console["running"], true);
    assert_eq!(console["pid"], std::process::id());
    let expected_ws = fx.root.to_string_lossy().to_string();
    assert_eq!(console["workspace"].as_str(), Some(expected_ws.as_str()));

    let platform = &st["systems"]["platform"];
    assert_eq!(platform["configured"], false);
    assert_eq!(platform["auto_sync"], false);
    assert!(platform["last_sync_ms"].is_null());
    assert!(platform["last_error"].is_null());
    assert_eq!(platform["swarm_direct"], "unknown");

    let swarm = &st["systems"]["swarm"];
    assert!(swarm["running"].is_boolean());
    assert!(swarm["processes"].is_array());
    assert!(matches!(
        swarm["state"].as_str(),
        Some("running" | "stopped" | "unknown")
    ));
    assert!(swarm["detail"].is_string());
    assert!(swarm["direct_read"].is_boolean());

    let btfly = &st["systems"]["btfly"];
    assert_eq!(btfly["daemon"], false);
    assert!(btfly["desktop"].is_boolean());
    assert!(btfly["running"].is_boolean());
    assert!(matches!(
        btfly["state"].as_str(),
        Some("running" | "paused" | "stopped" | "idle" | "unknown")
    ));
    assert!(btfly["detail"].is_string());
    assert!(btfly["model"].is_string());
    assert!(btfly["tasks"].is_null() || btfly["tasks"].is_object());

    let actions = st["actions"].as_array().unwrap();
    for name in [
        "start-all",
        "pause-all",
        "resume-all",
        "stop-all",
        "start",
        "pause",
        "resume",
        "stop",
    ] {
        assert!(
            actions.iter().any(|a| a.as_str() == Some(name)),
            "缺少动作 {name}"
        );
    }
    assert!(!st["notes"].as_array().unwrap().is_empty());

    let wrapper = status(&host).unwrap();
    assert_eq!(wrapper["ok"], true);
    assert!(wrapper["systems"]["console"]["running"].as_bool() == Some(true));
}

#[test]
fn action_rejects_invalid_payloads_and_reports_sync_unconfigured_explicitly() {
    let fx = Fixture::new();
    let host = fx.host();
    assert!(action(&host, &json!({})).is_err());
    assert!(action(&host, &json!({"action": ""})).is_err());
    assert!(action(&host, &json!({"action": "nuke"})).is_err());
    assert!(action(&host, &json!({"action": "start", "target": "console"})).is_err());
    assert!(action(&host, &json!({"action": "start", "target": 5})).is_err());
    assert!(action(&host, &json!("not-object")).is_err());
    assert!(action(&host, &json!([1, 2])).is_err());

    let sync = action(&host, &json!({"action": "sync-now"})).unwrap();
    assert_eq!(sync["ok"], false);
    assert_eq!(sync["action"], "sync-now");
    assert_eq!(sync["results"]["platform"]["ok"], false);
    assert!(
        sync["results"]["platform"]["detail"]
            .as_str()
            .unwrap()
            .contains("尚未配置 CTFd 平台")
    );
    assert_eq!(sync["status"]["ok"], true);
}

#[test]
fn stop_btfly_is_idempotent_without_processes() {
    let fx = Fixture::new();
    let host = fx.host();
    let out = action(&host, &json!({"action": "stop", "target": "btfly"})).unwrap();
    assert_eq!(out["action"], "stop");
    assert_eq!(out["target"], "btfly");
    assert_eq!(out["ok"], true, "detail: {}", out["results"]["btfly"]);
    assert_eq!(out["results"]["btfly"]["ok"], true);
    assert_eq!(out["results"]["btfly"]["noop"], true);
    assert!(out["results"].get("swarm").is_none());
    assert_eq!(out["status"]["ok"], true);
    // 控制状态记录写入 data_root/settings/control-state.json，不含密钥
    let state_path = control_state_path(&fx.layout);
    let saved = store::read_json(&state_path).expect("control-state.json");
    assert_eq!(saved["last_action"], "stop");
    assert_eq!(saved["last_target"], "btfly");
    assert_eq!(saved["last_ok"], true);
}

#[test]
fn process_rows_parser_handles_json_shapes() {
    let rows =
        crate::adapters::parse_process_rows("{\"ProcessId\":12,\"Name\":\"ctfagent-daemon.exe\"}")
            .unwrap();
    assert_eq!(
        rows,
        vec![json!({"pid": 12, "name": "ctfagent-daemon.exe"})]
    );
    let rows = crate::adapters::parse_process_rows(
        "\u{feff}[{\"ProcessId\":\"7\",\"Name\":\"CTF-BTFly.exe\"},{\"ProcessId\":8}]",
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["pid"], 7);
    assert_eq!(rows[1]["name"], "");
    assert!(crate::adapters::parse_process_rows("").unwrap().is_empty());
    assert!(crate::adapters::parse_process_rows("not json").is_err());
    assert!(
        crate::adapters::parse_process_rows("123")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn clean_text_and_bearer_masking() {
    let masked = redact_secret("同步失败\nBearer abc123def\n原因", Some("abc123def"));
    assert!(!masked.contains("abc123def"));
    assert_eq!(clean_text("a\n b\t c", 200), "a b c");
    assert_eq!(clean_text("abcdef", 4), "abc…");
    assert_eq!(
        mask_bearer("Authorization: Bearer xyz"),
        "Authorization: Bearer ***"
    );
    assert_eq!(mask_bearer("普通错误: 401"), "普通错误: 401");
}

#[test]
fn empty_btfly_task_array_is_parsed_as_idle_counts() {
    let summary = parse_tasks(&json!([])).expect("空数组应可解析");
    assert_eq!(summary["total"], 0);
    assert_eq!(summary["running"], 0);
    assert_eq!(summary["paused"], 0);
    // CTF-BTFly 1.3.1 空任务时 raw null 在 adapters::btfly_tasks 归一化为 []；
    // 这里确保 [] 形状被识别，在线空闲状态不会落到 unknown。
    assert_eq!(summary["done"], 0);
}
