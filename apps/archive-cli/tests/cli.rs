use serde_json::{Value, json};
use std::{env, fs, process::Command, time::SystemTime};

#[test]
fn offline_contest_roundtrip() {
    let dir = env::temp_dir().join(format!(
        "ccb-cli-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let invoke = |args: &[&str], success: bool| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_ccb-archive-cli"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{args:?} {out:?}");
        serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
    };
    let run = |args: &[&str]| invoke(args, true);
    let fail = |args: &[&str]| assert!(invoke(args, false)["error"].is_string());
    fs::write(dir.join("记录.txt"), "secret_body_do_not_render").unwrap();
    fs::write(dir.join("空"), "").unwrap();
    run(&["init", "工作 区"]);
    run(&["contest", "工作 区", "cc", "测试 & 核验"]);
    run(&[
        "task",
        "工作 区",
        "cc",
        "a",
        "资料",
        "<script>alert(1)</script>",
    ]);
    let row = &run(&["list", "工作 区"])[0];
    let task = dir.join("工作 区").join(row["path"].as_str().unwrap());
    assert!(task.join("task.json").is_file(), "{task:?}");
    let status = || run(&["status", "工作 区", "cc", "a"]);
    fail(&["review", "工作 区", "cc", "a", "done", "空", "k", "0"]);
    let review = ["review", "工作 区", "cc", "a", "done", "记录.txt", "k", "0"];
    assert_eq!(run(&review), run(&review));
    fail(&[
        "review",
        "工作 区",
        "cc",
        "a",
        "pending",
        "记录.txt",
        "k",
        "0",
    ]);
    assert_eq!(status()["review"], "done");
    assert_eq!(status()["receipt_observations"], json!({}));
    run(&[
        "receipt",
        "工作 区",
        "cc",
        "a",
        "p1",
        "correct",
        "记录.txt",
        "k1",
        "1",
    ]);
    run(&[
        "receipt",
        "工作 区",
        "cc",
        "a",
        "p2",
        "incorrect",
        "记录.txt",
        "k2",
        "2",
    ]);
    assert_eq!(status()["needs_receipt_review"], false);
    run(&[
        "receipt",
        "工作 区",
        "cc",
        "a",
        "p1",
        "incorrect",
        "记录.txt",
        "k3",
        "3",
    ]);
    assert_eq!(status()["needs_receipt_review"], true);
    let raw = run(&[
        "import",
        "工作 区",
        "cc",
        "a",
        "receipt",
        "记录.txt",
        "k4",
        "4",
    ]);
    let saved = status();
    assert_eq!(saved["revision"], 5);
    assert_eq!(
        saved["receipt_observations"]["p1"],
        json!(["correct", "incorrect"])
    );
    assert_eq!(saved["unclassified_receipts"], 1);
    fs::rename(dir.join("工作 区/database"), dir.join("offline")).unwrap();
    fs::remove_file(task.join(".history/revisions/00000003/ack")).unwrap();
    fail(&["verify", "工作 区", "cc", "a"]);
    run(&["rebuild", "工作 区"]);
    assert_eq!(status(), saved);
    let report = ["report", "工作 区", "cc", "归档.html"];
    assert_eq!(run(&report)["integrity_issues"], 0);
    fail(&report);
    let html = fs::read_to_string(dir.join("归档.html")).unwrap();
    assert!(
        !html.contains("<script>")
            && html.contains("&lt;script&gt;")
            && !html.contains("secret_body_do_not_render")
    );
    assert!(html.contains("多种结果") && html.contains("未分类"));
    let export = ["export", "工作 区", "cc", "a", "副本"];
    let package = run(&export);
    fail(&export);
    let check = [
        "verify-export",
        "副本",
        package["manifest_sha256"].as_str().unwrap(),
    ];
    assert_eq!(run(&check)["verified_files"], 9);
    fs::write(dir.join("副本/extra"), "extra").unwrap();
    fail(&check);
    fs::write(task.join(raw["relative_path"].as_str().unwrap()), "changed").unwrap();
    assert_eq!(
        run(&["report", "工作 区", "cc", "异常.html"])["integrity_issues"],
        1
    );
    fail(&["export", "工作 区", "cc", "a", "异常副本"]);
    assert!(!dir.join("异常副本").exists());
    assert_eq!(dir.parent(), Some(env::temp_dir().as_path()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn independent_tool_claims_and_receipt_provenance() {
    let dir = env::temp_dir().join(format!(
        "ccb-proof-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let invoke = |args: &[&str], ok: bool| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_ccb-archive-cli"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.success(), ok, "{args:?} {output:?}");
        serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
    };
    let run = |args: &[&str]| invoke(args, true);
    let status = || run(&["status", "库", "e", "t"]);
    fs::write(dir.join("证据.txt"), "do_not_render_proof confirmed").unwrap();
    run(&["init", "库"]);
    run(&["contest", "库", "e", "本机"]);
    run(&["task", "库", "e", "t", "类别", "题目"]);
    run(&["import", "库", "e", "t", "swarm", "证据.txt", "raw", "0"]);
    assert_eq!(status()["tool_report_count"], 0);
    let claim = [
        "tool-report",
        "库",
        "e",
        "t",
        "swarm",
        "run1",
        "p1",
        "confirmed",
        "证据.txt",
        "claim",
        "1",
    ];
    for (idx, field) in [(4, "receipt"), (5, "../path"), (6, ""), (7, "correct")] {
        let mut bad = claim;
        bad[idx] = field;
        invoke(&bad, false);
    }
    assert_eq!(run(&claim), run(&claim));
    let mut conflict = claim;
    conflict[4] = "btfly";
    invoke(&conflict, false);
    let initial = status();
    assert_eq!(initial["review"], Value::Null);
    assert_eq!(initial["receipt_label"], "无回执");
    // 无回执只作提示，不再直接等同于人工待办（B2 待办降噪）。
    assert_eq!(initial["needs_receipt_review"], false);
    assert_eq!(initial["awaiting_receipt"], true);
    assert_eq!(initial["receipt_state"], "awaiting_receipt");
    assert_eq!(initial["todo_level"], "hint");
    assert_eq!(initial["tool_report_count"], 1);
    run(&["review", "库", "e", "t", "done", "证据.txt", "manual", "2"]);
    let proof = [
        "receipt-proof",
        "库",
        "e",
        "t",
        "p1",
        "already-solved",
        "platform-export",
        "1700000000123",
        "证据.txt",
        "proof",
        "3",
    ];
    for (idx, field) in [
        (6, "swarm"),
        (7, "nan"),
        (7, "0"),
        (7, "18446744073709551615"),
    ] {
        let mut bad = proof;
        bad[idx] = field;
        invoke(&bad, false);
    }
    run(&proof);
    run(&[
        "tool-report",
        "库",
        "e",
        "t",
        "btfly",
        "run1",
        "p1",
        "unresolved",
        "证据.txt",
        "claim2",
        "4",
    ]);
    let observed = status();
    assert_eq!(observed["review"], "done");
    assert_eq!(observed["tool_report_count"], 2);
    assert_eq!(
        observed["receipt_observations"],
        json!({"p1":["already-solved"]})
    );
    assert_eq!(observed["needs_receipt_review"], false);
    assert!(
        !observed["receipt_label"]
            .as_str()
            .unwrap()
            .contains("本次正确")
    );
    run(&[
        "receipt",
        "库",
        "e",
        "t",
        "p2",
        "unknown",
        "证据.txt",
        "unknown",
        "5",
    ]);
    assert_eq!(status()["needs_receipt_review"], true);
    run(&[
        "receipt",
        "库",
        "e",
        "t",
        "p1",
        "incorrect",
        "证据.txt",
        "err",
        "6",
    ]);
    assert_eq!(status()["receipt_conflict"], true);
    run(&["import", "库", "e", "t", "receipt", "证据.txt", "file", "7"]);
    let evidence = run(&["evidence", "库", "e", "t", "0"]);
    assert_eq!(evidence["items"].as_array().unwrap().len(), 7);
    assert_eq!(evidence["items"][0]["kind"], "unclassified");
    assert_eq!(evidence["items"][3]["kind"], "tool-report");
    assert_eq!(evidence["items"][4]["official_ms"], 1700000000123u64);
    assert_eq!(evidence["items"][4]["origin"], "platform-export");
    assert_eq!(evidence["items"][4]["revision"], 4);
    assert!(
        evidence["items"][4]["path"]
            .as_str()
            .unwrap()
            .starts_with("07-回执/")
    );
    assert!(!evidence.to_string().contains("do_not_render_proof"));
    assert_eq!(
        run(&["evidence", "库", "e", "t", "4"])["items"][0]["kind"],
        "review"
    );
    let saved = status();
    run(&["rebuild", "库"]);
    assert_eq!(status(), saved);
    run(&["report", "库", "e", "报告.html"]);
    let report = fs::read_to_string(dir.join("报告.html")).unwrap();
    for term in ["工具自报", "此前已解", "本次错误", "结果未知", "需核对"] {
        assert!(report.contains(term), "{term}");
    }
    assert!(!report.contains("do_not_render_proof"));
    let hash = run(&["export", "库", "e", "t", "副本"]);
    fs::rename(dir.join("库"), dir.join("库离线")).unwrap();
    run(&[
        "verify-export",
        "副本",
        hash["manifest_sha256"].as_str().unwrap(),
    ]);
    assert_eq!(dir.parent(), Some(env::temp_dir().as_path()));
    fs::remove_dir_all(dir).unwrap();
}
