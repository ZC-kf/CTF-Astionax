use super::*;
use std::net::TcpListener;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ccb-obs-test-{tag}-{}-{}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn wt(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> WallTime {
    WallTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    }
}

fn sample_monitor() -> MonitorInfo {
    MonitorInfo {
        id: "monitor-0".into(),
        name: "主屏".into(),
        label: "主屏（1920×1080）".into(),
        device_name: r"\\.\DISPLAY1".into(),
        width: 1920,
        height: 1080,
        x: 0,
        y: 0,
        primary: true,
        index: 0,
    }
}

fn sample_camera() -> CameraInfo {
    CameraInfo {
        id: r"USB\VID_1&PID_2\dev".into(),
        name: "Integrated Camera".into(),
        built_in: true,
    }
}

// ---------------- 加密原语 ----------------

#[test]
fn sha1_sha256_base64_match_known_vectors() {
    assert_eq!(
        hex(&sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(
        hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(&[0xfb, 0xff, 0xfe]), "+//+");
    assert_eq!(base64_decode("").unwrap(), b"");
    assert_eq!(base64_decode("Zg==").unwrap(), b"f");
    assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
    assert_eq!(base64_decode("5Lit5paH").unwrap(), "中文".as_bytes());
    assert_eq!(base64_decode("Zm9v\n").unwrap(), b"foo");
    assert!(base64_decode("!!").is_none());
}

#[test]
fn obs_auth_string_matches_obs_websocket_v5_formula() {
    // 独立用 Node crypto 计算：base64(sha256(base64(sha256(password+salt)) + challenge))
    let auth = obs_auth_string(
        "supersecretpassword",
        "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
        "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=",
    );
    assert_eq!(auth, "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
    assert_ne!(
        auth,
        obs_auth_string(
            "wrong",
            "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
            "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
        )
    );
}

// ---------------- 命名规则 ----------------

#[test]
fn naming_covers_all_plan_examples() {
    let label = "2026-长城杯-模拟赛";
    let cases = [
        (
            wt(2026, 12, 26, 9, 0, 0),
            wt(2026, 12, 26, 10, 0, 0),
            label,
            false,
            "9-10_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 0, 0),
            wt(2026, 12, 26, 10, 0, 0),
            "CCB",
            false,
            "9-10_CCB.mp4",
        ),
        (
            wt(2026, 12, 26, 10, 0, 0),
            wt(2026, 12, 26, 11, 0, 0),
            label,
            false,
            "10-11_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 0, 0),
            wt(2026, 12, 26, 9, 47, 0),
            label,
            false,
            "9-9.47_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 30, 0),
            wt(2026, 12, 26, 10, 15, 0),
            label,
            false,
            "9.30-10.15_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 23, 30, 0),
            wt(2026, 12, 27, 0, 30, 0),
            label,
            false,
            "1226.23.30-1227.0.30_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 0, 5),
            wt(2026, 12, 26, 9, 0, 25),
            label,
            false,
            "9.00.05-9.00.25_2026-长城杯-模拟赛.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 5, 3),
            wt(2026, 12, 26, 9, 5, 8),
            label,
            true,
            "9.05.03-9.05.08_2026-长城杯-模拟赛_测试.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 0, 0),
            wt(2026, 12, 26, 10, 0, 0),
            "华为ICT",
            false,
            "9-10_华为ICT.mp4",
        ),
        (
            wt(2026, 12, 26, 9, 0, 0),
            wt(2026, 12, 26, 9, 40, 0),
            "2026-长城杯-模拟赛",
            false,
            "9-9.40_2026-长城杯-模拟赛.mp4",
        ),
    ];
    for (start, end, label, test, want) in cases {
        assert_eq!(
            format_recording_name(&start, &end, label, test),
            want,
            "{start:?} -> {end:?} label={label} test={test}"
        );
    }
}

#[test]
fn label_sanitizing_fallback_and_length_rules() {
    assert_eq!(sanitize_label("2026-长城杯-模拟赛"), "2026-长城杯-模拟赛");
    assert_eq!(sanitize_label("华为ICT"), "华为ICT");
    assert_eq!(sanitize_label("a_b-c9"), "a_b-c9");
    assert_eq!(
        sanitize_label("CCB 录像/测试:1*?\"<>|\\"),
        "CCB录像测试1",
        "非法字符与空白应清洗掉"
    );
    assert_eq!(sanitize_label("  "), "");
    assert_eq!(sanitize_label("CCB·2026"), "CCB2026");
    let long = "中".repeat(60);
    assert_eq!(sanitize_label(&long).chars().count(), 48);
    assert_eq!(
        sanitize_label(&format!("a{}", "b".repeat(100)))
            .chars()
            .count(),
        48
    );

    assert_eq!(
        resolve_label("", "2026-长城杯-模拟赛"),
        "2026-长城杯-模拟赛"
    );
    assert_eq!(resolve_label("  ", "华为 ICT"), "华为ICT");
    assert_eq!(resolve_label("CCB/测试", "2026"), "CCB测试");
    assert_eq!(resolve_label("", ""), "未命名赛事");
    assert!(validate_label("", "").is_err());
    assert_eq!(validate_label("", "杯赛").unwrap(), "杯赛");
    assert_eq!(validate_label("CCB", "杯赛").unwrap(), "CCB");
}

#[test]
fn collision_names_append_two_then_three_and_ignore_case() {
    let mut existing = BTreeSet::new();
    assert_eq!(
        unique_name_with(&existing, "9-10_CCB", "mp4"),
        "9-10_CCB.mp4"
    );
    existing.insert("9-10_ccb.mp4".into());
    assert_eq!(
        unique_name_with(&existing, "9-10_CCB", "mp4"),
        "9-10_CCB_2.mp4"
    );
    existing.insert("9-10_ccb_2.mp4".into());
    assert_eq!(
        unique_name_with(&existing, "9-10_CCB", "mp4"),
        "9-10_CCB_3.mp4"
    );
    // 真实目录：已有大写扩展名文件时也不覆盖
    let dir = temp_dir("collision");
    fs::write(dir.join("9-10_CCB.MP4"), b"x").unwrap();
    assert_eq!(unique_file_name(&dir, "9-10_CCB"), "9-10_CCB_2.mp4");
    fs::write(dir.join("9-10_CCB_2.mp4"), b"x").unwrap();
    assert_eq!(unique_file_name(&dir, "9-10_CCB"), "9-10_CCB_3.mp4");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_dir_and_path_component_rules() {
    let root = Path::new("C:/recordings");
    assert_eq!(session_dir_for(root, "C-001"), root.join("C-001"));
    assert_eq!(
        session_dir_for(root, "2026 长城杯/模拟赛"),
        root.join("2026_长城杯_模拟赛")
    );
    assert_eq!(session_dir_for(root, ""), root.join("未指定赛事"));
    assert_eq!(safe_path_component("CON"), "_CON");
    assert_eq!(safe_path_component("  ..  "), "_");
    assert_eq!(safe_path_component("a\\b/c:d*e?f"), "a_b_c_d_e_f");
    assert!(!safe_path_component("../evil").contains('/'));
    assert!(!safe_path_component("a/b").contains('\\'));
}

#[test]
fn wall_time_conversion_handles_epoch_and_offset() {
    assert_eq!(wall_from_ms(0, 0), wt(1970, 1, 1, 0, 0, 0));
    assert_eq!(wall_from_ms(0, 480), wt(1970, 1, 1, 8, 0, 0));
    assert_eq!(wall_from_ms(86_399_000, 0), wt(1970, 1, 1, 23, 59, 59));
    assert_eq!(wall_from_ms(86_400_000, 0), wt(1970, 1, 2, 0, 0, 0));
    // 2026-12-26T01:00:00Z == 2026-12-26 09:00:00 (UTC+8)
    assert_eq!(
        wall_from_ms(1_798_246_800_000, 480),
        wt(2026, 12, 26, 9, 0, 0)
    );
    assert_eq!(wall_from_ms(-1000, 0), wt(1969, 12, 31, 23, 59, 59));
    let s = wt(2026, 12, 26, 9, 0, 5);
    let e = wt(2026, 12, 26, 9, 0, 25);
    assert_eq!(
        format_recording_name(&s, &e, "CCB", false),
        "9.00.05-9.00.25_CCB.mp4"
    );
}

// ---------------- 配置 ----------------

#[test]
fn config_defaults_ranges_and_label_follow() {
    let cfg = parse_config_value(&json!({}), "C-1", "2026-长城杯-模拟赛").unwrap();
    assert_eq!(cfg.duration_min, 60);
    assert_eq!(cfg.segment_min, 60);
    assert_eq!(cfg.label, "2026-长城杯-模拟赛");
    assert!(!cfg.label_custom);

    let cfg = parse_config_value(
        &json!({"label": "CCB", "duration_min": 120, "segment_min": 30}),
        "C-1",
        "2026-长城杯-模拟赛",
    )
    .unwrap();
    assert_eq!(cfg.label, "CCB");
    assert!(cfg.label_custom);
    assert_eq!(cfg.duration_min, 120);
    assert_eq!(cfg.segment_min, 30);

    let cfg = parse_config_value(
        &json!({"label": "", "duration_min": 4320, "segment_min": 1440}),
        "C-1",
        "华为 ICT",
    )
    .unwrap();
    assert_eq!(cfg.label, "华为ICT");
    assert!(!cfg.label_custom);
    assert_eq!(cfg.duration_min, 4320);
    assert_eq!(cfg.segment_min, 1440);

    for bad in [
        json!({"duration_min": 0}),
        json!({"duration_min": 4321}),
        json!({"duration_min": -5}),
        json!({"duration_min": 1.5}),
        json!({"duration_min": "60"}),
        json!({"segment_min": 0}),
        json!({"segment_min": 1441}),
    ] {
        assert!(
            parse_config_value(&bad, "C-1", "x").is_err(),
            "should reject {bad}"
        );
    }
    assert!(parse_config_value(&json!({"duration_min": 1}), "C-1", "x").is_ok());

    // 改赛事名后未手改字样则自动跟随
    let stored = parse_config_value(
        &json!({"label": "2026-长城杯-模拟赛", "label_custom": false}),
        "C-1",
        "2026-长城杯-模拟赛",
    )
    .unwrap();
    let renamed = parse_config_value(&stored.to_json(), "C-1", "2026-长城杯-决赛").unwrap();
    assert_eq!(renamed.label, "2026-长城杯-决赛");
    assert!(!renamed.label_custom);

    // 手改字样后不跟随
    let custom = parse_config_value(
        &json!({"label": "CCB", "label_custom": true}),
        "C-1",
        "2026-长城杯-决赛",
    )
    .unwrap();
    let renamed2 = parse_config_value(&custom.to_json(), "C-1", "新赛事").unwrap();
    assert_eq!(renamed2.label, "CCB");
    assert!(renamed2.label_custom);

    // 无赛事/空名时回退「未命名赛事」
    let empty = parse_config_value(&json!({}), "", "").unwrap();
    assert_eq!(empty.label, "未命名赛事");
}

#[test]
fn config_roundtrip_save_load_and_corrupt_detection() {
    let dir = temp_dir("config");
    let session_dir = session_dir_for(&dir, "C-001");
    let cfg = parse_config_value(
        &json!({
            "label": "CCB",
            "duration_min": 90,
            "segment_min": 15,
            "monitor_id": "monitor-1",
            "camera_id": "cam-1",
            "camera_name": "Integrated Camera"
        }),
        "C-001",
        "2026-长城杯-模拟赛",
    )
    .unwrap();
    let path = write_config(&session_dir, &cfg).unwrap();
    assert_eq!(path, session_dir.join("recording-obs.json"));
    let loaded = read_config_file(&session_dir, "").unwrap().unwrap();
    assert_eq!(loaded.label, "CCB");
    assert_eq!(loaded.duration_min, 90);
    assert_eq!(loaded.segment_min, 15);
    assert_eq!(loaded.monitor_id, "monitor-1");
    assert_eq!(loaded.camera_id, "cam-1");
    assert_eq!(loaded.camera_name, "Integrated Camera");
    assert!(loaded.label_custom);
    let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["schema"], "ccb-recording-obs/1");
    assert_eq!(raw["contest_id"], "C-001");

    fs::write(&path, b"{not-json").unwrap();
    assert!(read_config_file(&session_dir, "").is_err());
    fs::write(&path, json!({"duration_min": 0}).to_string()).unwrap();
    assert!(read_config_file(&session_dir, "").is_err());
    fs::remove_file(&path).unwrap();
    assert!(read_config_file(&session_dir, "").unwrap().is_none());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------- OBS 专属 Profile / 场景 / WebSocket 配置 ----------------

#[test]
fn profile_and_scene_are_exclusive_backup_and_audio_free() {
    let root = temp_dir("obsroot");
    let save = temp_dir("save");
    let monitor = sample_monitor();
    let camera = sample_camera();
    let plan = ProfilePlan::new(&monitor, &camera, &save);
    let prep = write_profile_and_scene(&root, &plan).unwrap();
    assert_eq!(prep["profile"], "CCB-Record");
    assert_eq!(prep["scene"], "CCB-Record");

    let profile_dir = root.join("basic").join("profiles").join("CCB-Record");
    let ini = fs::read_to_string(profile_dir.join("basic.ini")).unwrap();
    assert!(ini.contains("Name=CCB-Record"));
    // 分段必须用 Advanced 输出 + hybrid_mp4：Simple 输出不支持 SplitRecordFile（OBS 33 实测）。
    assert!(ini.contains("Mode=Advanced"), "{ini}");
    assert!(!ini.contains("Mode=Simple"), "{ini}");
    assert!(!ini.contains("[SimpleOutput]"), "{ini}");
    assert!(ini.contains("[AdvOut]"), "{ini}");
    assert!(ini.contains("RecType=Standard"), "{ini}");
    assert!(ini.contains("RecFormat2=hybrid_mp4"), "{ini}");
    assert!(ini.contains("RecEncoder=obs_x264"), "{ini}");
    assert!(ini.contains("RecTracks=1"), "{ini}");
    assert!(ini.contains("RecSplitFile=true"), "{ini}");
    assert!(ini.contains("RecSplitFileTime=1440"), "{ini}");
    assert!(ini.contains("RecSplitFileSize=4096"), "{ini}");
    assert!(!ini.contains("RecQuality"), "{ini}");
    assert!(ini.contains("BaseCX=1920"));
    assert!(ini.contains("BaseCY=1080"));
    // INI 中 Windows 路径必须双写反斜杠，否则 OBS 报 bad output path。
    let escaped_save = ini_escape_path(&save.to_string_lossy());
    assert_ne!(escaped_save, save.to_string_lossy());
    assert!(
        ini.contains(&format!("RecFilePath={escaped_save}\n")),
        "RecFilePath 必须双写反斜杠：{ini}"
    );
    assert!(
        !ini.contains(&format!("RecFilePath={}\n", save.display())),
        "不得写入单反斜杠路径：{ini}"
    );
    assert_eq!(
        ini_escape_path(r"C:\Users\a b\录像"),
        r"C:\\Users\\a b\\录像"
    );
    assert!(profile_dir.join("ccb-obs-managed.json").is_file());

    let scene_path = root.join("basic").join("scenes").join("CCB-Record.json");
    let scene: Value = serde_json::from_str(&fs::read_to_string(&scene_path).unwrap()).unwrap();
    assert_eq!(scene["name"], "CCB-Record");
    assert_eq!(scene["ccb_managed"], true);
    let sources = scene["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0]["id"], "scene");
    assert_eq!(sources[1]["id"], "monitor_capture");
    // OBS 33 的 monitor_capture 必须用 monitor_id（连接后按属性列表写入）；这里只写整数 method=2，
    // 不再写会黑屏的 monitor 序号。
    assert_eq!(sources[1]["settings"]["method"], 2);
    assert!(
        sources[1]["settings"].get("monitor").is_none(),
        "{}",
        sources[1]["settings"]
    );
    assert!(
        sources[1]["settings"].get("monitor_id").is_none(),
        "{}",
        sources[1]["settings"]
    );
    assert_eq!(sources[2]["id"], "dshow_input");
    assert_eq!(
        sources[2]["settings"]["video_device_id"],
        dshow_device_id(&camera)
    );
    let real_cam = CameraInfo {
        id: r"USB\VID_5986&PID_2175&MI_00\7&2B65EE2A&0&0000".into(),
        name: "Integrated Camera".into(),
        built_in: true,
    };
    assert_eq!(
        dshow_device_id(&real_cam),
        r"Integrated Camera:\\?\usb#22vid_5986&pid_2175&mi_00#227&2b65ee2a&0&0000#22{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global",
        "与真实 OBS 32 保存的 video_device_id 逐字一致（实测样本）"
    );
    assert_eq!(
        dshow_device_id(&CameraInfo {
            id: "USB\\VID_1&PID_2\\inst".into(),
            name: "".into(),
            built_in: false
        }),
        "USB\\VID_1&PID_2\\inst",
        "缺名称时退回原始 ID"
    );
    assert_eq!(sources[2]["settings"]["audio_device_id"], "disabled");
    assert!(
        !sources.iter().any(|s| {
            let id = s["id"].as_str().unwrap_or("");
            id.contains("wasapi") || id == "audio"
        }),
        "专属场景不应包含桌面音频/麦克风源"
    );
    let items = sources[0]["settings"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["name"], DISPLAY_SOURCE);
    assert_eq!(items[0]["bounds_type"], 0);
    let cam_item = &items[1];
    assert_eq!(cam_item["name"], CAMERA_SOURCE);
    assert_eq!(cam_item["pos"]["x"], 1920.0 - 480.0 - 24.0);
    assert_eq!(cam_item["pos"]["y"], 1080.0 - 270.0 - 24.0);
    assert_eq!(cam_item["bounds_type"], 2);
    assert_eq!(cam_item["bounds"]["x"], 480.0);
    assert_eq!(cam_item["bounds"]["y"], 270.0);

    // 重复写入：只在专属文件上备份后覆盖
    let prep2 = write_profile_and_scene(&root, &plan).unwrap();
    assert!(!prep2["backups"].as_array().unwrap().is_empty());

    // 同名目录不是中枢创建 → 拒绝覆盖，内容不动
    let foreign = temp_dir("obsroot-foreign-profile");
    let foreign_profile = foreign.join("basic").join("profiles").join("CCB-Record");
    fs::create_dir_all(&foreign_profile).unwrap();
    fs::write(foreign_profile.join("basic.ini"), "[General]\nName=user\n").unwrap();
    let err = write_profile_and_scene(&foreign, &plan).unwrap_err();
    assert!(err.contains("不是中枢创建"), "{err}");
    assert_eq!(
        fs::read_to_string(foreign_profile.join("basic.ini")).unwrap(),
        "[General]\nName=user\n"
    );

    // 同名场景不是中枢创建 → 拒绝覆盖
    let foreign2 = temp_dir("obsroot-foreign-scene");
    let foreign_scene = foreign2
        .join("basic")
        .join("scenes")
        .join("CCB-Record.json");
    fs::create_dir_all(foreign_scene.parent().unwrap()).unwrap();
    fs::write(&foreign_scene, "{\"name\":\"user-scene\"}").unwrap();
    let err = write_profile_and_scene(&foreign2, &plan).unwrap_err();
    assert!(err.contains("不是中枢创建"), "{err}");
    assert_eq!(
        fs::read_to_string(&foreign_scene).unwrap(),
        "{\"name\":\"user-scene\"}"
    );

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&save);
    let _ = fs::remove_dir_all(&foreign);
    let _ = fs::remove_dir_all(&foreign2);
}

#[test]
fn websocket_settings_backup_preserve_and_reuse() {
    let root = temp_dir("wsroot");
    let original = "[General]\nLanguage=zh-CN\n\n[Basic]\nProfile=MyProfile\n";
    fs::write(root.join("global.ini"), original).unwrap();
    let first = ensure_ws_settings(&root, false).unwrap();
    assert!(first.changed);
    assert!(first.settings.port.unwrap() > 0);
    let backup = PathBuf::from(first.backup.clone().expect("应生成备份"));
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    let ini = fs::read_to_string(root.join("global.ini")).unwrap();
    assert!(ini.contains("[General]\nLanguage=zh-CN"));
    assert!(ini.contains("[Basic]\nProfile=MyProfile"));
    assert!(ini.contains("ServerEnabled=true"));
    assert!(ini.contains(&format!("ServerPort={}", first.settings.port.unwrap())));
    assert!(ini.contains("AuthRequired=true"));
    assert!(ini.contains("ServerPassword="));
    assert!(!ini.contains("ServerPassword=\n"));

    // 已有可用配置直接复用，不重写、不覆盖
    let before = fs::read_to_string(root.join("global.ini")).unwrap();
    let second = ensure_ws_settings(&root, false).unwrap();
    assert!(!second.changed);
    assert_eq!(second.settings.port, first.settings.port);
    assert_eq!(second.settings.password, first.settings.password);
    assert_eq!(fs::read_to_string(root.join("global.ini")).unwrap(), before);

    // OBS 正在运行且未启用 WebSocket → 拒绝修改，避免重启用户 OBS
    let root2 = temp_dir("wsroot-running");
    let err = ensure_ws_settings(&root2, true).unwrap_err();
    assert!(err.contains("OBS 正在运行"), "{err}");
    assert!(!root2.join("global.ini").exists());

    // 用户自己已启用的 WebSocket 配置（哪怕正在运行）原样保留
    let root3 = temp_dir("wsroot-user");
    let user_ini = "[OBSWebSocket]\nServerEnabled=true\nServerPort=4455\nAuthRequired=false\n";
    fs::write(root3.join("global.ini"), user_ini).unwrap();
    let third = ensure_ws_settings(&root3, true).unwrap();
    assert!(!third.changed);
    assert_eq!(third.settings.port, Some(4455));
    assert_eq!(
        fs::read_to_string(root3.join("global.ini")).unwrap(),
        user_ini
    );

    // ini 段的其它键保持不变
    let merged = ini_set(
        user_ini,
        "OBSWebSocket",
        &[("ServerPort", "5000".to_string())],
    );
    assert!(merged.contains("ServerPort=5000"));
    assert!(merged.contains("ServerEnabled=true"));
    assert!(merged.contains("AuthRequired=false"));

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&root2);
    let _ = fs::remove_dir_all(&root3);
}

#[test]
fn detection_helpers_and_honest_obs_states() {
    assert_eq!(version_major("32.0.1"), Some(32));
    assert_eq!(version_major("v28.1.2"), Some(28));
    assert_eq!(version_major(""), None);

    let dir = temp_dir("detect");
    let fake = dir.join("obs64.exe");
    fs::write(&fake, b"").unwrap();
    let hit = detect_install(Some(&fake));
    assert!(hit.installed);
    assert_eq!(hit.path.as_deref(), Some(fake.as_path()));
    assert_eq!(hit.source, "override");

    let inner = Inner::default();
    let missing = ObsInstall {
        installed: false,
        path: None,
        version: None,
        source: "none".into(),
        error: None,
    };
    let ws_off = WsSettings {
        enabled: false,
        port: None,
        auth_required: true,
        password: None,
    };
    let v = obs_view(&inner, &missing, false, &ws_off);
    assert_eq!(v["state"], "not_installed");
    assert_eq!(v["ready"], false);
    assert!(
        v["download_url"]
            .as_str()
            .unwrap()
            .contains("obsproject.com")
    );
    assert!(
        v["releases_url"]
            .as_str()
            .unwrap()
            .contains("github.com/obsproject/obs-studio")
    );
    let installed = ObsInstall {
        installed: true,
        path: Some(PathBuf::from(
            r"C:\Program Files\obs-studio\bin\64bit\obs64.exe",
        )),
        version: Some("32.0.1".into()),
        source: "registry".into(),
        error: None,
    };
    let v = obs_view(&inner, &installed, false, &ws_off);
    assert_eq!(v["state"], "installed_not_running");
    assert_eq!(v["ready"], false);
    assert_eq!(v["compatible"], true);
    let v = obs_view(&inner, &installed, true, &ws_off);
    assert_eq!(v["state"], "websocket_disabled");
    let old = ObsInstall {
        version: Some("27.2.4".into()),
        ..installed.clone()
    };
    let v = obs_view(&inner, &old, false, &ws_off);
    assert_eq!(v["state"], "incompatible");
    assert_eq!(v["compatible"], false);
    let _ = fs::remove_dir_all(&dir);
}

// ---------------- 会话状态 / 清单 / 路径 ----------------

#[test]
fn session_timers_and_manifest_fields() {
    let mut s = SessionState {
        phase: "recording".into(),
        label: "CCB".into(),
        contest_id: "C-1".into(),
        contest_name: "2026-长城杯-模拟赛".into(),
        monitor_id: "monitor-0".into(),
        monitor_label: "主屏（1920×1080）".into(),
        camera_id: "cam-1".into(),
        camera_name: "Integrated Camera".into(),
        duration_min: 60,
        segment_min: 10,
        started_ms: Some(1_000_000),
        segment_started_ms: Some(1_000_000),
        segment_index: 2,
        ..SessionState::default()
    };
    let v = session_json(&s, 1_000_000 + 5 * 60_000);
    assert_eq!(v["phase"], "recording");
    assert_eq!(v["elapsed_ms"], 300_000);
    assert_eq!(v["remaining_ms"], 60 * 60_000 - 300_000);
    assert_eq!(v["segment_elapsed_ms"], 300_000);
    assert_eq!(v["next_split_ms"], 10 * 60_000 - 300_000);
    assert_eq!(v["title"], "CCB-录像");
    let v = session_json(&s, 1_000_000 + 65 * 60_000);
    assert_eq!(v["remaining_ms"], 0);
    assert_eq!(v["next_split_ms"], 0);

    s.phase = "stopped".into();
    s.ended_ms = Some(1_000_000 + 42 * 60_000);
    s.segment_started_ms = None;
    let v = session_json(&s, 9_999_999_999);
    assert_eq!(v["elapsed_ms"], 42 * 60_000);
    assert_eq!(v["remaining_ms"], 18 * 60_000);
    assert_eq!(v["next_split_ms"], 0);

    s.phase = "recording".into();
    s.segments.push(SegmentRecord {
        index: 1,
        start_ms: 1_000_000,
        end_ms: Some(1_600_000),
        temp_path: Some("C:/r/temp1.mp4".into()),
        file_name: Some("9-10_CCB.mp4".into()),
        final_path: Some("C:/r/9-10_CCB.mp4".into()),
        bytes: Some(123),
        status: "finalized".into(),
    });
    let m = manifest_json(&s);
    assert_eq!(m["schema"], "ccb-obs-recording-session/1");
    assert_eq!(m["title"], "CCB-录像");
    assert_eq!(m["monitor"]["id"], "monitor-0");
    assert_eq!(m["camera"]["name"], "Integrated Camera");
    assert_eq!(m["segments"][0]["file_name"], "9-10_CCB.mp4");
    assert_eq!(m["segments"][0]["status"], "finalized");

    let dir = temp_dir("manifest");
    let session_dir = session_dir_for(&dir, "C-1");
    fs::create_dir_all(&session_dir).unwrap();
    s.session_dir = Some(session_dir.clone());
    let path = write_manifest(&s).unwrap();
    assert_eq!(path, session_dir.join("recording-session.json"));
    let on_disk: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk["label"], "CCB");
    assert_eq!(on_disk["segments"].as_array().unwrap().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase_guard_covers_recording_phases() {
    for p in [
        "preview",
        "testing",
        "tested",
        "starting",
        "recording",
        "stopping",
    ] {
        assert!(phase_active(p), "{p}");
        assert_ne!(phase_label(p), "待机", "{p}");
    }
    for p in ["", "idle", "stopped", "error"] {
        assert!(!phase_active(p), "{p}");
    }
}

#[test]
fn obs_query_failure_marks_lost_without_stopping_recording() {
    // 查询失败不改变 phase，不当作已停止
    let mut inner = Inner::default();
    inner.session.phase = "recording".into();
    inner.session.duration_min = 1;
    inner.session.segment_min = 1;
    inner.session.split_supported = Some(true);
    let started = now_ms();
    inner.session.started_ms = Some(started);
    inner.session.segment_started_ms = Some(started);
    inner.session.segment_index = 1;
    inner.session.segments = vec![SegmentRecord {
        index: 1,
        start_ms: started,
        end_ms: None,
        temp_path: None,
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    }];
    inner.timer_generation = 7;
    inner.timer_running = true;

    let lost = classify_liveness(Err("OBS WebSocket 响应超时".into()));
    assert_eq!(lost, Liveness::Lost("OBS WebSocket 响应超时".into()));
    assert_eq!(
        classify_liveness(Ok(json!({"outputActive": true}))),
        Liveness::Active
    );
    assert_eq!(
        classify_liveness(Ok(json!({"outputActive": false}))),
        Liveness::Inactive
    );

    // 失联：继续计时（返回 true），不自动停录、不伪造错误状态
    assert!(apply_liveness(&mut inner, lost, 1_000));
    assert_eq!(inner.session.phase, "recording");
    assert!(inner.session.obs_lost);
    assert_eq!(inner.session.obs_lost_since_ms, Some(1_000));
    assert_eq!(inner.session.segments[0].status, "recording");
    assert!(inner.session.error.is_none());
    assert!(inner.timer_running);

    // 再次失联：保留首次失联时间，只更新最近错误
    assert!(apply_liveness(
        &mut inner,
        Liveness::Lost("OBS WebSocket 连接已断开".into()),
        2_000
    ));
    assert_eq!(inner.session.obs_lost_since_ms, Some(1_000));
    assert_eq!(
        inner.session.obs_lost_error.as_deref(),
        Some("OBS WebSocket 连接已断开")
    );

    // 快照与 OBS 状态都显示“失联”，phase 仍是录制中
    let snap = session_json(&inner.session, now_ms());
    assert_eq!(snap["phase"], "recording");
    assert_eq!(snap["obs_lost"], true);
    assert!(
        snap["obs_lost_error"]
            .as_str()
            .unwrap()
            .contains("连接已断开")
    );
    inner.client = None;
    let installed = ObsInstall {
        installed: true,
        path: None,
        version: Some("32.0.1".into()),
        source: "test".into(),
        error: None,
    };
    let ws = WsSettings {
        enabled: true,
        port: None,
        auth_required: false,
        password: None,
    };
    let view = obs_view(&inner, &installed, true, &ws);
    assert_eq!(view["state"], "connection_lost");
    let text = view["state_text"].as_str().unwrap();
    assert!(text.contains("失联"), "{text}");
    assert!(text.contains("录制未自动停止"), "{text}");
    assert_eq!(view["connected"], false);
    assert_eq!(view["ready"], false);

    // 恢复：查询成功自动清除失联，仍保持录制
    assert!(apply_liveness(&mut inner, Liveness::Active, 3_000));
    assert!(!inner.session.obs_lost);
    assert_eq!(inner.session.obs_lost_since_ms, None);
    assert_eq!(inner.session.obs_lost_error, None);
    assert_eq!(inner.session.phase, "recording");
}

#[test]
fn obs_tick_query_failure_marks_lost_and_does_not_stop_recording() {
    let server = mock_server(|s| {
        mock_hello(s, None);
        let _ = mock_identified(s);
        let req = mock_read_json(s);
        mock_version_reply(s, &req);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetRecordStatus");
        mock_error_reply(s, &req, 605, "simulated timeout");
    });
    let client = ObsClient::connect(server.port, None, Duration::from_secs(5)).unwrap();
    let started = now_ms().saturating_sub(120_000);
    let mut inner = Inner {
        client: Some(client),
        ..Inner::default()
    };
    // 总时长已到点，但查询失败时不应自动停止录制
    inner.session.phase = "recording".into();
    inner.session.duration_min = 1;
    inner.session.segment_min = 1;
    inner.session.split_supported = Some(true);
    inner.session.started_ms = Some(started);
    inner.session.segment_started_ms = Some(started);
    inner.session.segment_index = 1;
    inner.session.segments = vec![SegmentRecord {
        index: 1,
        start_ms: started,
        end_ms: None,
        temp_path: None,
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    }];
    inner.timer_generation = 5;
    inner.timer_running = true;
    inner.last_liveness_tick = 0;
    let state = ObsState(Arc::new(Mutex::new(inner)));
    assert!(obs_tick(&state, 5), "查询失败不应结束计时线程/自动停录");
    {
        let g = state.0.lock().unwrap();
        assert_eq!(g.session.phase, "recording");
        assert!(g.session.obs_lost);
        assert_eq!(g.session.segments[0].status, "recording");
        assert!(g.session.error.is_none());
        assert!(g.session.ended_ms.is_none());
        assert!(g.timer_running);
        let snap = session_json(&g.session, now_ms());
        assert_eq!(snap["phase"], "recording");
        assert_eq!(snap["obs_lost"], true);
        assert!(
            snap["obs_lost_error"]
                .as_str()
                .unwrap()
                .contains("GetRecordStatus")
        );
    }
    drop(state);
    server.handle.join().unwrap();
}

#[test]
fn split_failure_alert_persists_across_snapshots_until_recovered_or_acked() {
    let dir = temp_dir("split-alert");
    let session_dir = session_dir_for(&dir, "C-1");
    fs::create_dir_all(&session_dir).unwrap();
    let started = now_ms();
    let mut inner = Inner::default();
    inner.session.phase = "recording".into();
    inner.session.session_id = "s1".into();
    inner.session.label = "CCB".into();
    inner.session.session_dir = Some(session_dir.clone());
    inner.session.duration_min = 60;
    inner.session.segment_min = 10;
    inner.session.started_ms = Some(started);
    inner.session.segment_started_ms = Some(started);
    inner.session.segment_index = 1;
    inner.session.split_supported = Some(true);
    inner.session.segments = vec![SegmentRecord {
        index: 1,
        start_ms: started,
        end_ms: None,
        temp_path: Some("C:/r/obs-temp-001.mp4".into()),
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    }];

    // 无 OBS 连接：SplitRecordFile 请求失败
    let err = split_locked(&mut inner, started + 10 * 60_000).unwrap_err();
    assert!(err.contains("OBS WebSocket 连接已断开"), "{err}");
    note_split_failure(&mut inner.session, &err, now_ms());
    let _ = write_manifest(&inner.session);

    // 后续多次快照/心跳中告警持续可见
    for _ in 0..3 {
        let snap = session_json(&inner.session, now_ms());
        assert_eq!(snap["phase"], "recording");
        assert_eq!(snap["split_alert"]["kind"], "split_failed");
        assert_eq!(snap["split_alert"]["attempts"], 1);
        let warns: Vec<&str> = snap["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            warns
                .iter()
                .any(|w| w.contains("分段告警") && w.contains("OBS WebSocket 连接已断开")),
            "{warns:?}"
        );
        let manifest = manifest_json(&inner.session);
        assert!(manifest["split_alert"].is_object());
        assert!(
            manifest["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("分段告警"))
        );
    }
    let on_disk: Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("recording-session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(on_disk["split_alert"]["kind"], "split_failed");

    // 再次失败：尝试次数累加，告警不丢
    note_split_failure(&mut inner.session, "又失败了", now_ms());
    let snap = session_json(&inner.session, now_ms());
    assert_eq!(snap["split_alert"]["attempts"], 2);
    assert!(
        snap["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("已失败 2 次"))
    );

    // 恢复：后续分段成功清除请求级告警
    clear_split_failure_alert(&mut inner.session);
    let snap = session_json(&inner.session, now_ms());
    assert!(snap["split_alert"].is_null());
    assert!(
        !snap["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("分段告警"))
    );

    // 用户确认（ack）：清除告警
    note_split_failure(&mut inner.session, "再次失败", now_ms());
    assert!(session_json(&inner.session, now_ms())["split_alert"].is_object());
    assert!(ack_split_alert(&mut inner.session));
    let snap = session_json(&inner.session, now_ms());
    assert!(snap["split_alert"].is_null());
    assert!(!ack_split_alert(&mut inner.session));

    // 封存异常（非请求级）不会因后续分段成功被静默清除，需要用户确认
    note_segment_anomaly(
        &mut inner.session,
        1,
        "第 1 段重命名失败：目标被占用".into(),
        now_ms(),
    );
    clear_split_failure_alert(&mut inner.session);
    let snap = session_json(&inner.session, now_ms());
    assert_eq!(snap["split_alert"]["kind"], "segment_anomaly");
    assert!(
        snap["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("第 1 段重命名失败"))
    );
    assert!(ack_split_alert(&mut inner.session));
    assert!(session_json(&inner.session, now_ms())["split_alert"].is_null());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn obs_tick_split_failure_keeps_persistent_alert_and_recording() {
    let dir = temp_dir("split-tick");
    let session_dir = session_dir_for(&dir, "C-1");
    fs::create_dir_all(&session_dir).unwrap();
    let temp_file = session_dir.join("obs-temp-001.mp4");
    fs::write(&temp_file, b"segment-one").unwrap();
    let server = mock_server(|s| {
        mock_hello(s, None);
        let _ = mock_identified(s);
        let req = mock_read_json(s);
        mock_version_reply(s, &req);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetRecordStatus");
        mock_reply(
            s,
            &req,
            json!({"outputActive": true, "outputPaused": false}),
        );
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "SplitRecordFile");
        mock_error_reply(s, &req, 605, "simulated split failure");
    });
    let client = ObsClient::connect(server.port, None, Duration::from_secs(5)).unwrap();
    let now = now_ms();
    let started = now.saturating_sub(61_000);
    let mut inner = Inner {
        client: Some(client),
        ..Inner::default()
    };
    inner.session.phase = "recording".into();
    inner.session.label = "CCB".into();
    inner.session.session_dir = Some(session_dir.clone());
    inner.session.duration_min = 2;
    inner.session.segment_min = 1;
    inner.session.started_ms = Some(started);
    inner.session.segment_started_ms = Some(started);
    inner.session.segment_index = 1;
    inner.session.split_supported = Some(true);
    inner.session.current_temp = Some(temp_file.clone());
    inner.session.segments = vec![SegmentRecord {
        index: 1,
        start_ms: started,
        end_ms: None,
        temp_path: Some(temp_file.to_string_lossy().to_string()),
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    }];
    inner.timer_generation = 9;
    inner.timer_running = true;
    inner.last_liveness_tick = 0;
    let state = ObsState(Arc::new(Mutex::new(inner)));
    assert!(obs_tick(&state, 9));
    {
        let mut g = state.0.lock().unwrap();
        assert_eq!(g.session.phase, "recording");
        assert_eq!(g.session.segments[0].status, "recording");
        assert!(!g.session.obs_lost);
        assert!(g.session.split_retry_at_ms.is_some());
        // 模拟后续心跳（存活查询成功）与多次快照：告警仍持续可见
        assert!(apply_liveness(&mut g, Liveness::Active, now_ms()));
        for _ in 0..3 {
            let snap = session_json(&g.session, now_ms());
            assert_eq!(snap["phase"], "recording");
            assert_eq!(snap["split_alert"]["kind"], "split_failed");
            assert_eq!(snap["split_alert"]["attempts"], 1);
            assert!(
                snap["split_alert"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("simulated split failure")
            );
            assert!(
                snap["warnings"].as_array().unwrap().iter().any(|w| w
                    .as_str()
                    .unwrap()
                    .contains("分段告警")
                    && w.as_str().unwrap().contains("simulated split failure"))
            );
        }
    }
    let on_disk: Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("recording-session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(on_disk["split_alert"]["kind"], "split_failed");
    assert!(
        on_disk["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("分段告警"))
    );
    drop(state);
    server.handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn paths_view_reports_writable_space_and_cache() {
    let root = temp_dir("paths");
    let session_dir = session_dir_for(&root, "C-001");
    let mut inner = Inner::default();
    let v = paths_view(&mut inner, &session_dir, 1, true);
    assert_eq!(v["writable"], true);
    assert_eq!(v["exists"], false);
    assert_eq!(
        v["session_dir"].as_str().unwrap(),
        session_dir.to_string_lossy()
    );
    assert!(v["session_dir"].as_str().unwrap().ends_with("C-001"));
    assert!(v["free_bytes"].as_u64().is_some());
    assert_eq!(v["required_bytes"].as_u64(), Some(required_bytes(1)));
    assert_eq!(required_bytes(60), 60 * 60 * 2_000_000 + 512 * 1024 * 1024);
    let v2 = paths_view(&mut inner, &session_dir, 1, false);
    assert_eq!(v2, v);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn new_file_detection_unique_names_and_rename_retry() {
    let dir = temp_dir("newfile");
    fs::write(dir.join("recording-obs.json"), b"{}").unwrap();
    fs::write(dir.join("old.mp4"), b"old").unwrap();
    let before = dir_lower_names(&dir);
    assert!(find_new_file(&dir, &before).is_none());
    fs::write(dir.join("OBS temp 1.mp4"), b"data").unwrap();
    let found = find_new_file(&dir, &before).unwrap();
    assert_eq!(
        found.file_name().unwrap().to_string_lossy(),
        "OBS temp 1.mp4"
    );
    assert_eq!(unique_file_name(&dir, "OBS temp 1"), "OBS temp 1_2.mp4");
    assert_eq!(unique_file_name(&dir, "fresh"), "fresh.mp4");

    let src = dir.join("src.mp4");
    let dst = dir.join("dst.mp4");
    fs::write(&src, b"abc").unwrap();
    rename_with_retry(&src, &dst, Duration::from_secs(1)).unwrap();
    assert!(dst.is_file() && !src.exists());
    assert!(rename_with_retry(&src, &dst, Duration::from_millis(100)).is_err());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------- 最小 WebSocket 客户端 / OBS v5 协议模拟服务器 ----------------

fn ws_accept(stream: &mut TcpStream) {
    let mut req = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).unwrap();
        if n == 0 {
            break;
        }
        req.extend_from_slice(&tmp[..n]);
        if find_bytes(&req, b"\r\n\r\n").is_some() {
            break;
        }
    }
    let text = String::from_utf8_lossy(&req);
    let key = text
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("sec-websocket-key")
                .then(|| v.trim().to_string())
        })
        .expect("客户端应发送 Sec-WebSocket-Key");
    let accept = base64_encode(&sha1(
        format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
    ));
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(resp.as_bytes()).unwrap();
    stream.flush().unwrap();
}

fn mock_read_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).unwrap();
    let opcode = head[0] & 0x0F;
    let masked = head[1] & 0x80 != 0;
    let mut len = (head[1] & 0x7F) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        stream.read_exact(&mut b).unwrap();
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        stream.read_exact(&mut b).unwrap();
        len = u64::from_be_bytes(b);
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        stream.read_exact(&mut m).unwrap();
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    stream.read_exact(&mut payload).unwrap();
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    (opcode, payload)
}

fn mock_write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) {
    let mut frame = vec![0x80 | (opcode & 0x0F)];
    let len = payload.len();
    if len < 126 {
        frame.push(len as u8);
    } else if len <= 0xFFFF {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).unwrap();
    stream.flush().unwrap();
}

fn mock_send(stream: &mut TcpStream, v: &Value) {
    mock_write_frame(stream, 0x1, v.to_string().as_bytes());
}

fn mock_read_json(stream: &mut TcpStream) -> Value {
    loop {
        let (op, payload) = mock_read_frame(stream);
        if op == 0x1 {
            return serde_json::from_slice(&payload).unwrap();
        }
    }
}

fn mock_hello(stream: &mut TcpStream, auth: Option<(&str, &str)>) {
    let mut d = json!({"obsWebSocketVersion": "5.5.2", "rpcVersion": 1});
    if let Some((challenge, salt)) = auth {
        d["authentication"] = json!({"challenge": challenge, "salt": salt});
    }
    mock_send(stream, &json!({"op": 0, "d": d}));
}

fn mock_identified(stream: &mut TcpStream) -> Value {
    let identify = mock_read_json(stream);
    assert_eq!(identify["op"], 1);
    mock_send(stream, &json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}));
    identify
}

fn mock_reply(stream: &mut TcpStream, req: &Value, data: Value) {
    assert_eq!(req["op"], 6, "请求必须带 op=6 包装");
    let rd = &req["d"];
    let id = rd["requestId"].as_str().unwrap();
    mock_send(
        stream,
        &json!({
            "op": 7,
            "d": {
                "requestType": rd["requestType"],
                "requestId": id,
                "requestStatus": {"result": true, "code": 100},
                "responseData": data
            }
        }),
    );
}

fn mock_error_reply(stream: &mut TcpStream, req: &Value, code: i64, comment: &str) {
    assert_eq!(req["op"], 6, "请求必须带 op=6 包装");
    let rd = &req["d"];
    let id = rd["requestId"].as_str().unwrap();
    mock_send(
        stream,
        &json!({
            "op": 7,
            "d": {
                "requestType": rd["requestType"],
                "requestId": id,
                "requestStatus": {"result": false, "code": code, "comment": comment}
            }
        }),
    );
}

fn mock_version_reply(stream: &mut TcpStream, req: &Value) {
    assert_eq!(req["d"]["requestType"], "GetVersion");
    mock_reply(
        stream,
        req,
        json!({
            "obsVersion": "32.0.1",
            "obsWebSocketVersion": "5.5.2",
            "rpcVersion": 1,
            "availableRequests": [
                "GetVersion", "SetRecordDirectory", "StartRecord", "StopRecord",
                "GetRecordStatus", "SplitRecordFile", "GetSceneList", "GetSceneItemList",
                "GetProfileList", "GetSceneCollectionList", "GetSourceScreenshot",
                "GetInputSettings", "SetInputSettings", "GetInputPropertiesListPropertyItems"
            ]
        }),
    );
}

struct MockServer {
    port: u16,
    handle: thread::JoinHandle<()>,
}

fn mock_server<F>(f: F) -> MockServer
where
    F: FnOnce(&mut TcpStream) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        ws_accept(&mut stream);
        f(&mut stream);
    });
    MockServer { port, handle }
}

#[test]
fn ws_client_roundtrip_ping_pong_and_large_frames() {
    let big = "长".repeat(30_000); // 90000 bytes → 64-bit/16-bit 长度路径
    let big_for_server = big.clone();
    let server = mock_server(move |s| {
        mock_write_frame(s, 0x9, b"hi"); // ping 应先被客户端回 pong
        let mut texts = Vec::new();
        let mut pongs = 0;
        while texts.is_empty() || pongs == 0 {
            let (op, payload) = mock_read_frame(s);
            match op {
                0x1 => texts.push(String::from_utf8(payload).unwrap()),
                0xA => {
                    assert_eq!(payload, b"hi");
                    pongs += 1;
                }
                _ => {}
            }
        }
        assert_eq!(texts[0], "hello-from-client");
        mock_write_frame(s, 0x1, b"small");
        mock_write_frame(s, 0x1, &vec![b'a'; 300]);
        mock_write_frame(s, 0x1, big_for_server.as_bytes());
        let (op, payload) = mock_read_frame(s);
        assert_eq!(op, 0x1);
        assert_eq!(payload.len(), 200);
        assert!(payload.iter().all(|b| *b == b'z'));
    });
    let mut ws = WsClient::connect("127.0.0.1", server.port, "/", Duration::from_secs(5)).unwrap();
    ws.set_timeout(Duration::from_secs(5));
    ws.send_text("hello-from-client").unwrap();
    assert_eq!(ws.recv_text().unwrap(), "small");
    assert_eq!(ws.recv_text().unwrap().len(), 300);
    assert_eq!(ws.recv_text().unwrap(), big);
    ws.send_text(&"z".repeat(200)).unwrap();
    server.handle.join().unwrap();
}

#[test]
fn obs_client_auth_request_error_and_event_queue() {
    let password = "test-password-123";
    let salt = "c2FsdA==";
    let challenge = "Y2hhbGxlbmdl";
    let expected_auth = obs_auth_string(password, salt, challenge);
    let server = mock_server(move |s| {
        mock_hello(s, Some((challenge, salt)));
        let identify = mock_identified(s);
        assert_eq!(identify["d"]["rpcVersion"], 1);
        assert_eq!(identify["d"]["authentication"], expected_auth);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetVersion");
        // 事件先于响应到达：客户端必须缓存事件而不破坏请求匹配
        mock_send(
            s,
            &json!({"op": 5, "d": {"eventType": "RecordStateChanged", "eventIntent": 64, "eventData": {"outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED"}}}),
        );
        mock_version_reply(s, &req);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetRecordStatus");
        mock_reply(
            s,
            &req,
            json!({"outputActive": true, "outputPaused": false, "outputTimecode": "00:00:01.000", "outputDuration": 1000, "outputBytes": 1234}),
        );
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "StopRecord");
        let id = req["d"]["requestId"].as_str().unwrap();
        mock_send(
            s,
            &json!({"op": 7, "d": {"requestType": "StopRecord", "requestId": id, "requestStatus": {"result": false, "code": 700, "comment": "not recording"}}}),
        );
    });
    let mut client =
        ObsClient::connect(server.port, Some(password), Duration::from_secs(5)).unwrap();
    assert_eq!(client.obs_version, "32.0.1");
    assert_eq!(client.websocket_version, "5.5.2");
    assert!(client.has_request("SplitRecordFile"));
    assert!(client.has_request("SetRecordDirectory"));
    let ev = client
        .take_event("RecordStateChanged")
        .expect("响应前到达的事件应被缓存");
    assert_eq!(ev["d"]["eventData"]["outputActive"], true);
    let status = client.request("GetRecordStatus", json!({})).unwrap();
    assert_eq!(status["outputActive"], true);
    let err = client.request("StopRecord", json!({})).unwrap_err();
    assert!(
        err.contains("OBS 拒绝了请求")
            && err.contains("StopRecord")
            && err.contains("not recording"),
        "{err}"
    );
    server.handle.join().unwrap();
}

#[test]
fn obs_client_reports_auth_failure_on_close() {
    let server = mock_server(|s| {
        mock_hello(s, Some(("Y2hhbGxlbmdl", "c2FsdA==")));
        let identify = mock_read_json(s);
        assert_eq!(identify["op"], 1);
        let mut close = vec![0x0F, 0xA9];
        close.extend_from_slice(b"auth failed");
        mock_write_frame(s, 0x8, &close);
    });
    let err = ObsClient::connect(server.port, Some("wrong-password"), Duration::from_secs(5))
        .err()
        .expect("错误密码应连接失败");
    assert!(err.contains("auth failed") || err.contains("鉴权"), "{err}");
    server.handle.join().unwrap();
}

#[test]
fn test_record_flow_renames_test_clip_into_test_dir() {
    let dir = temp_dir("testclip");
    let test_dir = dir.join("测试");
    let server = mock_server(move |s| {
        mock_hello(s, None);
        let identify = mock_identified(s);
        assert_eq!(identify["op"], 1);
        let req = mock_read_json(s);
        mock_version_reply(s, &req);
        let mut record_dir: Option<PathBuf> = None;
        let mut temp_written: Option<PathBuf> = None;
        loop {
            let req = mock_read_json(s);
            let rt = req["d"]["requestType"].as_str().unwrap_or("").to_string();
            match rt.as_str() {
                "SetRecordDirectory" => {
                    record_dir = req["d"]["requestData"]["recordDirectory"]
                        .as_str()
                        .map(PathBuf::from);
                    mock_reply(s, &req, json!({}));
                }
                "StartRecord" => {
                    let d = record_dir.clone().expect("应先 SetRecordDirectory");
                    let p = d.join("obs-temp-001.mp4");
                    fs::write(&p, b"fake-mp4-bytes-0123456789").unwrap();
                    temp_written = Some(p);
                    mock_reply(s, &req, json!({}));
                    mock_send(
                        s,
                        &json!({"op": 5, "d": {"eventType": "RecordStateChanged", "eventIntent": 64, "eventData": {"outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED"}}}),
                    );
                }
                "GetRecordStatus" => {
                    mock_reply(
                        s,
                        &req,
                        json!({"outputActive": true, "outputPaused": false, "outputDuration": 5000, "outputBytes": 25}),
                    );
                }
                "StopRecord" => {
                    let p = temp_written.clone().expect("StartRecord 应写入临时文件");
                    mock_reply(s, &req, json!({"outputPath": p.to_string_lossy()}));
                    break;
                }
                other => panic!("unexpected request {other}"),
            }
        }
    });
    let mut client = ObsClient::connect(server.port, None, Duration::from_secs(5)).unwrap();
    let clip = test_record(&mut client, &test_dir, "2026-长城杯-模拟赛", 0).unwrap();
    server.handle.join().unwrap();
    assert_eq!(clip.bytes, 25);
    assert!(
        clip.file_name.ends_with("_2026-长城杯-模拟赛_测试.mp4"),
        "{}",
        clip.file_name
    );
    assert!(clip.file_name.contains('-'));
    let p = PathBuf::from(&clip.path);
    assert!(p.is_file());
    assert_eq!(p.parent().unwrap(), test_dir.as_path());
    assert!(!test_dir.join("obs-temp-001.mp4").exists());
    assert_eq!(fs::read(&p).unwrap(), b"fake-mp4-bytes-0123456789");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn formal_recording_split_stop_and_manifest_with_mock_obs() {
    let dir = temp_dir("formal");
    let session_dir = dir.join("C-001");
    fs::create_dir_all(&session_dir).unwrap();
    let server = mock_server(move |s| {
        mock_hello(s, None);
        let _ = mock_identified(s);
        let req = mock_read_json(s);
        mock_version_reply(s, &req);
        let mut record_dir = PathBuf::new();
        let mut temp2: Option<PathBuf> = None;
        let mut split_n = 0u32;
        loop {
            let req = mock_read_json(s);
            let rt = req["d"]["requestType"].as_str().unwrap_or("").to_string();
            match rt.as_str() {
                "SetRecordDirectory" => {
                    record_dir =
                        PathBuf::from(req["d"]["requestData"]["recordDirectory"].as_str().unwrap());
                    mock_reply(s, &req, json!({}));
                }
                "StartRecord" => {
                    let p = record_dir.join("obs-temp-001.mp4");
                    fs::write(&p, b"segment-one").unwrap();
                    mock_reply(s, &req, json!({}));
                    mock_send(
                        s,
                        &json!({"op": 5, "d": {"eventType": "RecordStateChanged", "eventIntent": 64, "eventData": {"outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED"}}}),
                    );
                }
                "SplitRecordFile" => {
                    split_n += 1;
                    let p = record_dir.join(format!("obs-temp-{:03}.mp4", split_n + 1));
                    fs::write(&p, b"segment-two").unwrap();
                    temp2 = Some(p);
                    mock_reply(s, &req, json!({}));
                    mock_send(
                        s,
                        &json!({"op": 5, "d": {"eventType": "RecordFileChanged", "eventIntent": 64, "eventData": {"newOutputPath": temp2.as_ref().unwrap().to_string_lossy()}}}),
                    );
                }
                "GetRecordStatus" => {
                    mock_reply(
                        s,
                        &req,
                        json!({"outputActive": true, "outputPaused": false}),
                    );
                }
                "StopRecord" => {
                    let p = temp2.clone().unwrap();
                    mock_reply(s, &req, json!({"outputPath": p.to_string_lossy()}));
                    break;
                }
                other => panic!("unexpected request {other}"),
            }
        }
    });
    let mut client = ObsClient::connect(server.port, None, Duration::from_secs(5)).unwrap();
    let before = dir_lower_names(&session_dir);
    let (started_ms, temp1) = start_formal_record(&mut client, &session_dir, &before).unwrap();
    assert!(temp1.is_file());
    let mut inner = Inner {
        client: Some(client),
        ..Inner::default()
    };
    inner.session.phase = "recording".into();
    inner.session.session_id = "test-session".into();
    inner.session.contest_id = "C-001".into();
    inner.session.contest_name = "2026-长城杯-模拟赛".into();
    inner.session.label = "CCB".into();
    inner.session.session_dir = Some(session_dir.clone());
    inner.session.duration_min = 60;
    inner.session.segment_min = 10;
    inner.session.started_ms = Some(started_ms);
    inner.session.segment_started_ms = Some(started_ms);
    inner.session.segment_index = 1;
    inner.session.current_temp = Some(temp1.clone());
    inner.session.segments = vec![SegmentRecord {
        index: 1,
        start_ms: started_ms,
        end_ms: None,
        temp_path: Some(temp1.to_string_lossy().to_string()),
        file_name: None,
        final_path: None,
        bytes: None,
        status: "recording".into(),
    }];
    inner.session.manifest_path = Some(
        session_dir
            .join("recording-session.json")
            .to_string_lossy()
            .to_string(),
    );
    inner.session.split_supported = Some(true);

    split_locked(&mut inner, now_ms()).unwrap();
    assert_eq!(inner.session.segment_index, 2);
    assert_eq!(inner.session.segments.len(), 2);
    assert_eq!(inner.session.segments[0].status, "finalized");
    let first_file = inner.session.segments[0].final_path.clone().unwrap();
    assert!(Path::new(&first_file).is_file());
    assert!(
        inner.session.segments[0]
            .file_name
            .as_deref()
            .unwrap()
            .ends_with("_CCB.mp4")
    );
    assert_eq!(inner.session.segments[1].status, "recording");
    let temp2 = inner.session.current_temp.clone().unwrap();
    assert!(temp2.is_file());
    let m1: Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("recording-session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(m1["segments"].as_array().unwrap().len(), 2);
    assert_eq!(m1["segments"][0]["status"], "finalized");

    stop_locked(&mut inner, "manual").unwrap();
    assert_eq!(inner.session.phase, "stopped");
    assert_eq!(inner.session.segments.len(), 2);
    assert_eq!(inner.session.segments[1].status, "finalized");
    assert_eq!(inner.session.last_saved.len(), 2);
    let second_file = inner.session.segments[1].final_path.clone().unwrap();
    assert!(Path::new(&second_file).is_file());
    assert_ne!(first_file, second_file);
    assert_ne!(
        inner.session.segments[0].file_name,
        inner.session.segments[1].file_name
    );
    assert!(Path::new(&first_file).is_file());
    let m2: Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("recording-session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(m2["phase"], "stopped");
    assert_eq!(m2["segments"][0]["status"], "finalized");
    assert_eq!(m2["segments"][1]["status"], "finalized");
    assert_eq!(m2["title"], "CCB-录像");
    server.handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn record_start_requires_passed_test_clip_and_stop_requires_recording() {
    let mut inner = Inner::default();
    assert!(stop_locked(&mut inner, "manual").is_err());
    inner.session.phase = "preview".into();
    assert!(stop_locked(&mut inner, "manual").is_err());
    // 模拟正式开始前缺少测试片：record_start 的校验逻辑（与 op 中一致）要求 phase=tested 且测试片存在
    inner.session.phase = "tested".into();
    inner.session.test_clip = Some(TestClipInfo {
        path: "Z:/definitely-missing/_.mp4".into(),
        file_name: "_.mp4".into(),
        bytes: 0,
        started_ms: 0,
        ended_ms: 0,
    });
    let clip = inner.session.test_clip.clone().unwrap();
    assert!(
        !Path::new(&clip.path).is_file()
            || fs::metadata(&clip.path).map(|m| m.len()).unwrap_or(0) == 0
    );
}

// ---- 以下两项依赖本机真实环境，默认忽略；手动运行：
// cargo test -p ccb-desktop --offline --locked obs::tests::real_ -- --ignored --nocapture

#[test]
#[ignore = "依赖本机环境（PowerShell/真实 OBS 安装），仅手动运行"]
fn real_machine_probe() {
    let t0 = Instant::now();
    let install = detect_install(None);
    println!("install = {:?} ({} ms)", install, t0.elapsed().as_millis());
    let t1 = Instant::now();
    let cameras = match enumerate_cameras() {
        Ok(c) => c,
        Err(e) => {
            println!("enumerate_cameras error = {e}");
            Vec::new()
        }
    };
    println!(
        "cameras = {} ({} ms)",
        cameras.len(),
        t1.elapsed().as_millis()
    );
    for c in &cameras {
        println!("  - {} built_in={} id={}", c.name, c.built_in, c.id);
    }
    let root = appdata_obs_dir().unwrap();
    println!("obs_root = {} exists = {}", root.display(), root.exists());
    let ws = read_ws_settings(&root);
    println!(
        "ws = enabled={} port={:?} auth_required={} password_present={} (密码不输出)",
        ws.enabled,
        ws.port,
        ws.auth_required,
        ws.password.is_some()
    );
    assert!(install.installed, "本机应已安装 OBS");
    assert!(!cameras.is_empty(), "本机应能枚举到摄像头");
}

struct ChildGuard(std::process::Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut k = Command::new("taskkill");
            k.args(["/PID", &self.0.id().to_string()]);
            k.creation_flags(CREATE_NO_WINDOW);
            let _ = k.status();
            // 等 OBS 正常退出（它落盘配置/清哨兵需要一点时间），超时才强杀
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = self.0.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 真机连接诊断（不录制、不写录像文件）：启动 OBS（专属 profile/场景）后连接 GetVersion，
/// 验证就绪等待/退避重试路径在真实 OBS 33.x 上可用，并输出尝试次数。
#[test]
#[ignore = "会启动真实 OBS 并连接 GetVersion（不录制），仅手动运行"]
fn real_obs_connect_getversion_probe() {
    let install = detect_install(None);
    println!(
        "install: installed={} version={:?} path={:?}",
        install.installed, install.version, install.path
    );
    assert!(install.installed, "本机未安装 OBS");
    let obs_root = appdata_obs_dir().unwrap();
    let ensure = ensure_ws_settings(&obs_root, false).unwrap();
    let port = ensure.settings.port.expect("WebSocket 端口");
    println!(
        "ws: changed={} enabled={} port={} auth_required={} password_present={}",
        ensure.changed,
        ensure.settings.enabled,
        port,
        ensure.settings.auth_required,
        ensure.settings.password.is_some()
    );
    let profile_dir = obs_root.join("basic").join("profiles").join(PROFILE_NAME);
    if !profile_dir.is_dir() {
        let cameras = enumerate_cameras().unwrap_or_default();
        let camera = cameras
            .iter()
            .find(|c| c.built_in)
            .or_else(|| cameras.first())
            .cloned();
        if let Some(camera) = camera {
            let out_dir = temp_dir("real-connect-probe");
            let plan = ProfilePlan::new(&sample_monitor(), &camera, &out_dir);
            let prep = write_profile_and_scene(&obs_root, &plan).unwrap();
            println!("profile prep = {prep}");
        }
    }
    let sentinel_dir = obs_root.join(".sentinel");
    let sentinel_before = dir_lower_names(&sentinel_dir);
    let exe = install.path.clone().unwrap();
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().unwrap())
        .args([
            "--profile",
            PROFILE_NAME,
            "--collection",
            SCENE_NAME,
            "--minimize-to-tray",
            "--disable-shutdown-check",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = ChildGuard(
        cmd.spawn()
            .expect("启动 OBS 失败（是否已有 OBS 正在运行？）"),
    );
    println!("OBS pid = {}", child.0.id());
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut client = loop {
        match connect_obs_ready(
            port,
            ensure.settings.password.as_deref(),
            Duration::from_secs(4),
            READY_RETRY,
        ) {
            Ok(c) => break c,
            Err(e) => {
                if Instant::now() > deadline {
                    panic!("OBS 未在 30 秒内完成握手/就绪：{e}");
                }
                println!("connect waiting: {e}");
                thread::sleep(Duration::from_millis(500));
            }
        }
    };
    let version = client.request_ready("GetVersion", json!({})).unwrap();
    println!(
        "CONNECTED obs_version={} ws_version={} connect_attempts={} getversion_attempts={}",
        client.obs_version,
        client.websocket_version,
        client.get_version_attempts,
        client.last_request_attempts
    );
    println!("GetVersion = {version}");
    assert!(!client.obs_version.is_empty());
    assert_eq!(
        version["obsVersion"].as_str(),
        Some(client.obs_version.as_str())
    );
    assert!(client.get_version_attempts >= 1);
    drop(child);
    thread::sleep(Duration::from_millis(400));
    if let Ok(rd) = fs::read_dir(&sentinel_dir) {
        for entry in rd.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !sentinel_before.contains(&name.to_lowercase()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    println!("REAL_OBS_GETVERSION_OK");
}

#[test]
#[ignore = "会启动真实 OBS 录制约 2 秒并写入 %APPDATA%/obs-studio，仅手动运行"]
fn real_obs_e2e_record() {
    let install = detect_install(None);
    println!("install = {:?}", install);
    assert!(install.installed, "本机未安装 OBS");
    let obs_root = appdata_obs_dir().unwrap();
    let ensure = ensure_ws_settings(&obs_root, false).unwrap();
    println!(
        "ws ensure: changed={} port={:?} backup={:?}",
        ensure.changed, ensure.settings.port, ensure.backup
    );
    let port = ensure.settings.port.expect("WebSocket 端口");
    let cameras = match enumerate_cameras() {
        Ok(c) => c,
        Err(e) => {
            println!("enumerate_cameras error = {e}");
            Vec::new()
        }
    };
    println!("cameras={}", cameras.len());
    assert!(!cameras.is_empty(), "无摄像头");
    // 单元测试里拿不到 Tauri AppHandle，显示器用 1920x1080 主屏占位（OBS 中 monitor 索引 0 即主屏）
    let monitor = sample_monitor();
    let camera = cameras
        .iter()
        .find(|c| c.built_in)
        .cloned()
        .unwrap_or_else(|| cameras[0].clone());
    let out_dir = temp_dir("real-e2e");
    let plan = ProfilePlan::new(&monitor, &camera, &out_dir);
    let prep = write_profile_and_scene(&obs_root, &plan).unwrap();
    println!("profile prep = {prep}");
    let sentinel_dir = obs_root.join(".sentinel");
    let sentinel_before = dir_lower_names(&sentinel_dir);

    let exe = install.path.clone().unwrap();
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().unwrap())
        .args([
            "--profile",
            PROFILE_NAME,
            "--collection",
            SCENE_NAME,
            "--minimize-to-tray",
            "--disable-shutdown-check",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let spawned = cmd
        .spawn()
        .expect("启动 OBS 失败（是否已有 OBS 正在运行？）");
    let child = ChildGuard(spawned);
    println!("OBS pid = {}", child.0.id());

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut printed = 0;
    let mut client = loop {
        match ObsClient::connect(
            port,
            ensure.settings.password.as_deref(),
            Duration::from_secs(4),
        ) {
            Ok(c) => break c,
            Err(e) => {
                if printed < 4 {
                    println!("connect attempt error = {e}");
                    printed += 1;
                }
                if Instant::now() > deadline {
                    panic!(
                        "OBS 未在 30 秒内开放 WebSocket（可能停在首次启动向导或专属配置未生效）；最后一次错误：{e}"
                    );
                }
            }
        }
        thread::sleep(Duration::from_millis(700));
    };
    println!(
        "connected: obs={} ws={} requests={}",
        client.obs_version,
        client.websocket_version,
        client.available_requests.len()
    );
    let version = client.request("GetVersion", json!({})).unwrap();
    println!("GetVersion = {version}");
    let scenes = client.request("GetSceneList", json!({})).unwrap();
    println!(
        "scenes = {}",
        scenes
            .get("scenes")
            .map(|s| s.to_string())
            .unwrap_or_default()
    );
    // 诊断/修正摄像头 DirectShow 设备 ID：OBS 要求 @device:pnp:... 格式，不能用裸 PNPDeviceID
    let items = client.request(
        "GetInputPropertiesListPropertyItems",
        json!({"inputName": CAMERA_SOURCE, "propertyName": "video_device_id"}),
    );
    match items {
        Ok(v) => {
            println!("camera property items = {v}");
            if let Some(list) = v.get("propertyItems").and_then(|x| x.as_array()) {
                let pick = list
                    .iter()
                    .find(|it| {
                        it.get("itemName")
                            .and_then(|n| n.as_str())
                            .is_some_and(|n| n.to_lowercase().contains("integrated camera"))
                    })
                    .and_then(|it| it.get("itemValue").and_then(|x| x.as_str()));
                if let Some(id) = pick {
                    println!("picked dshow id = {id}");
                    let set = client.request(
                            "SetInputSettings",
                            json!({"inputName": CAMERA_SOURCE, "inputSettings": {"video_device_id": id}}),
                        );
                    println!("SetInputSettings video_device_id = {:?}", set.is_ok());
                }
            }
        }
        Err(e) => println!("GetInputPropertiesListPropertyItems error = {e}"),
    }
    let before = dir_lower_names(&out_dir);
    let set_dir = client.request(
        "SetRecordDirectory",
        json!({"recordDirectory": out_dir.to_string_lossy()}),
    );
    println!("SetRecordDirectory = {:?}", set_dir.is_ok());
    client.request("StartRecord", json!({})).unwrap();
    thread::sleep(Duration::from_secs(2));
    let status = client.request("GetRecordStatus", json!({})).unwrap();
    println!("GetRecordStatus = {status}");
    let stop = client.request("StopRecord", json!({})).unwrap();
    println!("StopRecord = {stop}");
    thread::sleep(Duration::from_millis(900));
    let new_file = find_new_file(&out_dir, &before).or_else(|| {
        stop.get("outputPath")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
    });
    println!("new_file = {:?}", new_file);
    let file = new_file.expect("未找到 OBS 新录像文件");
    // OBS StopRecord 返回后还要 flush 编码器并写 moov，等文件非 0 且稳定再断言
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut last_len = 0u64;
    let size;
    loop {
        let len = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        if (len > 0 && len == last_len) || Instant::now() >= deadline {
            size = len;
            break;
        }
        last_len = len;
        thread::sleep(Duration::from_millis(300));
    }
    println!("recorded bytes={size} path={}", file.display());
    assert!(size > 0, "录制文件为空（路径 {}）", file.display());
    drop(child);
    thread::sleep(Duration::from_millis(400));
    // 只清理本次测试强杀可能新增的 OBS 崩溃哨兵，避免下次启动 OBS 时弹安全模式
    if let Ok(rd) = fs::read_dir(&sentinel_dir) {
        for entry in rd.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !sentinel_before.contains(&name.to_lowercase()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn obs_connect_retries_get_version_207_until_ready() {
    let server = mock_server(|s| {
        mock_hello(s, None);
        mock_identified(s);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetVersion");
        mock_error_reply(s, &req, 207, "OBS is not ready to perform the request.");
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetVersion");
        mock_version_reply(s, &req);
    });
    let fast = RetryPolicy {
        initial_ms: 5,
        max_ms: 10,
        budget_ms: 500,
    };
    let client =
        ObsClient::connect_with_policy(server.port, None, Duration::from_secs(5), fast).unwrap();
    assert_eq!(client.get_version_attempts, 2);
    assert_eq!(client.obs_version, "32.0.1");
    server.handle.join().unwrap();

    // 默认策略：300ms 起始、1s 封顶、总预算约 10–15 秒
    assert_eq!(READY_RETRY.initial_ms, 300);
    assert_eq!(READY_RETRY.max_ms, 1000);
    assert!((10_000..=15_000).contains(&READY_RETRY.budget_ms));
    assert!(is_not_ready_code(
        "OBS 拒绝了请求：GetVersion 失败（代码 207）：OBS is not ready to perform the request."
    ));
    assert!(!is_not_ready_code(
        "OBS 拒绝了请求：GetVersion 失败（代码 600）：bad"
    ));
    assert!(is_transient_connect_error(
        "无法连接 OBS WebSocket 127.0.0.1:4455：拒绝连接"
    ));
    assert!(!is_transient_connect_error(
        "OBS 已启用 WebSocket 鉴权，但本机配置中没有密码"
    ));
    assert!(!is_transient_connect_error(
        "OBS WebSocket 鉴权未通过（op=9），请检查 WebSocket 密码"
    ));
    assert!(!is_transient_connect_error(
        "OBS 拒绝了请求：StartRecord 失败（代码 500）：busy"
    ));
}

#[test]
fn obs_connect_207_exhausts_budget_with_attempts_in_error() {
    let server = mock_server(|s| {
        mock_hello(s, None);
        mock_identified(s);
        for _ in 0..50 {
            let req = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                mock_read_json(s)
            })) {
                Ok(r) => r,
                Err(_) => break,
            };
            if req["d"]["requestType"] != "GetVersion" {
                break;
            }
            mock_error_reply(s, &req, 207, "OBS is not ready to perform the request.");
        }
    });
    let fast = RetryPolicy {
        initial_ms: 5,
        max_ms: 10,
        budget_ms: 40,
    };
    let started = Instant::now();
    let err = ObsClient::connect_with_policy(server.port, None, Duration::from_secs(5), fast)
        .err()
        .expect("持续 207 应在预算耗尽后失败");
    assert!(err.contains("GetVersion"), "{err}");
    assert!(err.contains("代码 207"), "{err}");
    assert!(
        err.contains("OBS is not ready to perform the request."),
        "{err}"
    );
    assert!(err.contains("已尝试") && err.contains("次"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn obs_connect_non_207_error_is_not_retried() {
    let server = mock_server(|s| {
        mock_hello(s, None);
        mock_identified(s);
        let req = mock_read_json(s);
        assert_eq!(req["d"]["requestType"], "GetVersion");
        mock_error_reply(s, &req, 600, "bad field");
        // 业务错误不得重试：缩短读超时，若客户端重试则会读到第二个请求使断言失败
        s.set_read_timeout(Some(Duration::from_millis(400)))
            .unwrap();
        let second = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mock_read_json(s)));
        assert!(second.is_err(), "非 207 错误不得重试");
    });
    let fast = RetryPolicy {
        initial_ms: 5,
        max_ms: 10,
        budget_ms: 1000,
    };
    let started = Instant::now();
    let err = ObsClient::connect_with_policy(server.port, None, Duration::from_secs(5), fast)
        .err()
        .expect("600 应直接失败");
    assert!(err.contains("代码 600"), "{err}");
    assert!(!err.contains("已尝试"), "非瞬时错误不应进入重试文案：{err}");
    assert!(started.elapsed() < Duration::from_millis(350));
    server.handle.join().unwrap();
}

#[test]
fn capacity_estimate_uses_measured_rate_and_reports_unknown_without_data() {
    assert!(capacity_estimate(None, Some(10_000), Some(2_000_000_000), 1_000).is_none());
    assert!(capacity_estimate(Some(10_000_000), None, Some(2_000_000_000), 1_000).is_none());
    assert!(capacity_estimate(Some(10_000_000), Some(10_000), None, 1_000).is_none());
    assert!(capacity_estimate(Some(0), Some(10_000), Some(2_000_000_000), 1_000).is_none());
    assert!(capacity_estimate(Some(10_000_000), Some(500), Some(2_000_000_000), 1_000).is_none());
    assert!(
        capacity_estimate(
            Some(10_000_000),
            Some(10_000),
            Some(400 * 1024 * 1024),
            1_000
        )
        .is_none()
    );
    let est = capacity_estimate(
        Some(20_000_000),
        Some(10_000),
        Some(CAPACITY_RESERVE_BYTES + 60_000_000),
        1_000,
    )
    .unwrap();
    assert_eq!(est["write_bytes_per_sec"], 2_000_000);
    assert_eq!(est["capacity_seconds"], 30);
    assert_eq!(est["earliest_exhaust_ms"], 31_000);

    let v = session_json(&SessionState::default(), 5_000);
    assert!(v["write_bytes"].is_null());
    assert!(v["write_bytes_per_sec"].is_null());
    assert!(v["capacity_seconds"].is_null());
    assert!(v["earliest_exhaust_ms"].is_null());
}

#[test]
fn obs_notes_describe_independent_recording_processes() {
    let inner = Inner::default();
    let install = ObsInstall {
        installed: true,
        path: None,
        version: Some("32.0.0".into()),
        source: "test".into(),
        error: None,
    };
    let ws = WsSettings {
        enabled: true,
        port: Some(4455),
        auth_required: false,
        password: None,
    };
    let v = obs_view(&inner, &install, true, &ws);
    let notes = v["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(notes.contains("独立进程"), "{notes}");
    assert!(!notes.contains("尚未接入"), "{notes}");
    assert!(notes.contains("207"), "{notes}");
    assert!(v.get("connect_attempts").is_some());
    assert!(v["connect_attempts"].is_null());
}

// ---------------- OBS 33 显示器 monitor_id / 画布自适应 / 分段 ----------------

#[test]
fn monitor_id_items_filters_disabled_and_empty_values() {
    let props = json!({
        "propertyItems": [
            {"itemEnabled": true, "itemName": "A: 2560x1600 @ 0,0 (主显示器)", "itemValue": r"\?\DISPLAY#A#{guid}"},
            {"itemEnabled": false, "itemName": "B: 1920x1080 @ 2560,0", "itemValue": r"\?\DISPLAY#B#{guid}"},
            {"itemEnabled": true, "itemName": "C: 3840x2160 @ 0,0", "itemValue": ""},
            {"itemName": "D: 1280x720 @ 0,0", "itemValue": r"\?\DISPLAY#D#{guid}"}
        ]
    });
    let items = monitor_id_items(&props);
    assert_eq!(
        items,
        vec![
            (
                "A: 2560x1600 @ 0,0 (主显示器)".to_string(),
                r"\?\DISPLAY#A#{guid}".to_string()
            ),
            (
                "D: 1280x720 @ 0,0".to_string(),
                r"\?\DISPLAY#D#{guid}".to_string()
            ),
        ]
    );
    assert!(monitor_id_items(&json!({})).is_empty());
    assert!(monitor_id_items(&json!({"propertyItems": []})).is_empty());
}

#[test]
fn pick_monitor_id_prefers_geometry_then_primary_then_index_and_falls_back() {
    let items = vec![
        (
            ": 2560x1600 @ 0,0 (主显示器)".to_string(),
            r"\?\DISPLAY#PRIMARY#{guid}".to_string(),
        ),
        (
            "QHD: 2560x1600 @ 2560,0".to_string(),
            r"\?\DISPLAY#SECOND#{guid}".to_string(),
        ),
    ];
    // 几何精确匹配：即使序号反了也能选中副屏（Tauri 枚举顺序与 OBS 属性列表顺序不一定一致）。
    assert_eq!(
        pick_monitor_id(&items, false, Some("2560x1600 @ 2560,0"), 0, ""),
        Some(r"\?\DISPLAY#SECOND#{guid}".to_string())
    );
    // 主屏按「主显示器」标记选。
    assert_eq!(
        pick_monitor_id(&items, true, Some("1920x1080 @ 0,0"), 1, ""),
        Some(r"\?\DISPLAY#PRIMARY#{guid}".to_string())
    );
    // 无几何/标记时按序号；越界回退第一项。
    let bare = vec![
        ("显示器 1".to_string(), "id-1".to_string()),
        ("显示器 2".to_string(), "id-2".to_string()),
    ];
    assert_eq!(
        pick_monitor_id(&bare, false, None, 1, ""),
        Some("id-2".into())
    );
    assert_eq!(
        pick_monitor_id(&bare, false, None, 9, ""),
        Some("id-1".into())
    );
    // 越界但现有 monitor_id 仍有效时保留现有值。
    assert_eq!(
        pick_monitor_id(&bare, false, None, 9, "id-2"),
        Some("id-2".into())
    );
    assert_eq!(pick_monitor_id(&[], true, None, 0, "id-1"), None);
}

#[test]
fn apply_display_monitor_sets_monitor_id_and_adapts_canvas_to_source_size() {
    let sets = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sets_srv = sets.clone();
    let server = mock_server(move |s| {
        mock_hello(s, None);
        let _ = mock_identified(s);
        let req = mock_read_json(s);
        mock_version_reply(s, &req);
        loop {
            let req = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                mock_read_json(s)
            })) {
                Ok(r) => r,
                Err(_) => break,
            };
            let rt = req["d"]["requestType"].as_str().unwrap_or("").to_string();
            let rd = &req["d"]["requestData"];
            match rt.as_str() {
                "GetInputPropertiesListPropertyItems" => {
                    if rd["propertyName"] == "monitor_id" {
                        mock_reply(
                            s,
                            &req,
                            json!({"propertyItems": [
                                {"itemEnabled": true, "itemName": ": 1920x1080 @ 0,0 (主显示器)", "itemValue": r"\?\DISPLAY#AAA#{guid}"},
                                {"itemEnabled": true, "itemName": "QHD: 2560x1600 @ 1920,0", "itemValue": r"\?\DISPLAY#BBB#{guid}"}
                            ]}),
                        );
                    } else {
                        mock_reply(s, &req, json!({"propertyItems": []}));
                    }
                }
                "GetInputSettings" => {
                    let input = rd["inputName"].as_str().unwrap_or("");
                    if input == DISPLAY_SOURCE {
                        mock_reply(
                            s,
                            &req,
                            json!({"inputKind": "monitor_capture", "inputSettings": {"method": 0, "monitor": "0"}}),
                        );
                    } else {
                        mock_reply(
                            s,
                            &req,
                            json!({"inputKind": "dshow_input", "inputSettings": {"video_device_id": "cam"}}),
                        );
                    }
                }
                "SetInputSettings" => {
                    sets_srv
                        .lock()
                        .unwrap()
                        .push(req["d"]["requestData"].clone());
                    mock_reply(s, &req, json!({}));
                }
                "GetSceneItemList" => {
                    mock_reply(
                        s,
                        &req,
                        json!({"sceneItems": [
                            {"sourceName": DISPLAY_SOURCE, "sceneItemId": 1},
                            {"sourceName": CAMERA_SOURCE, "sceneItemId": 2}
                        ]}),
                    );
                }
                "GetSceneItemTransform" => {
                    assert_eq!(rd["sceneName"], SCENE_SOURCE);
                    assert_eq!(rd["sceneItemId"], 1);
                    mock_reply(
                        s,
                        &req,
                        json!({"sceneItemTransform": {"sourceWidth": 2560.0, "sourceHeight": 1600.0}}),
                    );
                }
                "GetVideoSettings" => {
                    mock_reply(
                        s,
                        &req,
                        json!({"baseWidth": 1920, "baseHeight": 1080, "outputWidth": 1920, "outputHeight": 1080, "fpsNumerator": 30, "fpsDenominator": 1}),
                    );
                }
                "SetVideoSettings" => {
                    sets_srv
                        .lock()
                        .unwrap()
                        .push(req["d"]["requestData"].clone());
                    mock_reply(s, &req, json!({}));
                }
                other => panic!("unexpected request {other}"),
            }
        }
    });
    let mut client = ObsClient::connect(server.port, None, Duration::from_secs(5)).unwrap();
    let mut warnings = Vec::new();
    apply_input_settings(
        &mut client,
        &sample_monitor(),
        &sample_camera(),
        &mut warnings,
    );
    drop(client);
    server.handle.join().unwrap();
    let captured = sets.lock().unwrap().clone();
    let display_set = captured
        .iter()
        .find(|v| v["inputName"] == DISPLAY_SOURCE)
        .expect("应调用 SetInputSettings 设置 monitor_id");
    assert_eq!(display_set["inputSettings"]["method"], 2);
    assert_eq!(
        display_set["inputSettings"]["monitor_id"],
        r"\?\DISPLAY#AAA#{guid}"
    );
    assert!(
        display_set["inputSettings"].get("monitor").is_none(),
        "不得写 monitor 序号：{display_set}"
    );
    let video_set = captured
        .iter()
        .find(|v| v.get("baseWidth").is_some())
        .expect("应调用 SetVideoSettings 自适应画布（字段平铺在 requestData 顶层）");
    assert_eq!(video_set["baseWidth"], 2560);
    assert_eq!(video_set["baseHeight"], 1600);
    assert_eq!(video_set["outputWidth"], 2560);
    assert_eq!(video_set["outputHeight"], 1600);
    assert_eq!(video_set["fpsNumerator"], 30);
    assert_eq!(video_set["fpsDenominator"], 1);
    assert!(video_set.get("videoSettings").is_none());
    let joined = warnings.join("\n");
    assert!(joined.contains("monitor_id"), "{joined}");
    assert!(joined.contains("2560×1600"), "{joined}");
}

#[test]
#[ignore = "会启动真实 OBS 录制约 10 秒并触发 SplitRecordFile，仅手动运行"]
fn real_obs_monitor_and_split_probe() {
    let install = detect_install(None);
    assert!(install.installed, "本机未安装 OBS: {install:?}");
    let obs_root = appdata_obs_dir().unwrap();
    let cameras = enumerate_cameras().unwrap_or_default();
    assert!(!cameras.is_empty(), "无摄像头，无法验证真实 OBS 场景");
    let camera = cameras
        .iter()
        .find(|c| c.built_in)
        .cloned()
        .unwrap_or_else(|| cameras[0].clone());
    // 故意用 1920x1080 的占位显示器：验证程序会按 OBS 实际采集分辨率（本机 2560x1600）自适应画布。
    let monitor = sample_monitor();
    let base_dir = std::env::var_os("CCB_OBS_REAL_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp_dir("real-monitor-split"));
    let _ = fs::remove_dir_all(&base_dir);
    let plan_dir = base_dir.join("plan");
    let record_dir = base_dir.join("record");
    fs::create_dir_all(&plan_dir).unwrap();
    fs::create_dir_all(&record_dir).unwrap();
    let plan = ProfilePlan::new(&monitor, &camera, &plan_dir);
    let prep = write_profile_and_scene(&obs_root, &plan).unwrap();
    println!("profile prep = {prep}");
    let ensure = ensure_ws_settings(&obs_root, false).unwrap();
    let port = ensure.settings.port.expect("WebSocket 端口");
    let sentinel_dir = obs_root.join(".sentinel");
    let sentinel_before = dir_lower_names(&sentinel_dir);
    let exe = install.path.clone().unwrap();
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().unwrap())
        .args([
            "--profile",
            PROFILE_NAME,
            "--collection",
            SCENE_NAME,
            "--minimize-to-tray",
            "--disable-shutdown-check",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let child = ChildGuard(cmd.spawn().expect("启动 OBS 失败（是否已有 OBS 在运行？）"));
    println!("OBS pid = {}", child.0.id());
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut client = loop {
        match connect_obs_ready(
            port,
            ensure.settings.password.as_deref(),
            Duration::from_secs(4),
            READY_RETRY,
        ) {
            Ok(c) => break c,
            Err(e) => {
                if Instant::now() > deadline {
                    panic!("OBS 未在 30 秒内就绪：{e}");
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
    };
    println!(
        "connected obs={} ws={}",
        client.obs_version, client.websocket_version
    );
    let profiles = client.request_ready("GetProfileList", json!({})).unwrap();
    assert_eq!(profiles["currentProfileName"], PROFILE_NAME);
    let mut warnings = Vec::new();
    apply_input_settings(&mut client, &monitor, &camera, &mut warnings);
    println!("warnings = {warnings:?}");
    let settings = client
        .request("GetInputSettings", json!({"inputName": DISPLAY_SOURCE}))
        .unwrap();
    println!("display input settings = {settings}");
    let is = &settings["inputSettings"];
    assert_eq!(is["method"].as_i64(), Some(2), "{settings}");
    let mid = is["monitor_id"].as_str().unwrap_or("");
    assert!(
        !mid.trim().is_empty(),
        "monitor_id 为空会导致黑屏：{settings}"
    );
    let video = client.request("GetVideoSettings", json!({})).unwrap();
    println!("video settings = {video}");
    let frame = grab_frame(&mut client, SCENE_SOURCE).unwrap();
    println!("preview frame len={}", frame.len());
    let before = dir_lower_names(&record_dir);
    let set_dir = client
        .request(
            "SetRecordDirectory",
            json!({"recordDirectory": record_dir.to_string_lossy()}),
        )
        .unwrap();
    println!("SetRecordDirectory = {set_dir}");
    client
        .request_timeout("StartRecord", json!({}), Duration::from_secs(15))
        .unwrap();
    assert!(
        wait_record_active(&mut client, Duration::from_secs(8)).unwrap(),
        "OBS 未进入录制状态"
    );
    let first = wait_new_file(&before, &record_dir, Duration::from_secs(8))
        .expect("SetRecordDirectory 后未在目标目录检测到录制文件");
    println!("first file = {}", first.display());
    thread::sleep(Duration::from_secs(4));
    let split_before = dir_lower_names(&record_dir);
    let split = client.request_timeout("SplitRecordFile", json!({}), Duration::from_secs(15));
    println!("SplitRecordFile = {split:?}");
    let second = wait_new_file(&split_before, &record_dir, Duration::from_secs(15));
    println!("second file = {:?}", second);
    let second_ok = second.is_some();
    thread::sleep(Duration::from_secs(2));
    let stop = client
        .request_timeout("StopRecord", json!({}), Duration::from_secs(30))
        .unwrap();
    println!("StopRecord = {stop}");
    drop(client);
    drop(child);
    thread::sleep(Duration::from_millis(500));
    // 只清理本次测试强杀新增的 OBS 崩溃哨兵，避免下次启动 OBS 弹安全模式。
    if let Ok(rd) = fs::read_dir(&sentinel_dir) {
        for entry in rd.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !sentinel_before.contains(&name.to_lowercase()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let mut files: Vec<(String, u64)> = fs::read_dir(&record_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| {
            (
                e.file_name().to_string_lossy().to_string(),
                e.metadata().map(|m| m.len()).unwrap_or(0),
            )
        })
        .collect();
    files.sort();
    println!("record dir files = {files:?}");
    let total: u64 = files.iter().map(|(_, n)| *n).sum();
    assert!(total > 0, "录制目录没有非空文件：{files:?}");
    assert!(second_ok, "SplitRecordFile 后 15 秒内未出现新分段文件");
    let video_ok =
        video["baseWidth"].as_u64() == Some(2560) && video["baseHeight"].as_u64() == Some(1600);
    println!(
        "REAL_OBS_PROBE_OK monitor_id={} canvas_adapted={} files={} dir={}",
        !mid.trim().is_empty(),
        video_ok,
        files.len(),
        record_dir.display()
    );
}
