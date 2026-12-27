use super::*;

fn snap() -> Value {
    json!({
        "checked_ms": 123,
        "obs": {"installed": true, "version": "31.0.0", "version_ok": true, "connected": true, "split_supported": true, "state": "connected", "error": null},
        "devices_error": null,
        "camera_error": null,
        "monitors": [{"id": "M1"}],
        "cameras": [{"id": "C1"}],
        "config": {"contest_id": "C1", "monitor_id": "M1", "camera_id": "C1", "duration_min": 60, "segment_min": 60},
        "config_error": null,
        "paths": {"session_dir": "C:\\tmp\\rec", "writable": true, "free_ok": true, "free_bytes": 100, "required_bytes": 10},
        "session": {"phase": "idle", "error": null, "test_clip": null},
    })
}

#[test]
fn diagnose_passes_clean_snapshot() {
    let v = diagnose_snapshot(&snap());
    assert_eq!(v["ok"], true);
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    assert!(v["summary"].as_str().unwrap().contains("检测通过"));
    assert!(v["privacy"].as_str().unwrap().contains("不上传"));
}

#[test]
fn diagnose_reports_connect_retry_attempts() {
    let mut s = snap();
    s["obs"]["connect_attempts"] = json!(3);
    let v = diagnose_snapshot(&s);
    let item = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["code"] == "obs_connect_retried")
        .expect("connect_attempts>1 应给出 info 项");
    assert_eq!(item["severity"], "info");
    assert!(item["detail"].as_str().unwrap().contains("3 次"));
    assert_eq!(v["ok"], true);
}

#[test]
fn diagnose_blocks_missing_obs_and_devices() {
    let mut s = snap();
    s["obs"]["installed"] = json!(false);
    s["monitors"] = json!([]);
    s["cameras"] = json!([]);
    let v = diagnose_snapshot(&s);
    let codes: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["code"].as_str())
        .collect();
    assert!(codes.contains(&"obs_not_installed"));
    assert!(codes.contains(&"no_monitor"));
    assert!(codes.contains(&"no_camera"));
    assert_eq!(v["ok"], false);
}

#[test]
fn diagnose_reports_test_clip_and_split_and_path_issues() {
    let mut s = snap();
    s["obs"]["split_supported"] = json!(false);
    s["paths"]["writable"] = json!(false);
    s["paths"]["free_ok"] = json!(false);
    s["session"]["phase"] = json!("tested");
    s["session"]["test_clip"] = json!({"path": "C:\\tmp\\rec\\测试\\clip.mp4", "bytes": 0});
    let v = diagnose_snapshot(&s);
    let codes: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["code"].as_str())
        .collect();
    for code in [
        "obs_no_split_record_file",
        "record_dir_not_writable",
        "disk_space_low",
        "test_clip_invalid",
    ] {
        assert!(codes.contains(&code), "missing {code}: {codes:?}");
    }
    assert_eq!(v["ok"], false);
    // 致命问题被阻断前，提供可执行建议
    assert!(
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["suggestion"].as_str().is_some_and(|s| !s.is_empty()))
    );
}
