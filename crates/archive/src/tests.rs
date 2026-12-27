use super::*;
use serde_json::json;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
static SEQ: AtomicU64 = AtomicU64::new(0);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ccb 单元-{}-{}-{}",
            std::process::id(),
            now(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn root(&self) -> PathBuf {
        self.0.join("工作 区")
    }
    fn input(&self) -> PathBuf {
        self.0.join("材料 中文.txt")
    }
    fn setup(&self) -> Result<Archive> {
        let a = Archive::init(&self.root())?;
        a.contest("c", "赛事")?;
        a.task("c", "1", "类别", "题目")?;
        write_new(&self.input(), b"report")?;
        Ok(a)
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
                .starts_with("ccb 单元-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
#[test]
fn storage_lock_and_protect_original() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    assert!(Archive::open(&f.root()).is_err());
    assert!(Archive::init(&f.0).is_err());
    assert!(a.task("c", "../x", "a", "b").is_err());
    assert!(a.task("c", "1", "new", "new").is_err());
    assert!(
        a.import("c", "1", Source::Attachment, &f.root().join(".ccb"), "k", 0)
            .is_err()
    );
    assert_eq!(fs::read(f.input())?, b"report");
    drop(a);
    Archive::open(&f.root())?;
    Ok(())
}
#[test]
fn names_and_revisions() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "2", "类别", "题目")?;
    a.task("c", "3", "../A", "<script> & ![abc](xyz)")?;
    let p = a.find("c", "3")?;
    assert!(!fs::read_to_string(p.join(DRAFT))?.contains("<script>"));
    let r = a.import("c", "1", Source::Swarm, &f.input(), "abc", 0)?;
    assert_eq!(a.import("c", "1", Source::Swarm, &f.input(), "abc", 0)?, r);
    assert!(
        a.import("c", "1", Source::Receipt, &f.input(), "abc", 0)
            .is_err()
    );
    assert!(
        a.import("c", "1", Source::Note, &f.input(), "def", 0)
            .is_err()
    );
    fs::write(f.input(), b"revision")?;
    assert!(
        a.import("c", "1", Source::Swarm, &f.input(), "abc", 0)
            .is_err()
    );
    a.import("c", "1", Source::Swarm, &f.input(), "abc2", 1)?;
    assert_eq!(a.verify("c", "1")?.records.len(), 2);
    assert!(a.verify("c", "2")?.records.is_empty());
    Ok(())
}
#[test]
fn preserved_draft_formal_and_isolated_export() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let p = a.find("c", "1")?;
    write_new(&p.join(FORMAL), b"handwritten")?;
    fs::write(p.join(DRAFT), b"custom")?;
    let r = a.import("c", "1", Source::Btfly, &f.input(), "k", 0)?;
    assert_eq!(fs::read(p.join(FORMAL))?, b"handwritten");
    assert!(
        p.join(format!("10-WP/底稿历史/{}.md", digest(b"custom")))
            .exists()
    );
    let out = f.0.join("副本");
    assert!(a.export("c", "1", &p.join("cycle")).is_err());
    let h = a.export("c", "1", &out)?;
    assert!(a.export("c", "1", &out).is_err());
    drop(a);
    fs::remove_file(f.input())?;
    fs::rename(f.root(), f.0.join("unavailable"))?;
    assert_eq!(verify_export(&out, &h)?, 6);
    assert_eq!(fs::read(out.join(FORMAL))?, b"handwritten");
    fs::write(out.join(r.path()), b"broken")?;
    assert!(verify_export(&out, &h).is_err());
    Ok(())
}
#[test]
fn rebuild_without_db_and_no_silent_repair() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let r = a.import("c", "1", Source::Note, &f.input(), "k", 0)?;
    let p = a.find("c", "1")?;
    let idx = f.root().join("database/index.sqlite");
    fs::remove_file(&idx)?;
    fs::remove_file(p.join("manifest.json"))?;
    fs::remove_file(f.input())?;
    assert_eq!(a.rebuild()?, 1);
    let head = a.verify("c", "1")?.head;
    assert_eq!(index::list(&a.root)?[0]["head"], head);
    let before = stream(&idx, None)?;
    fs::write(p.join(r.path()), b"broken")?;
    assert!(a.verify("c", "1").is_err());
    assert!(a.rebuild().is_err());
    assert_eq!(stream(&idx, None)?, before);
    fs::remove_file(p.join(r.path()))?;
    assert!(a.rebuild().is_err());
    Ok(())
}
#[test]
fn cut_child() -> Result<()> {
    if let Some(dir) = std::env::var_os("CCB_TEST_ROOT") {
        let a = Archive::open(&PathBuf::from(&dir).join("工作 区"))?;
        a.import(
            "c",
            "1",
            Source::Artifact,
            &PathBuf::from(dir).join("材料 中文.txt"),
            "op",
            0,
        )?;
        panic!("cut not reached");
    }
    Ok(())
}
#[test]
fn process_exit_at_five_boundaries() -> Result<()> {
    for cut in ["staged", "installed", "sealed", "indexed", "acked"] {
        let f = Temp::new();
        drop(f.setup()?);
        let status = Command::new(std::env::current_exe()?)
            .args(["--exact", "tests::cut_child"])
            .env("CCB_TEST_CUT", cut)
            .env("CCB_TEST_ROOT", &f.0)
            .output()?
            .status;
        assert_eq!(status.code(), Some(81), "cut {cut}");
        let a = Archive::open(&f.root())?;
        a.rebuild()?;
        a.rebuild()?;
        let r = a.import("c", "1", Source::Artifact, &f.input(), "op", 0)?;
        assert_eq!(r.revision, 1);
        assert_eq!(a.verify("c", "1")?.records.len(), 1);
        assert_eq!(index::list(&a.root)?[0]["revision"], 1);
    }
    Ok(())
}

#[test]
fn list_is_read_only_and_does_not_hide_missing_history() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let p = a.find("c", "1")?;
    a.import("c", "1", Source::Note, &f.input(), "first", 0)?;
    fs::write(p.join(DRAFT), b"custom")?;
    assert_eq!(a.list()?[0]["revision"], 1);
    assert_eq!(fs::read(p.join(DRAFT))?, b"custom");
    fs::remove_file(p.join("manifest.json"))?;
    fs::rename(path_of(&p, 1), f.0.join("missing"))?;
    assert!(a.rebuild().is_err());
    assert!(!p.join("manifest.json").exists());
    Ok(())
}

#[test]
fn utc_format() {
    assert_eq!(summary::stamp(0), "1970-01-01 00:00:00");
    assert_eq!(summary::stamp(1709164800000), "2024-02-29 00:00:00");
}

#[test]
fn batch_usage_preserves_whole_original_and_rejects_partial_input() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let first =
        r#"{"provider":"service","account":"team","request_id":"r1","model":"m","tokens":45}"#;
    let second = first.replace("r1", "r2");
    let add = |data: &str, key: &str, n: u64| -> Result<Record> {
        fs::write(f.input(), data)?;
        a.usage("c", "1", &f.input(), key, n)
    };
    assert!(
        add(&format!("{first}\n{{"), "a", 0)
            .unwrap_err()
            .to_string()
            .contains("2")
    );
    assert!(add(&format!("{first}\n{}", second.replace("team", "")), "a", 0).is_err());
    assert!(add("[]", "a", 0).is_err());
    assert!(add(&format!("{first}\n").repeat(501), "a", 0).is_err());
    assert_eq!(a.verify("c", "1")?.records.len(), 0);
    let lines = format!("{first}\r\n{second}\r\n{first}\r\n");
    let record = add(&lines, "a", 0)?;
    assert_eq!(add(&lines, "a", 0)?, record);
    assert_eq!(record.size, lines.len() as u64);
    let batch = format!("[{first},{second}]");
    add(&batch, "b", 1)?;
    let bill = a.usage_summary("c")?;
    assert_eq!(bill["observations"], 5);
    assert_eq!(bill["requests"], 2);
    assert_eq!(bill["tokens"], 90);
    assert_eq!(bill["unknown_cost"], 2);
    let out = f.0.join("originals");
    let hash = a.export("c", "1", &out)?;
    assert_eq!(fs::read(out.join(record.path()))?, lines.as_bytes());
    verify_export(&out, &hash)?;
    a.rebuild()?;
    assert_eq!(a.usage_summary("c")?, bill);
    Ok(())
}

#[test]
fn prices_use_disjoint_buckets_and_sum_before_rounding() -> Result<()> {
    use serde_json::json;
    let f = Temp::new();
    let a = f.setup()?;
    a.budget("c", "CNY", "0.000001", "budget", 0)?;
    let mut row = json!({"provider":"api","account":"team","request_id":"a","model":"m","tokens":10,
        "token_detail":{"input":7,"output":3,"cache_read":2,"cache_write":1,"reasoning":1,
                        "cache_in_input":true,"reasoning_in_output":true},
        "price":{"version":"v1","currency":"CNY","unit_tokens":1000000,
          "input_micros":10000,"output_micros":20000,"cache_read_micros":30000,
          "cache_write_micros":40000,"reasoning_micros":120000}});
    let add = |data: &serde_json::Value, n: u64| -> Result<Record> {
        fs::write(f.input(), serde_json::to_vec(data)?)?;
        a.usage("c", "1", &f.input(), &format!("p{n}"), n)
    };
    let mut invalid = row.clone();
    invalid["price"]["unit_tokens"] = json!(0);
    assert!(add(&invalid, 0).is_err());
    invalid = row.clone();
    invalid.as_object_mut().unwrap().remove("token_detail");
    assert!(add(&invalid, 0).is_err());
    // 4*10000 + 2*20000 + 2*30000 + 40000 + 120000 = 300000 trillionths.
    for (i, name) in ["a", "b", "c", "c"].iter().enumerate() {
        row["request_id"] = json!(name);
        add(&row, i as u64)?;
    }
    let v = a.usage_summary("c")?;
    assert_eq!(v["requests"], 3);
    assert_eq!(v["estimated_micros"]["CNY"], 1);
    assert_eq!(v["estimated_exact"]["CNY"], "0.0000009");
    assert_eq!(v["budgets"][0]["status"], "below");
    assert_eq!(v["budgets"][0]["remaining"], "0.0000001");
    assert_eq!(v["breakdown"][0]["totals"]["price_versions"]["v1"], 3);
    row["request_id"] = json!("d");
    add(&row, 4)?;
    assert_eq!(a.usage_summary("c")?["budgets"][0]["status"], "projected");
    let mut conflicting = row.clone();
    row.as_object_mut().unwrap().remove("price");
    row["cost"] = json!({"basis":"actual","currency":"CNY","micros":2});
    add(&row, 5)?;
    let v = a.usage_summary("c")?;
    assert_eq!(v["estimated_exact"]["CNY"], "0.0000009");
    assert_eq!(v["actual_micros"]["CNY"], 2);
    assert_eq!(v["budgets"][0]["status"], "reached");
    let plan = a.contest_preview("c")?;
    let out = f.0.join("priced");
    let hash = a.export_contest("c", &out, plan["preview"].as_str().unwrap())?;
    assert_eq!(verify_contest(&out, &hash)?, 1);
    conflicting["request_id"] = json!("e");
    conflicting["price"]["input_micros"] = json!(7);
    add(&conflicting, 6)?;
    let disputed = a.usage_summary("c")?;
    assert_eq!(disputed["requests"], 1);
    assert_eq!(disputed["actual_micros"]["CNY"], 2);
    assert_eq!(disputed["conflicts"].as_array().unwrap().len(), 4);
    assert_eq!(disputed["conflicts"][0]["reason"], "price-version-mismatch");
    conflicting["account"] = json!("another");
    add(&conflicting, 7)?;
    assert_eq!(a.usage_summary("c")?["requests"], 2);
    Ok(())
}

#[test]
fn cache_and_reasoning_normalize_before_request_deduplication() -> Result<()> {
    use serde_json::json;
    let f = Temp::new();
    let a = f.setup()?;
    let record = |idx: u64, input: u64, output: u64, included: bool, read: u64| {
        let v = json!({"provider":"api","account":"team","request_id":"r1","model":"m","tokens":100,
           "token_detail":{"input":input,"output":output,"cache_read":read,"cache_write":5,"reasoning":10,
                           "cache_in_input":included,"reasoning_in_output":included}});
        fs::write(f.input(), v.to_string())?;
        a.usage("c", "1", &f.input(), &format!("u{idx}"), idx)
    };
    assert!(record(0, 70, 30, true, 66).is_err());
    assert!(record(0, 95, 5, true, 25).is_err());
    assert!(record(0, u64::MAX, 1, false, 0).is_err());
    assert!(record(0, 40, 19, false, 25).is_err());
    record(0, 70, 30, true, 25)?;
    record(1, 40, 20, false, 25)?;
    let v = a.usage_summary("c")?;
    let expected =
        json!({"requests":1,"input":40,"output":20,"cache_read":25,"cache_write":5,"reasoning":10});
    assert_eq!(v["tokens"], 100);
    assert_eq!(v["token_parts"], expected);
    assert_eq!(v["breakdown"][0]["totals"]["token_parts"], expected);
    drop(a);
    let a = Archive::open(&f.root())?;
    assert_eq!(a.usage_summary("c")?, v);
    let mut altered: serde_json::Value = serde_json::from_slice(&fs::read(f.input())?)?;
    altered["token_detail"]["input"] = json!(41);
    altered["token_detail"]["cache_read"] = json!(24);
    fs::write(f.input(), altered.to_string())?;
    a.usage("c", "1", &f.input(), "u2", 2)?;
    let v = a.usage_summary("c")?;
    assert!(v["tokens"].is_null());
    assert_eq!(
        v["conflicts"][0]["token_parts"].as_array().unwrap().len(),
        2
    );
    Ok(())
}

#[test]
fn usage_is_scoped_and_never_summed_twice() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "2", "类别", "另一题")?;
    let input = f.input();
    let add = |task: &str,
               key: &str,
               rev: u64,
               request: &str,
               basis: &str,
               amount: u64|
     -> Result<Record> {
        fs::write(
            &input,
            serde_json::to_vec(&serde_json::json!({
                "provider":"api","account":"team","request_id":request,"model":"m","tokens":155,
                "cost":{"basis":basis,"currency":"CNY","micros":amount}
            }))?,
        )?;
        a.usage("c", task, &input, key, rev)
    };
    assert!(add("1", "u", 0, "a", "invalid", 1).is_err());
    assert!(add("1", "u", 0, "", "actual", 1).is_err());
    add("1", "u", 0, "a", "estimated", 2500)?;
    add("1", "u2", 1, "a", "actual", 3000)?;
    add("1", "u3", 2, "a", "actual", 3000)?;
    add("2", "u4", 0, "b", "estimated", 6000)?;
    let v = a.usage_summary("c")?;
    assert_eq!(v["tokens"], 310);
    assert_eq!(v["budgets"], serde_json::json!([]));
    assert!(a.budget("c", "cny", "1", "b", 0).is_err());
    assert!(a.budget("c", "CNY", "0.0000001", "b", 0).is_err());
    let first = a.budget("c", "CNY", "0.009", "b", 0)?;
    assert_eq!(first, a.budget("c", "CNY", "0.009000", "b", 0)?);
    assert!(a.budget("c", "CNY", "1", "b", 0).is_err());
    assert!(a.budget("c", "USD", "1", "stale", 0).is_err());
    a.budget("c", "USD", "9007199254.740993", "d", 1)?;
    let by = a.usage_summary("c")?;
    assert_eq!(by["budgets"][0]["status"], "projected");
    assert_eq!(by["budgets"][0]["remaining"], "0.000000");
    assert_eq!(by["budgets"][1]["limit"], "9007199254.740993");
    assert_eq!(by["budgets"][1]["status"], "unknown");
    a.contest("other", "其他赛事")?;
    assert_eq!(a.usage_summary("other")?["budgets"], serde_json::json!([]));
    a.budget("c", "CNY", "0.003", "eq", 2)?;
    assert_eq!(a.usage_summary("c")?["budgets"][0]["status"], "reached");
    a.budget("c", "CNY", "-", "off", 3)?;
    a.budget("c", "USD", "-", "offd", 4)?;
    assert_eq!(a.usage_summary("c")?, v);
    assert_eq!(v["breakdown"].as_array().unwrap().len(), 2);
    assert_eq!(v["breakdown"][0]["provider"], "api");
    assert_eq!(v["breakdown"][0]["account"], "team");
    assert_eq!(v["breakdown"][0]["model"], "m");
    assert_eq!(v["breakdown"][0]["totals"]["actual_micros"]["CNY"], 3000);
    assert!(v["breakdown"][0]["totals"]["estimated_micros"]["CNY"].is_null());
    assert_eq!(v["breakdown"][1]["totals"]["tokens"], 155);
    assert_eq!(v["actual_micros"]["CNY"], 3000);
    assert_eq!(v["estimated_micros"]["CNY"], 6000);
    assert_eq!(v["tasks"]["1"]["tokens"], 155);
    let report = f.0.join("usage.html");
    a.report("c", &report)?;
    let html = fs::read_to_string(report)?;
    assert!(
        html.contains("实付 CNY 0.003")
            && html.contains("估算 CNY 0.006")
            && html.contains("310 Token")
    );
    add("2", "u5", 1, "a", "actual", 3000)?;
    let conflicted = a.usage_summary("c")?;
    assert_eq!(conflicted["breakdown"].as_array().unwrap().len(), 1);
    assert_eq!(conflicted["breakdown"][0]["task"], "2");
    assert_eq!(conflicted["tokens"], 155);
    assert_eq!(conflicted["conflicts"][0]["request_id"], "a");
    assert!(conflicted["tasks"]["1"]["tokens"].is_null());
    fs::write(
        &input,
        br#"{"provider":"api","account":"team","request_id":"c","model":"m","tokens":12}"#,
    )?;
    a.usage("c", "2", &input, "u6", 2)?;
    a.import("c", "2", Source::Usage, &input, "raw", 3)?;
    a.rebuild()?;
    let v = a.usage_summary("c")?;
    assert_eq!(v["tokens"], 167);
    assert_eq!(v["unknown_cost"], 1);
    assert_eq!(v["unstructured"], 1);
    Ok(())
}

#[test]
fn foreign_task_and_contest_rejected_but_whole_workspace_moves() -> Result<()> {
    let f = Temp::new();
    let g = Temp::new();
    let a = f.setup()?;
    let b = g.setup()?;
    let p = a.find("c", "1")?;
    let q = b.find("c", "1")?;
    fs::rename(&p, f.0.join("original"))?;
    fs::rename(&q, &p)?;
    assert!(
        a.rebuild().is_err(),
        "foreign task appeared in a local contest"
    );
    fs::rename(&p, &q)?;
    fs::rename(f.0.join("original"), &p)?;
    fs::rename(b.base("c"), a.base("x"))?;
    fs::rename(a.base("c"), f.0.join("owned"))?;
    fs::rename(a.base("x"), a.base("c"))?;
    assert!(a.verify("c", "1").is_err());
    fs::rename(a.base("c"), b.base("c"))?;
    fs::rename(f.0.join("owned"), a.base("c"))?;
    let original = a.verify("c", "1")?;
    drop(a);
    let moved = f.0.join("移到新位置");
    fs::rename(f.root(), &moved)?;
    let a = Archive::open(&moved)?;
    assert_eq!(a.verify("c", "1")?, original);
    Ok(())
}

#[cfg(windows)]
#[test]
fn locked_index_never_acknowledges_then_recovers() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Temp::new();
    let a = f.setup()?;
    let path = a.find("c", "1")?;
    let index = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(f.root().join("database/index.sqlite"))?;
    assert!(
        a.import("c", "1", Source::Note, &f.input(), "n", 0)
            .is_err()
    );
    assert!(path.join(PENDING).is_dir());
    assert!(!path_of(&path, 1).join("ack").exists());
    assert!(a.verify("c", "1").is_err());
    drop(index);
    fs::remove_file(f.input())?;
    a.rebuild()?;
    assert_eq!(a.verify("c", "1")?.records.len(), 1);
    Ok(())
}

#[test]
fn staging_full_does_not_confirm_partial_payload() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    fs::write(f.input(), vec![9; 100000])?;
    let result = files::with_write_limit(65536, || {
        a.import("c", "1", Source::Note, &f.input(), "k", 0)
    });
    assert!(result.unwrap_err().to_string().contains("space"));
    assert_eq!(a.verify("c", "1")?.records.len(), 0);
    let parts = dirs(&f.root().join("staging"))?;
    assert_eq!(parts.len(), 1);
    assert_eq!(fs::metadata(parts[0].join("body"))?.len(), 65536);
    a.rebuild()?;
    a.import("c", "1", Source::Note, &f.input(), "k", 0)?;
    assert_eq!(a.verify("c", "1")?.records.len(), 1);
    Ok(())
}

#[test]
#[ignore = "run explicitly for local filesystem timing"]
fn batch_baseline() -> Result<()> {
    use std::time::Instant;
    let f = Temp::new();
    let a = f.setup()?;
    let start = Instant::now();
    for n in 2..=20 {
        a.task("c", &n.to_string(), "资料", "性能复核")?;
    }
    let tasks = start.elapsed();
    let start = Instant::now();
    for i in 0..2 {
        for n in 1..=20 {
            a.import(
                "c",
                &n.to_string(),
                Source::Note,
                &f.input(),
                &format!("note{i}"),
                i,
            )?;
        }
    }
    let imports = start.elapsed();
    let start = Instant::now();
    assert_eq!(a.list()?.as_array().unwrap().len(), 20);
    let list = start.elapsed();
    let start = Instant::now();
    assert_eq!(a.rebuild()?, 20);
    let rebuild = start.elapsed();
    println!(
        "19 new tasks: {tasks:?}, 40 imports: {imports:?}, list: {list:?}, rebuild: {rebuild:?}"
    );
    Ok(())
}

#[test]
fn contest_export_rechecks_preview_and_opens_without_workspace() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let p = a.find("c", "1")?;
    a.task("c", "2", "其他", "题目")?;
    a.import("c", "1", Source::Note, &f.input(), "k", 0)?;
    let out = f.0.join("本地全场包");
    let old = a.contest_preview("c")?;
    write_new(&p.join(FORMAL), b"edited after preview")?;
    assert!(
        a.export_contest("c", &out, old["preview"].as_str().unwrap())
            .is_err()
    );
    assert!(!out.exists());
    let new = a.contest_preview("c")?;
    let token = new["preview"].as_str().unwrap();
    assert!(a.export_contest("c", &out, &format!("{token}0")).is_err());
    let hash = a.export_contest("c", &out, token)?;
    drop(a);
    fs::rename(f.root(), f.0.join("moved"))?;
    assert_eq!(verify_contest(&out, &hash)?, 2);
    assert!(verify_contest(&out, "wrong").is_err());
    fs::write(out.join("额外文件"), "unexpected")?;
    assert!(verify_contest(&out, &hash).is_err());
    fs::remove_file(out.join("额外文件"))?;
    fs::write(out.join("t-1").join(FORMAL), "changed")?;
    assert!(verify_contest(&out, &hash).is_err());
    Ok(())
}

#[test]
fn clock_survives_move_and_wallet_alerts_use_strict_boundaries() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    assert!(a.clock("c", "end", "k", 0).is_err());
    let start = a.clock("c", "start", "start", 0)?;
    assert_eq!(start, a.clock("c", "start", "start", 0)?);
    assert!(a.clock("c", "start", "retry", 1).is_err());
    let obs = |amount: &str, remain: &str, currency: &str, k: &str, n| {
        a.wallet(
            "c",
            &[
                "pool",
                "api-a,api-b",
                currency,
                amount,
                remain,
                "10000",
                "30",
            ]
            .map(String::from),
            k,
            n,
        )
    };
    obs("4.99", "999", "CNY", "w1", 1)?;
    let snap = a.snapshot()?;
    let c = &snap["contests"][0];
    assert_eq!(c["wallets"].as_array().unwrap().len(), 1);
    assert_eq!(c["wallets"][0]["low_cash"], true);
    assert_eq!(c["wallets"][0]["low_quota"], true);
    obs("5", "1000", "CNY", "w2", 2)?;
    let snap = a.snapshot()?;
    let w = &snap["contests"][0]["wallets"][0];
    assert_eq!(w["low_cash"], false);
    assert_eq!(w["low_quota"], false);
    obs("1", "1000", "USD", "w3", 3)?;
    assert!(a.snapshot()?["contests"][0]["wallets"][0]["low_cash"].is_null());
    assert!(obs("1e5", "1000", "USD", "bad", 4).is_err());
    a.clock("c", "end", "end", 4)?;
    drop(a);
    let a = Archive::open(&f.root())?;
    let snap = a.snapshot()?;
    assert_eq!(snap["contests"][0]["event_revision"], 5);
    assert!(snap["contests"][0]["ended_ms"].is_number());
    assert!(a.clock("c", "end", "end-2", 5).is_err());
    Ok(())
}

#[test]
fn contest_create_auto_ids_and_start_at() -> Result<()> {
    let f = Temp::new();
    let a = Archive::init(&f.root())?;
    let start = 1_700_000_000_000u64;
    let id = a.contest_create("  自动杯  ", start)?;
    let id2 = a.contest_create("自动杯", start + 1)?;
    assert_ne!(id, id2);
    assert!(id.starts_with("c-") && valid_id(&id) && valid_id(&id2));
    let snap = a.snapshot()?;
    let c = snap["contests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id.as_str())
        .unwrap();
    assert_eq!(c["name"], "自动杯");
    assert_eq!(c["started_ms"], start);
    assert_eq!(c["event_revision"], 1);
    assert_eq!(a.contest_plan(&id)?["clock"]["start_ms"], start);
    assert!(a.clock(&id, "start", "again", 1).is_err());
    a.clock(&id, "end", "end", 1)?;
    assert!(a.contest_plan(&id)?["clock"]["end_ms"].is_number());
    assert!(a.contest_create("", start).is_err());
    assert!(a.contest_create("杯", 123).is_err());
    assert!(a.contest_create("杯", 4_102_444_800_001).is_err());
    Ok(())
}

#[test]
fn wallet_low_alerts_need_exact_thresholds_and_denominator() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let obs = |amount: &str, remain: &str, total: &str, currency: &str, key: &str, n| {
        a.wallet(
            "c",
            &["pool", "api-a", currency, amount, remain, total, "30"].map(String::from),
            key,
            n,
        )
    };
    // 恰好 5.00 CNY 与恰好 10% 不低额
    obs("5.00", "1000", "10000", "CNY", "w1", 0)?;
    let snap = a.snapshot()?;
    let w = &snap["contests"][0]["wallets"][0];
    assert_eq!(w["low_cash"], false);
    assert_eq!(w["low_quota"], false);
    // 4.99 元与 9.99% 低额
    obs("4.99", "999", "10000", "CNY", "w2", 1)?;
    let snap = a.snapshot()?;
    let w = &snap["contests"][0]["wallets"][0];
    assert_eq!(w["low_cash"], true);
    assert_eq!(w["low_quota"], true);
    // 无分母：有 remaining 但 limit 缺失不算低额
    obs("10", "1", "-", "CNY", "w3", 2)?;
    let snap = a.snapshot()?;
    let w = &snap["contests"][0]["wallets"][0];
    assert_eq!(w["low_cash"], false);
    assert!(w["low_quota"].is_null());
    // USD 不按人民币阈值置位
    obs("1.00", "10000", "10000", "USD", "w4", 3)?;
    let snap = a.snapshot()?;
    let w = &snap["contests"][0]["wallets"][0];
    assert!(w["low_cash"].is_null());
    assert_eq!(w["low_quota"], false);
    Ok(())
}

#[test]
fn local_log_offsets_survive_restart_and_detect_rewrites() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    fs::write(f.input(), b"a\nrepeated\nrepe")?;
    let sync = |a: &Archive| a.sync_log("c", "1", Source::Note, "run1", &f.input());
    let v = sync(&a)?;
    assert_eq!(v["to"], 11);
    assert_eq!(v["pending_bytes"], 4);
    assert_eq!(sync(&a)?["added"], false);
    drop(a);
    let a = Archive::open(&f.root())?;
    fs::write(f.input(), b"a\nrepeated\nrepeated\n")?;
    let v = sync(&a)?;
    assert_eq!(v["from"], 11);
    assert_eq!(v["to"], 20);
    assert_eq!(v["generation"], 1);
    fs::write(f.input(), b"a\n")?;
    assert_eq!(sync(&a)?["warning"], "truncated");
    fs::write(f.input(), b"b\n")?;
    assert_eq!(sync(&a)?["warning"], "rewritten");
    fs::rename(f.input(), f.0.join("old"))?;
    fs::write(f.input(), b"b\n")?;
    assert_eq!(sync(&a)?["warning"], "rotated");
    fs::write(f.input(), b"b\n\xff\n")?;
    assert!(sync(&a).is_err());
    let b = a.verify("c", "1")?;
    assert_eq!(b.records.len(), 5);
    let p = a.find("c", "1")?;
    assert_eq!(fs::read(p.join(b.records[1].path()))?, b"repeated\n");
    Ok(())
}

#[test]
fn complete_blocks_preserve_prefix_and_detect_early_replacement() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let sync = || a.sync_log("c", "1", Source::Note, "blocks", &f.input());
    let mut input = vec![b'a'; 4 * 1024 * 1024 - 2];
    input.push(b'\n');
    let first = input.len();
    input.extend_from_slice("第二段\n".as_bytes());
    fs::write(f.input(), &input)?;
    assert_eq!(sync()?["to"], first);
    let v = sync()?;
    assert_eq!(v["from"], first);
    assert_eq!(v["to"], input.len());
    assert_eq!(sync()?["added"], false);
    input[0] = b'b';
    input.extend_from_slice(b"next\n");
    fs::write(f.input(), &input)?;
    let v = sync()?;
    assert_eq!(v["warning"], "rewritten");
    assert_eq!(v["from"], 0);
    assert_eq!(sync()?["generation"], 2);
    let b = a.verify("c", "1")?;
    assert_eq!(b.records.len(), 4);
    assert_eq!(b.records[2].sha256, digest(&input[..first]));
    assert_eq!(b.records[3].sha256, digest(&input[first..]));
    Ok(())
}

#[test]
fn logs_share_selected_text_only_and_redact_private_lines() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let secret = "private-do-not-copy";
    fs::write(
        f.input(),
        format!(
            "ok\r\nAuthorization: Bearer {secret}\r\napi_key = {secret}\nCookie: {secret}\nend\n"
        ),
    )?;
    a.import("c", "1", Source::Swarm, &f.input(), "a", 0)?;
    fs::write(f.input(), "should not be in output")?;
    a.import("c", "1", Source::Note, &f.input(), "b", 1)?;
    let preview = a.logs_preview("c", "1", "1")?;
    assert_eq!(preview["lines_hidden"], 3);
    assert!(a.logs_preview("c", "1", "1,1").is_err());
    let code = preview["preview"].as_str().unwrap();
    let out = f.0.join("已选日志");
    assert!(a.export_logs("c", "1", "1,2", code, &out).is_err());
    assert!(!out.exists());
    let package = a.export_logs("c", "1", "1", code, &out)?;
    let text = fs::read_to_string(out.join("r00000001.txt"))?;
    assert!(text.contains("ok\r\n") && text.contains("end\n") && !text.contains(secret));
    assert_eq!(fs::read_dir(&out)?.count(), 2);
    assert_eq!(verify_logs(&out, &package)?, 1);
    fs::write(out.join("r00000001.txt"), "edited")?;
    assert!(verify_logs(&out, &package).is_err());
    Ok(())
}
#[test]
fn cost_exports_keep_unknowns_and_escape_formula_ids() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "-7", "category", "sensitive name")?;
    let csv = f.0.join("bill.csv");
    a.bill_file("c", &csv)?;
    let data = fs::read_to_string(&csv)?;
    assert!(
        data.starts_with('\u{feff}')
            && data.contains("'-7")
            && data.contains("未知")
            && !data.contains("sensitive")
    );
    assert!(a.bill_file("c", &csv).is_err());
    let xlsx = f.0.join("bill.xlsx");
    a.bill_file("c", &xlsx)?;
    assert!(fs::read(xlsx)?.starts_with(b"PK"));
    Ok(())
}

#[test]
fn log_view_binds_revision_and_masks_keys_across_chunks() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let sync = |a: &Archive| a.sync_log("c", "1", Source::Note, "demo", &f.input());
    let first = "-----BEGIN PRIVATE KEY-----\nfirst-private\n";
    fs::write(f.input(), first)?;
    sync(&a)?;
    let other = f.0.join("other.txt");
    fs::write(&other, "separate\n")?;
    a.sync_log("c", "1", Source::Note, "other", &other)?;
    fs::write(
        f.input(),
        format!(
            "{first}second-private\n-----END PRIVATE KEY-----\n<example>\n{}尾声\n",
            "行\n".repeat(500)
        ),
    )?;
    sync(&a)?;
    let page = a.log_page("c", "1", 3, 0)?;
    assert_eq!(page["hidden"], 2);
    assert!(page["text"].as_str().unwrap().contains("<example>"));
    assert!(!page.to_string().contains("second-private"));
    assert_eq!(page["pages"], 2);
    assert_eq!(a.log_page("c", "1", 2, 0)?["text"], "separate\n");
    assert!(
        a.log_page("c", "1", 3, 1)?["text"]
            .as_str()
            .unwrap()
            .contains("尾声")
    );
    assert!(a.log_page("c", "1", 3, 2).is_err());
    assert!(a.log_page("c", "1", 0, 0).is_err());
    let out = f.0.join("selected");
    let plan = a.logs_preview("c", "1", "3")?;
    a.export_logs("c", "1", "3", plan["preview"].as_str().unwrap(), &out)?;
    assert!(!fs::read_to_string(out.join("r00000003.txt"))?.contains("second-private"));
    a.import("c", "1", Source::Attachment, &other, "attachment", 3)?;
    assert!(a.log_page("c", "1", 4, 0).is_err());
    let view = a.snapshot_for(Some(("c", "1")))?;
    assert_eq!(view["timeline"], a.timeline("c", "1", 0)?);
    let pinned = view["timeline"]["items"][0]["previous"].clone();
    let page = a.timeline("c", "1", 4)?;
    assert_eq!(page["first_hash"], pinned);
    assert_eq!(page["items"][0]["rev"], 3);
    a.import("c", "1", Source::Note, &other, "new", 4)?;
    let next = a.timeline("c", "1", 4)?;
    assert_ne!(next["head"], page["head"]);
    assert_eq!(next["first_hash"], pinned);
    fs::write(
        a.find("c", "1")?
            .join(a.verify("c", "1")?.records[2].path()),
        b"tampered",
    )?;
    assert!(a.log_page("c", "1", 3, 0).is_err());
    Ok(())
}

#[test]
fn pagination_preserves_utf8_and_boundaries() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let line = format!("a{}末行\n", "测".repeat(42000));
    fs::write(f.input(), &line)?;
    a.import("c", "1", Source::Note, &f.input(), "long-line", 0)?;
    let one = a.log_page("c", "1", 1, 0)?;
    let two = a.log_page("c", "1", 1, 1)?;
    assert_eq!(two["continued"], true);
    assert_eq!(two["first"], 1);
    assert_eq!(
        format!(
            "{}{}",
            one["text"].as_str().unwrap(),
            two["text"].as_str().unwrap()
        ),
        line
    );
    Ok(())
}

#[test]
fn private_backup_can_rebuild_without_the_original() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    fs::write(f.input(), b"report")?;
    a.import("c", "1", Source::Note, &f.input(), "k", 0)?;
    let id = a.workspace_id().unwrap().to_owned();
    let head = a.verify("c", "1")?.head;
    let task = a.find("c", "1")?;
    fs::write(task.join(FORMAL), "手写文档")?;
    fs::write(f.root().join("staging").join("unfinished"), b"partial")?;
    let target = f.0.join("备份");
    assert!(a.backup(&f.root().join("recursive")).is_err());
    let summary = a.backup(&target)?;
    let hash = summary["manifest_sha256"].as_str().unwrap();
    assert!(a.backup(&target).is_err());
    assert!(Archive::open(&target.join("archive")).is_err());
    drop(a);
    fs::rename(f.root(), f.0.join("原库离线"))?;
    let out = f.0.join("新库");
    assert!(restore_backup(&target, "bad", &out).is_err());
    assert!(!out.exists());
    assert_eq!(restore_backup(&target, hash, &out)?["rebuilt_tasks"], 1);
    let a = Archive::open(&out)?;
    a.require_workspace(&id)?;
    assert_eq!(a.verify("c", "1")?.head, head);
    assert_eq!(
        fs::read_to_string(a.find("c", "1")?.join(FORMAL))?,
        "手写文档"
    );
    assert_eq!(fs::read(out.join("staging/unfinished"))?, b"partial");
    assert!(restore_backup(&target, hash, &out).is_err());
    verify_backup(&target, hash)?;
    fs::write(target.join("archive/staging/unfinished"), b"changed")?;
    assert!(verify_backup(&target, hash).is_err());
    assert!(restore_backup(&target, hash, &f.0.join("拒绝")).is_err());
    Ok(())
}

#[test]
fn wp_page_preserves_original_png_and_excludes_untrusted_text() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "wp", "材料", "<script>测试</script>")?;
    let mut bytes = vec![];
    {
        let enc = png::Encoder::new(&mut bytes, 1, 1);
        let mut w = enc.write_header()?;
        w.write_image_data(&[128])?;
    }
    fs::write(f.input(), &bytes)?;
    a.import("c", "wp", Source::Screenshot, &f.input(), "img", 0)?;
    let previous = a.verify("c", "wp")?.head;
    fs::write(f.input(), b"<svg>do-not-embed</svg>")?;
    a.import("c", "wp", Source::Screenshot, &f.input(), "svg", 1)?;
    a.import("c", "wp", Source::Note, &f.input(), "text", 2)?;
    let dir = a.find("c", "wp")?;
    fs::write(dir.join(FORMAL), "do-not-embed")?;
    let head = a.verify("c", "wp")?.head;
    let dest = f.0.join("WP.html");
    assert!(a.wp_file("c", "wp", &previous, &dest).is_err());
    let result = a.wp_file("c", "wp", &head, &dest)?;
    assert_eq!(result["screenshots"], 1);
    assert_eq!(result["omitted"], 1);
    assert!(a.wp_file("c", "wp", &head, &dest).is_err());
    let html = fs::read_to_string(dest)?;
    assert!(!html.contains("<script>") && !html.contains("do-not-embed"));
    assert!(html.contains("&lt;script&gt;") && html.contains(&head));
    let image = html
        .split_once("data:image/png;base64,")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    use base64::Engine;
    assert_eq!(
        base64::engine::general_purpose::STANDARD.decode(image)?,
        bytes
    );
    assert_eq!(fs::read_to_string(dir.join(FORMAL))?, "do-not-embed");
    Ok(())
}

#[test]
fn equipment_history_survives_updates_without_erasing_gaps() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let mut fields = [
        "cam1",
        "camera",
        "桌面相机",
        "队员甲",
        "本机原片",
        "gap",
        "画面中断",
    ]
    .map(String::from);
    a.equipment("c", &fields, "e1", 0)?;
    assert_eq!(a.equipment("c", &fields, "e1", 0)?["revision"], 1);
    let old = a.contest_preview("c")?;
    fields[5] = "checked".into();
    fields[6] = "已恢复，早期缺口待核".into();
    assert!(a.equipment("c", &fields, "e2", 0).is_err());
    a.equipment("c", &fields, "e2", 1)?;
    let state = a.snapshot()?;
    let current = &state["contests"][0]["equipment"][0];
    assert_eq!(current["observation"]["state"], "checked");
    assert_eq!(current["gap_reports"], 1);
    assert_eq!(current["checks"], 2);
    assert!(state["contests"][0]["started_ms"].is_null());
    assert_ne!(old["snapshot"], a.contest_preview("c")?["snapshot"]);
    fields[1] = "unknown".into();
    assert!(a.equipment("c", &fields, "e3", 2).is_err());
    Ok(())
}

#[test]
fn preflight_does_not_repair_or_conceal_incorrect_index_rows() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.import("c", "1", Source::Note, &f.input(), "a", 0)?;
    let before = a.verify("c", "1")?.head;
    let v = a.preflight()?;
    assert!(v["index_ok"] == true && v["write_ok"] == true && v["staging"] == 0);
    assert_eq!(v["records"], 1);
    assert!(v["available_bytes"].is_u64());
    fs::write(f.root().join("staging/leftover"), b"partial")?;
    let db = rusqlite::Connection::open(f.root().join("database/index.sqlite"))?;
    db.execute("UPDATE materials SET size=9999", [])?;
    drop(db);
    let v = a.preflight()?;
    assert_eq!(v["index_ok"], false);
    assert_eq!(v["staging"], 1);
    assert_eq!(a.preflight()?["index_ok"], false);
    assert_eq!(a.verify("c", "1")?.head, before);
    a.rebuild()?;
    assert_eq!(a.preflight()?["index_ok"], true);
    assert_eq!(fs::read(f.root().join("staging/leftover"))?, b"partial");
    Ok(())
}

#[cfg(windows)]
#[test]
fn metadata_read_is_bounded_and_excludes_writers() -> Result<()> {
    let t = Temp::new();
    let p = t.input();
    let body = br#"{"field":101}"#;
    fs::write(&p, body)?;
    let writer = fs::OpenOptions::new().append(true).open(&p)?;
    assert!(json::<serde_json::Value>(&p).is_err());
    assert!(sealed_json::<serde_json::Value>(&p).is_err());
    drop(writer);
    let (v, sha) = sealed_json::<serde_json::Value>(&p)?;
    assert_eq!(sha, digest(body));
    assert_eq!(v, json::<serde_json::Value>(&p)?);
    assert_eq!(v["field"], 101);
    fs::write(&p, b"1 2")?;
    assert!(json::<serde_json::Value>(&p).is_err());
    let mut full = vec![b' '; MAX_METADATA as usize];
    full[0] = b'4';
    fs::write(&p, &full)?;
    assert_eq!(json::<u8>(&p)?, 4);
    full.push(b' ');
    fs::write(&p, full)?;
    assert!(json::<u8>(&p).is_err());
    assert!(sealed_json::<u8>(&p).is_err());
    Ok(())
}

#[test]
fn cross_task_excerpt_preserves_source_and_withdrawal() -> Result<()> {
    let tmp = Temp::new();
    let a = tmp.setup()?;
    let target = a.task("c", "2", "类别", "题目")?;
    let src = "开头\r\n正文\r\napi_key=private-marker\n末行";
    fs::write(tmp.input(), src)?;
    let old = a.import("c", "1", Source::Swarm, &tmp.input(), "src", 0)?;
    let mut sel = ExcerptSelection {
        task: "1".into(),
        revision: 1,
        sha256: old.sha256.clone(),
        first: 2,
        last: 3,
    };
    assert!(a.excerpt("c", "1", &sel, "bad", 1).is_err());
    sel.sha256 = "0".repeat(64);
    assert!(a.excerpt("c", "2", &sel, "bad", 0).is_err());
    sel.sha256 = old.sha256.clone();
    sel.last = 5;
    assert!(a.excerpt("c", "2", &sel, "bad", 0).is_err());
    sel.last = 3;
    assert!(a.excerpt("c", "2", &sel, "bad", 1).is_err());
    let linked = a.excerpt("c", "2", &sel, "copy", 0)?;
    assert_eq!(a.excerpt("c", "2", &sel, "copy", 0)?, linked);
    let body = fs::read_to_string(target.join(linked.path()))?;
    assert!(body.starts_with("正文\r\n") && body.contains("已隐藏"));
    assert!(!body.contains("private-marker") && !body.contains("末行"));
    let row = &a.timeline("c", "2", 0)?["items"][0];
    assert_eq!(row["excerpt"]["start"], "开头\r\n".len());
    assert_eq!(row["excerpt"]["end"], src.len() - "末行".len());
    assert_eq!(row["withdrawn"], false);
    assert!(a.withdraw_excerpt("c", "1", 1, "bad", 1).is_err());
    let w = a.withdraw_excerpt("c", "2", 1, "undo", 1)?;
    assert_eq!(a.withdraw_excerpt("c", "2", 1, "undo", 1)?, w);
    assert!(a.withdraw_excerpt("c", "2", 1, "again", 2).is_err());
    assert!(a.logs_preview("c", "2", "1").is_err());
    assert_eq!(a.verify("c", "1")?.records, vec![old]);
    assert_eq!(a.verify("c", "2")?.records.len(), 2);
    assert_eq!(a.timeline("c", "2", 2)?["items"][0]["withdrawn"], true);
    assert_eq!(fs::read_to_string(target.join(linked.path()))?, body);
    assert!(fs::read_to_string(target.join(DRAFT))?.contains("已撤销"));
    let out = tmp.0.join("单题导出");
    let hash = a.export("c", "2", &out)?;
    drop(a);
    fs::rename(tmp.root(), tmp.0.join("归档离线"))?;
    assert_eq!(verify_export(&out, &hash)?, 6);
    Ok(())
}

#[test]
fn excerpt_provenance_requires_original_and_respects_line_boundaries() -> Result<()> {
    let temp = Temp::new();
    let a = temp.setup()?;
    a.task("c", "2", "甲", "乙")?;
    let raw = format!(
        "-----BEGIN PRIVATE KEY-----\nprivate-marker\n-----END PRIVATE KEY-----\n{}\n尾行",
        "多".repeat(48000)
    );
    fs::write(temp.input(), raw.as_bytes())?;
    let src = a.import("c", "1", Source::Note, &temp.input(), "orig", 0)?;
    let mut sel = ExcerptSelection {
        task: "1".into(),
        revision: 1,
        sha256: src.sha256,
        first: 4,
        last: 4,
    };
    assert!(a.excerpt("c", "2", &sel, "bad", 0).is_err());
    let page = a.log_page("c", "1", 1, 1)?;
    assert_eq!(page["partial_end"], true);
    assert_eq!(a.log_page("c", "1", 1, 2)?["continued"], true);
    sel.first = 2;
    sel.last = 2;
    a.excerpt("c", "2", &sel, "hidden", 0)?;
    let masked = a.log_page("c", "2", 1, 0)?;
    assert!(masked["text"].as_str().unwrap().contains("已隐藏"));
    assert!(!masked.to_string().contains("private-marker"));
    sel.first = 5;
    sel.last = 5;
    a.excerpt("c", "2", &sel, "last", 1)?;
    assert_eq!(a.log_page("c", "2", 2, 0)?["text"], "尾行");
    a.rebuild()?;
    let paths = [a.find("c", "1")?, a.find("c", "2")?];
    let mut items = [a.verify("c", "1")?, a.verify("c", "2")?];
    excerpts::verify_links(&paths, &items)?;
    assert!(excerpts::verify_links(&paths[1..], &items[1..]).is_err());
    if let Some(Annotation::Excerpt { reference }) = &mut items[1].records[1].annotation {
        reference.start -= 1;
    }
    assert!(excerpts::verify_links(&paths, &items).is_err());
    let token = a.contest_preview("c")?;
    let out = temp.0.join("全场副本");
    let sha = a.export_contest("c", &out, token["preview"].as_str().unwrap())?;
    drop(a);
    fs::rename(temp.root(), temp.0.join("原库离线"))?;
    assert_eq!(verify_contest(&out, &sha)?, 2);
    Ok(())
}

#[test]
fn inbox_assignment_recovery_and_isolation() -> Result<()> {
    let tmp = Temp::new();
    let a = tmp.setup()?;
    a.contest("other", "另场")?;
    a.task("other", "1", "类别", "题目")?;
    let saved = a.receive("c", Source::Attachment, &tmp.input())?;
    let id = saved["id"].as_str().unwrap();
    assert_eq!(a.receive("c", Source::Attachment, &tmp.input())?["id"], id);
    assert!(a.receive("c", Source::Usage, &tmp.input()).is_err());
    fs::write(tmp.input(), b"changed")?;
    assert_ne!(a.receive("c", Source::Attachment, &tmp.input())?["id"], id);
    fs::remove_file(tmp.input())?;
    assert_eq!(a.inbox("c", 0)?["pending"], 2);
    assert!(a.file_material("other", "1", id, "x", 0).is_err());
    assert!(a.file_material("c", "1", "../bad", "x", 0).is_err());
    let copy = a.file_material("c", "1", id, "x", 0)?;
    assert_eq!(a.file_material("c", "1", id, "x", 0)?, copy);
    assert!(a.file_material("c", "1", id, "new", 1).is_err());
    assert_eq!(a.inbox("c", 0)?["pending"], 1);
    assert_eq!(a.preflight()?["inbox_pending"], 1);
    assert_eq!(a.preflight()?["inbox_total"], 2);
    assert_eq!(fs::read(a.find("c", "1")?.join(copy.path()))?, b"report");
    a.unfile("c", "1", 1, "u", 1)?;
    assert!(a.unfile("c", "1", 1, "u2", 2).is_err());
    assert_eq!(a.inbox("c", 0)?["pending"], 2);
    a.file_material("c", "1", id, "again", 2)?;
    let backup = tmp.0.join("备份");
    let proof = a.backup(&backup)?;
    let stored = a.base("c").join("inbox").join(id).join("original.bin");
    fs::write(stored, b"broken")?;
    assert!(a.rebuild().is_err());
    assert_eq!(a.verify("c", "1")?.records.len(), 3);
    drop(a);
    let dest = tmp.0.join("恢复后");
    restore_backup(&backup, proof["manifest_sha256"].as_str().unwrap(), &dest)?;
    let restored = Archive::open(&dest)?;
    assert_eq!(restored.inbox("c", 0)?["pending"], 1);
    assert_eq!(
        restored.timeline("c", "1", 0)?["items"][2]["withdrawn"],
        true
    );
    Ok(())
}

#[test]
fn oversized_line_is_its_own_record_without_skip_or_split() -> Result<()> {
    use std::io::Write;
    let tmp = Temp::new();
    let a = tmp.setup()?;
    let path = tmp.input();
    let sync = || a.sync_log("c", "1", Source::Note, "long", &path);
    let mut line = vec![b'x'; 4 * 1024 * 1024 - 1];
    line.extend_from_slice("跨页中文".as_bytes());
    fs::write(&path, &line)?;
    let partial = sync()?;
    assert_eq!(partial["pending_bytes"], line.len());
    assert_eq!(partial["added"], false);
    assert!(a.verify("c", "1")?.records.is_empty());
    line.extend_from_slice(b"\r\n");
    {
        let mut f = fs::OpenOptions::new().append(true).open(&path)?;
        f.write_all(b"\r\nnext\n")?;
    }
    let large = sync()?;
    assert_eq!(large["to"], line.len());
    assert_eq!(large["pending_bytes"], 5);
    let next = sync()?;
    assert_eq!(next["from"], line.len());
    assert_eq!(next["pending_bytes"], 0);
    assert_eq!(next["revision"], 2);
    assert_eq!(a.log_page("c", "1", 1, 1)?["continued"], true);
    assert_eq!(a.verify("c", "1")?.records[0].sha256, digest(&line));
    let f = fs::OpenOptions::new().write(true).open(&path)?;
    let offset = next["to"].as_u64().unwrap();
    f.set_len(offset + 32 * 1024 * 1024)?;
    drop(f);
    assert!(sync().unwrap_err().to_string().contains("32 MiB"));
    assert_eq!(a.verify("c", "1")?.records.len(), 2);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(offset)?;
    fs::OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(b"last\n")?;
    assert_eq!(sync()?["from"], offset);
    assert_eq!(a.verify("c", "1")?.records.len(), 3);
    Ok(())
}

#[test]
fn local_search_uses_visible_full_lines_and_stable_pages() -> Result<()> {
    let tmp = Temp::new();
    let a = tmp.setup()?;
    a.task("c", "2", "类别", "题目")?;
    let text = format!(
        "{}{}查询 Needle <tag>\r\nPassword=secret_value\n{}",
        "普通行\n".repeat(500),
        "x".repeat(120 * 1024 - 3),
        "重复关键词\n".repeat(61)
    );
    fs::write(tmp.input(), text.as_bytes())?;
    let first = a.import("c", "1", Source::Swarm, &tmp.input(), "r1", 0)?;
    let head = a.verify("c", "1")?.head;
    let query = |q: &str, source: Option<Source>, cursor: Option<search::Cursor>| {
        a.search_logs(
            "c",
            "1",
            search::Query {
                text: q.into(),
                source,
                head: head.clone(),
                revision: 1,
                cursor,
            },
        )
    };
    assert!(query("  ", None, None).is_err());
    assert!(query("x\ny", None, None).is_err());
    let hits = query("查询 nEEdle", None, None)?;
    let row = &hits["items"][0];
    assert_eq!(row["line"], 501);
    assert_eq!(row["page"], 1);
    assert_eq!(row["sha256"], first.sha256);
    assert_eq!(row["matched"], "查询 Needle");
    assert!(row["after"].as_str().unwrap().contains("<tag>"));
    assert_eq!(query("needle", None, None)?["items"][0]["page"], 2);
    assert_eq!(
        query("查询", Some(Source::Note), None)?["items"],
        serde_json::json!([])
    );
    assert_eq!(
        query("secret_value", None, None)?["items"],
        serde_json::json!([])
    );
    assert_eq!(query("not-present-xyz", None, None)?["filtered"], 1);
    let batch = query("重复", None, None)?;
    assert_eq!(batch["items"].as_array().unwrap().len(), 40);
    fs::write(tmp.input(), "重复")?;
    a.import("c", "1", Source::Note, &tmp.input(), "r2", 1)?;
    let more = query(
        "重复",
        None,
        Some(serde_json::from_value(batch["next"].clone())?),
    )?;
    assert_eq!(more["items"].as_array().unwrap().len(), 21);
    assert_eq!(more["items"][0]["line"], 543);
    assert_eq!(more["next"], serde_json::Value::Null);
    let source = ExcerptSelection {
        task: "1".into(),
        revision: 1,
        sha256: first.sha256,
        first: 503,
        last: 503,
    };
    a.excerpt("c", "2", &source, "share", 0)?;
    let rev = a.verify("c", "2")?.head;
    let search_copy = || {
        a.search_logs(
            "c",
            "2",
            search::Query {
                text: "关键词".into(),
                source: None,
                head: rev.clone(),
                revision: 1,
                cursor: None,
            },
        )
    };
    assert_eq!(search_copy()?["items"].as_array().unwrap().len(), 1);
    a.withdraw_excerpt("c", "2", 1, "undo", 1)?;
    assert_eq!(search_copy()?["items"], serde_json::json!([]));
    assert!(
        a.search_logs(
            "c",
            "2",
            search::Query {
                text: "关键词".into(),
                source: None,
                head,
                revision: 1,
                cursor: None
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn sequence_separates_generations_counts_late_arrivals_and_hides_content() -> Result<()> {
    use std::io::Write;
    let tmp = Temp::new();
    let a = tmp.setup()?;
    let path = tmp.input();
    let sync = || a.sync_log("c", "1", Source::Note, "daily", &path);
    fs::write(&path, "\u{feff}{\"seq\":1}\r\n{\"seq\":4}\r\n")?;
    sync()?;
    let other = tmp.0.join("other.log");
    fs::write(&other, "{\"seq\":3}\n")?;
    a.sync_log("c", "1", Source::Swarm, "daily", &other)?;
    fs::OpenOptions::new().append(true).open(&path)?.write_all(
        b"{\"seq\":\"2\"}\n{\"seq\":4}\n{\"seq\":4,\"value\":9}\n{\"seq\":5,\"password\":\"private-marker\"}\n{\"seq\":7,\"seq\":9}\n{\"seq\":-1}\nmissing\n")?;
    sync()?;
    fs::write(&path, "{\"seq\":55}\n")?;
    sync()?;
    let v = a.sequence("c", "1", 3, "seq")?;
    assert_eq!(v["first_rev"], 1);
    assert_eq!(v["last_rev"], 3);
    assert_eq!(v["revisions"], 2);
    assert_eq!(v["unique"], 3);
    assert_eq!(v["late"], 1);
    assert_eq!(v["duplicates"], 1);
    assert_eq!(v["conflicts"], 1);
    assert_eq!(v["unreadable"], 3);
    assert_eq!(v["masked"], 1);
    assert_eq!(v["missing"], "1");
    assert_eq!(v["gaps"][0]["from"], "3");
    assert_eq!(v["gaps"][0]["to"], "3");
    assert!(!v.to_string().contains("private-marker"));
    let newer = a.sequence("c", "1", 4, "seq")?;
    assert_eq!(newer["generation"], 2);
    assert_eq!(newer["unique"], 1);
    assert!(a.sequence("c", "1", 4, "../seq").is_err());
    assert_eq!(a.verify("c", "1")?.records.len(), 4);
    fs::write(&path, "{\"id\":0}\n{\"id\":18446744073709551615}\n")?;
    a.import("c", "1", Source::Btfly, &path, "manual", 4)?;
    assert_eq!(
        a.sequence("c", "1", 5, "id")?["missing"],
        "18446744073709551614"
    );
    assert!(a.sequence("c", "1", 5, "seq")?["missing"].is_null());
    Ok(())
}

#[test]
fn review_export_is_bounded_private_and_verified() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let input = f.0.join("Alice-payment-private.txt");
    fs::write(
        &input,
        "outside\nvisible\nphone-to-hide\napi_key = forbidden\nmail@example.com\nlast\n",
    )?;
    a.import("c", "1", Source::Note, &input, "note", 0)?;
    a.import("c", "1", Source::Screenshot, &input, "pic", 1)?;
    a.import("c", "1", Source::Receipt, &input, "proof", 2)?;
    a.import("c", "1", Source::Usage, &input, "bill", 3)?;
    fs::write(&input, [1, 0, 3, 4])?;
    a.import("c", "1", Source::Artifact, &input, "binary", 4)?;
    let request = |items: serde_json::Value| {
        serde_json::json!({"head":a.status("c","1").unwrap()["head"],"items":items}).to_string()
    };
    let ids = request(
        serde_json::json!([{"revision":1,"first":2,"last":6,"hide":[3]},{"revision":2},{"revision":3},{"revision":5}]),
    );
    let plan = a.review_preview("c", "1", &ids)?;
    let token = plan["preview"].as_str().unwrap();
    assert_eq!(plan["manifest"]["included"].as_array().unwrap().len(), 1);
    assert_eq!(plan["manifest"]["excluded"].as_array().unwrap().len(), 4);
    let rendered = plan.to_string();
    for term in [
        "Alice",
        "outside",
        "phone-to-hide",
        "forbidden",
        "mail@example.com",
    ] {
        assert!(!rendered.contains(term));
    }
    assert!(rendered.contains("visible"));
    let out = f.0.join("review");
    let altered = request(serde_json::json!([{"revision":1}]));
    assert!(a.export_review("c", "1", &altered, token, &out).is_err());
    assert!(a.export_review("c", "1", &ids, "1.invalid", &out).is_err());
    assert!(!out.exists());
    for invalid in [
        serde_json::json!([]),
        serde_json::json!([{"revision":1},{"revision":1}]),
        serde_json::json!([{"revision":1,"hide":[50]}]),
        serde_json::json!([{"revision":1,"first":0}]),
        serde_json::json!([{"revision":20}]),
    ] {
        assert!(a.review_preview("c", "1", &request(invalid)).is_err());
    }
    assert!(
        a.export_review("c", "1", &ids, token, &f.root().join("review"))
            .is_err()
    );
    let hash = a.export_review("c", "1", &ids, token, &out)?;
    assert!(a.export_review("c", "1", &ids, token, &out).is_err());
    a.import("c", "1", Source::Report, &input, "extra", 5)?;
    assert!(
        a.export_review("c", "1", &ids, token, &f.0.join("stale"))
            .is_err()
    );
    drop(a);
    fs::rename(f.root(), f.0.join("offline"))?;
    assert_eq!(verify_review(&out, &hash)?, 1);
    let text = out.join("r00000001.txt");
    assert_eq!(
        fs::read_to_string(&text)?,
        plan["texts"]["1"].as_str().unwrap()
    );
    let hidden = out.join("private.txt");
    fs::write(&hidden, "not allowed")?;
    assert!(verify_review(&out, &hash).is_err());
    fs::remove_file(hidden)?;
    fs::write(text, "changed")?;
    assert!(verify_review(&out, &hash).is_err());
    Ok(())
}

#[test]
fn review_export_distinguishes_isolation_and_automatic_masks() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let input = f.input();
    for (i, source) in [
        Source::Receipt,
        Source::Note,
        Source::Usage,
        Source::Video,
        Source::Screenshot,
    ]
    .into_iter()
    .enumerate()
    {
        a.import("c", "1", source, &input, &format!("material{i}"), i as u64)?;
    }
    fs::write(
        &input,
        "-----BEGIN PRIVATE KEY-----\r\nnever-copy\r\n-----END PRIVATE KEY-----\r\nvisible\r\n",
    )?;
    a.import("c", "1", Source::Attachment, &input, "multi", 5)?;
    fs::write(&input, "authorization: secret")?;
    a.import("c", "1", Source::Report, &input, "all-hidden", 6)?;
    let request = |items: serde_json::Value| {
        serde_json::json!({"head":a.status("c","1").unwrap()["head"],"items":items}).to_string()
    };
    let options = request(serde_json::json!([{"revision":6,"first":2},{"revision":7}]));
    let preview = a.review_preview("c", "1", &options)?;
    let omitted = preview["manifest"]["excluded"].as_array().unwrap();
    assert_eq!(
        omitted
            .iter()
            .filter(|r| r["reason"] == "restricted")
            .count(),
        4
    );
    assert_eq!(
        omitted
            .iter()
            .filter(|r| r["reason"] == "unselected")
            .count(),
        1
    );
    assert_eq!(
        omitted.iter().filter(|r| r["reason"] == "hidden").count(),
        1
    );
    assert_eq!(preview["texts"]["6"], "[已隐藏]\n[已隐藏]\nvisible\n");
    let empty = request(serde_json::json!([{"revision":7}]));
    let token = a.review_preview("c", "1", &empty)?;
    assert!(
        a.export_review(
            "c",
            "1",
            &empty,
            token["preview"].as_str().unwrap(),
            &f.0.join("empty")
        )
        .is_err()
    );
    let out = f.0.join("review");
    let hash = a.export_review(
        "c",
        "1",
        &options,
        preview["preview"].as_str().unwrap(),
        &out,
    )?;
    assert_eq!(verify_review(&out, &hash)?, 1);
    let manifest = out.join("review-package.json");
    let mut data: serde_json::Value = json(&manifest)?;
    data["excluded"][0]["reason"] = serde_json::json!("unselected");
    fs::write(&manifest, serde_json::to_vec(&data)?)?;
    assert!(verify_review(&out, &stream(&manifest, None)?.0).is_err());
    Ok(())
}

#[test]
fn contest_plan_validates_saves_history_and_clock() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let base = a.directory().join("contests/c-c");
    let initial = a.contest_plan("c")?;
    assert!(initial["plan"].is_null());
    assert_eq!(initial["history"], json!([]));
    assert!(initial["clock"]["start_ms"].is_null());
    assert!(initial["clock"]["end_ms"].is_null());
    assert!(!base.join("plan.json").exists());

    let start = 1_700_000_000_000u64;
    let end = start + 2 * 86_400_000;
    let plan1 = json!({
        "timezone": "+08:00",
        "owner": "张三",
        "planned_start_ms": start,
        "planned_end_ms": end,
        "materials": ["题面", "附件"],
        "devices": ["屏幕", "摄像头"],
        "reminders": {"low_balance_cny": 12.5, "stale_minutes": 15, "review_todo": true, "quota_low_percent": 20},
        "notes": "跨日比赛"
    });
    let saved = a.contest_plan_set("c", &plan1.to_string())?;
    assert_eq!(saved["plan"], plan1);
    assert_eq!(saved["history"].as_array().unwrap().len(), 1);
    let first = &saved["history"][0];
    assert!(first["previous"].is_null());
    assert_eq!(
        first["changed"],
        json!([
            "timezone",
            "owner",
            "planned_start_ms",
            "planned_end_ms",
            "materials",
            "devices",
            "reminders",
            "notes"
        ])
    );
    assert!(first["at_ms"].as_u64().unwrap() > 0);
    assert!(base.join("plan.json").is_file());
    assert_eq!(
        fs::read_to_string(base.join("plan-history.jsonl"))?
            .lines()
            .count(),
        1
    );

    a.clock("c", "start", "start", 0)?;
    let with_clock = a.contest_plan("c")?;
    assert!(with_clock["clock"]["start_ms"].as_u64().unwrap() > 0);
    assert!(with_clock["clock"]["end_ms"].is_null());
    a.clock("c", "end", "end", 1)?;
    let ended = a.contest_plan("c")?;
    assert!(ended["clock"]["end_ms"].as_u64().unwrap() > 0);

    // Unknown deadline is allowed, and only changed fields are recorded.
    let mut plan2 = plan1.clone();
    plan2["owner"] = json!("李四");
    plan2["planned_end_ms"] = json!(null);
    plan2["notes"] = json!("结束时间未知");
    let saved2 = a.contest_plan_set("c", &plan2.to_string())?;
    assert_eq!(saved2["plan"], plan2);
    assert_eq!(saved2["history"].as_array().unwrap().len(), 2);
    let second = &saved2["history"][1];
    assert_eq!(
        second["changed"],
        json!(["owner", "planned_end_ms", "notes"])
    );
    assert_eq!(second["previous"], plan1);

    // Invalid fields are rejected without touching the stored plan or history.
    let invalid_cases: Vec<serde_json::Value> = vec![
        {
            let mut v = plan2.clone();
            v["extra"] = json!(1);
            v
        },
        {
            let mut v = plan2.clone();
            v["timezone"] = json!(" ");
            v
        },
        {
            let mut v = plan2.clone();
            v["timezone"] = json!("x".repeat(65));
            v
        },
        {
            let mut v = plan2.clone();
            v["owner"] = json!("x".repeat(121));
            v
        },
        {
            let mut v = plan2.clone();
            v["planned_start_ms"] = json!(end);
            v["planned_end_ms"] = json!(start);
            v
        },
        {
            let mut v = plan2.clone();
            v["materials"] = json!(vec!["x"; 101]);
            v
        },
        {
            let mut v = plan2.clone();
            v["materials"] = json!(["x".repeat(201)]);
            v
        },
        {
            let mut v = plan2.clone();
            v["devices"] = json!(vec!["x"; 101]);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["low_balance_cny"] = json!(-0.1);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["low_balance_cny"] = json!(100000.1);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["stale_minutes"] = json!(0);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["stale_minutes"] = json!(1441);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["quota_low_percent"] = json!(0);
            v
        },
        {
            let mut v = plan2.clone();
            v["reminders"]["quota_low_percent"] = json!(101);
            v
        },
        {
            let mut v = plan2.clone();
            v["notes"] = json!("x".repeat(2001));
            v
        },
        json!({"owner": "缺时区"}),
        json!({"timezone": "+08:00", "owner": "缺提醒"}),
    ];
    for (i, bad) in invalid_cases.iter().enumerate() {
        assert!(
            a.contest_plan_set("c", &bad.to_string()).is_err(),
            "case {i}"
        );
    }
    let unchanged = a.contest_plan("c")?;
    assert_eq!(unchanged["plan"], plan2);
    assert_eq!(unchanged["history"].as_array().unwrap().len(), 2);

    // History keeps only the latest 50 entries.
    for i in 0..55 {
        let mut next = plan2.clone();
        next["owner"] = json!(format!("owner-{i}"));
        a.contest_plan_set("c", &next.to_string())?;
    }
    let capped = a.contest_plan("c")?;
    assert_eq!(capped["history"].as_array().unwrap().len(), 50);
    assert_eq!(
        capped["history"][49]["previous"]["owner"],
        json!("owner-53")
    );
    assert_eq!(capped["history"][0]["previous"]["owner"], json!("owner-4"));
    assert!(a.contest_plan("missing").is_err());
    assert!(a.contest_plan_set("c", "not json").is_err());
    Ok(())
}

#[test]
fn observe_pause_resume_are_idempotent() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let path = a.directory().join("contests/c-c/observe.json");
    let paused = a.observe_pause("c")?;
    assert_eq!(paused["paused"], true);
    let since = paused["since_ms"].as_u64().unwrap();
    let updated = paused["updated_ms"].as_u64().unwrap();
    assert!(paused["note"].as_str().unwrap().contains("观察已暂停"));
    let on_disk: serde_json::Value = json(&path)?;
    assert_eq!(on_disk["paused"], true);
    assert_eq!(on_disk["since_ms"], json!(since));
    assert_eq!(on_disk["updated_ms"], json!(updated));

    let paused_again = a.observe_pause("c")?;
    assert_eq!(paused_again["paused"], true);
    assert_eq!(paused_again["since_ms"], json!(since));
    assert_eq!(paused_again["updated_ms"], json!(updated));

    let resumed = a.observe_resume("c")?;
    assert_eq!(resumed["paused"], false);
    assert!(resumed["since_ms"].is_null());
    assert!(resumed["note"].as_str().unwrap().contains("观察已恢复"));
    let resumed_at = resumed["updated_ms"].as_u64().unwrap();
    let on_disk: serde_json::Value = json(&path)?;
    assert_eq!(on_disk["paused"], false);
    assert!(on_disk["since_ms"].is_null());
    let resumed_again = a.observe_resume("c")?;
    assert_eq!(resumed_again["paused"], false);
    assert!(resumed_again["since_ms"].is_null());
    assert_eq!(resumed_again["updated_ms"], json!(resumed_at));
    assert!(a.observe_pause("missing").is_err());
    assert!(a.observe_resume("missing").is_err());
    Ok(())
}

#[test]
fn recovery_summary_covers_empty_populated_and_unreadable() -> Result<()> {
    let f = Temp::new();
    let a = Archive::init(&f.root())?;
    let empty = a.recovery_summary()?;
    assert_eq!(empty["workspace_id"], json!(a.workspace_id()));
    assert!(empty["workspace_id"].is_string());
    assert_eq!(empty["index_ok"], true);
    assert!(empty["last_record_ms"].is_null());
    assert!(empty["last_record_task"].is_null());
    assert_eq!(empty["pending_staging"], json!(0));
    assert_eq!(empty["inbox_pending"], json!(0));
    assert_eq!(empty["tasks_total"], json!(0));
    assert_eq!(empty["tasks_without_material"], json!(0));
    assert_eq!(empty["verify_bad"], json!(0));
    assert!(empty["computed_ms"].as_u64().unwrap() > 0);

    a.contest("c", "赛事")?;
    a.task("c", "1", "类别", "题目")?;
    a.task("c", "2", "类别", "题目")?;
    write_new(&f.input(), b"report")?;
    let record = a.import("c", "2", Source::Attachment, &f.input(), "k2", 0)?;
    let received = a.receive("c", Source::Attachment, &f.input())?;
    let inbox_id = received["id"].as_str().unwrap().to_string();
    let filled = a.recovery_summary()?;
    assert_eq!(filled["index_ok"], true);
    assert_eq!(filled["tasks_total"], json!(2));
    assert_eq!(filled["tasks_without_material"], json!(1));
    assert_eq!(filled["last_record_ms"], json!(record.saved_ms));
    assert_eq!(filled["last_record_task"], json!("2"));
    assert_eq!(filled["inbox_pending"], json!(1));
    assert_eq!(filled["pending_staging"], json!(0));
    assert_eq!(filled["verify_bad"], json!(0));

    a.file_material("c", "1", &inbox_id, "filing", 0)?;
    let filed = a.recovery_summary()?;
    assert_eq!(filed["tasks_without_material"], json!(0));
    assert_eq!(filed["inbox_pending"], json!(0));
    assert!(filed["last_record_ms"].as_u64().is_some());

    // A leftover staging entry and a pending commit are both reported.
    fs::create_dir(a.directory().join("staging/leftover"))?;
    let task1 = a.find("c", "1")?;
    fs::create_dir_all(task1.join(".history/pending"))?;
    let pending = a.recovery_summary()?;
    assert_eq!(pending["pending_staging"], json!(2));
    assert_eq!(pending["verify_bad"], json!(1));
    assert!(pending["inbox_pending"].is_null());
    fs::remove_dir_all(task1.join(".history/pending"))?;
    fs::remove_dir(a.directory().join("staging/leftover"))?;

    // Missing index reports index_ok=false but still best-effort reads bundles.
    fs::remove_file(a.directory().join("database/index.sqlite"))?;
    let no_index = a.recovery_summary()?;
    assert_eq!(no_index["index_ok"], false);
    assert_eq!(no_index["tasks_total"], json!(2));
    assert_eq!(no_index["tasks_without_material"], json!(0));
    assert_eq!(no_index["verify_bad"], json!(0));
    assert!(no_index["last_record_ms"].as_u64().is_some());
    Ok(())
}

#[test]
fn batch_tasks_mixed_success_failure_duplicate() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let rows = json!([
        {"task": "a", "category": "分类A", "title": "题名A"},
        {"task": "1", "category": "类别", "title": "题目"},
        {"task": "a", "category": "分类A", "title": "重复题名"},
        {"task": "Bad ID", "category": "x", "title": "y"},
        {"task": "b", "category": "", "title": "y"},
        {"task": "c", "category": "x", "title": "  "},
        {"task": "d", "category": "x", "title": "y", "extra": 1},
        {"task": "e", "category": "x"},
        {"task": "f", "category": "类".repeat(129), "title": "y"},
        {"task": "g", "category": "分类G", "title": "题名G"}
    ]);
    let out = a.batch_tasks("c", &rows.to_string())?;
    assert_eq!(out["created"], json!(["a", "g"]));
    assert_eq!(out["existing"], json!(["1"]));
    let failed = out["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 6);
    assert_eq!(
        failed
            .iter()
            .map(|v| (v["row"].as_u64().unwrap(), v["task"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        vec![
            (4, "Bad ID"),
            (5, "b"),
            (6, "c"),
            (7, "d"),
            (8, "e"),
            (9, "f"),
        ]
    );
    assert!(
        failed
            .iter()
            .all(|v| v["reason"].as_str().is_some_and(|s| !s.is_empty()))
    );
    assert_eq!(out["total"], json!(9));

    let list = a.list()?;
    let tasks = list.as_array().unwrap();
    assert_eq!(tasks.len(), 3);
    let added = tasks.iter().find(|t| t["id"] == "a").unwrap();
    assert_eq!(added["category"], "分类A");
    assert_eq!(added["title"], "题名A");
    assert_eq!(a.verify("c", "a")?.records.len(), 0);

    let again = a.batch_tasks(
        "c",
        &json!([{"task": "a", "category": "分类A", "title": "改名"}]).to_string(),
    )?;
    assert_eq!(again["created"], json!([]));
    assert_eq!(again["existing"], json!(["a"]));
    assert_eq!(again["total"], json!(1));
    assert_eq!(a.verify("c", "a")?.task.title, "题名A");

    let none = a.batch_tasks("c", "[]")?;
    assert_eq!(none["total"], json!(0));
    assert!(a.batch_tasks("c", "{}").is_err());
    assert!(a.batch_tasks("missing", "[]").is_err());
    Ok(())
}

#[test]
fn review_done_can_reopen_to_in_review() -> Result<()> {
    use ccb_domain::Review;
    let f = Temp::new();
    let a = f.setup()?;
    let done = f.0.join("done.txt");
    let reopen = f.0.join("reopen.txt");
    let empty = f.0.join("empty.txt");
    write_new(&done, "已结束复核".as_bytes())?;
    write_new(&reopen, "发现新证据，重新复核".as_bytes())?;
    write_new(&empty, b"")?;
    a.annotate(
        "c",
        "1",
        Annotation::Review {
            state: Review::Done,
        },
        &done,
        "done-key",
        0,
    )?;
    assert_eq!(a.status("c", "1")?["review"], json!("done"));
    // Reopening requires a non-empty reason file.
    assert!(
        a.annotate(
            "c",
            "1",
            Annotation::Review {
                state: Review::InReview,
            },
            &empty,
            "reopen-empty",
            1,
        )
        .is_err()
    );
    a.annotate(
        "c",
        "1",
        Annotation::Review {
            state: Review::InReview,
        },
        &reopen,
        "reopen-key",
        1,
    )?;
    let status = a.status("c", "1")?;
    assert_eq!(status["review"], json!("in-review"));
    assert_eq!(status["review_label"], json!("复核中"));
    let evidence = a.evidence("c", "1", 0)?;
    assert_eq!(evidence["items"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn batch_attach_dir_matches_duplicates_inboxes_and_is_idempotent() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "t01", "类别", "题面题")?;
    let dir = f.0.join("附件 目录");
    fs::create_dir(&dir)?;
    write_new(&dir.join("t01_题面.pdf"), b"%PDF-1")?;
    write_new(&dir.join("t01 副本.pdf"), b"%PDF-1")?;
    write_new(&dir.join("readme.txt"), b"readme")?;
    write_new(&dir.join("empty.pdf"), b"")?;
    write_new(&dir.join(".hidden.txt"), b"hidden")?;
    fs::create_dir(dir.join("sub"))?;
    write_new(&dir.join("sub").join("t01_子目录.pdf"), b"nested")?;
    let req = json!({"dir": dir.to_string_lossy(), "category": "附件目录"}).to_string();
    let out = a.batch_attach_dir("c", &req)?;
    assert_eq!(out["total"], json!(4));
    assert_eq!(out["dir"], json!(work_path(&dir)?.to_string_lossy()));
    let attached = out["attached"].as_array().unwrap();
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0]["file"], json!("t01 副本.pdf"));
    assert_eq!(attached[0]["task"], json!("t01"));
    assert_eq!(attached[0]["revision"], json!(1));
    assert_eq!(attached[0]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        out["duplicates"],
        json!([{"file": "t01_题面.pdf", "task": "t01"}])
    );
    let inboxed = out["inboxed"].as_array().unwrap();
    assert_eq!(inboxed.len(), 1);
    assert_eq!(inboxed[0]["file"], json!("readme.txt"));
    let inbox_id = inboxed[0]["id"].as_str().unwrap().to_string();
    assert_eq!(inbox_id.len(), 64);
    let skipped = out["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["file"], json!("empty.pdf"));
    assert!(skipped[0]["reason"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(a.inbox("c", 0)?["total"], json!(1));
    assert_eq!(a.verify("c", "t01")?.records.len(), 1);

    // 幂等重跑：已入档的进 duplicates，已收件的 id 不变。
    let again = a.batch_attach_dir("c", &req)?;
    assert_eq!(again["total"], json!(4));
    assert!(again["attached"].as_array().unwrap().is_empty());
    assert_eq!(again["duplicates"].as_array().unwrap().len(), 2);
    assert_eq!(again["inboxed"][0]["id"], json!(inbox_id));
    assert_eq!(a.verify("c", "t01")?.records.len(), 1);

    // 指定目标题号：未匹配的空文件外全部入该题。
    let pinned = json!({"dir": dir.to_string_lossy(), "task": "t01"}).to_string();
    let forced = a.batch_attach_dir("c", &pinned)?;
    let attached = forced["attached"].as_array().unwrap();
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0]["file"], json!("readme.txt"));
    assert_eq!(attached[0]["task"], json!("t01"));
    assert_eq!(attached[0]["revision"], json!(2));
    assert_eq!(forced["duplicates"].as_array().unwrap().len(), 2);
    assert_eq!(a.verify("c", "t01")?.records.len(), 2);

    // 非法目录与未知题号整体报错。
    assert!(
        a.batch_attach_dir("c", &json!({"dir": f.0.join("不存在")}).to_string())
            .is_err()
    );
    assert!(
        a.batch_attach_dir("c", &json!({"dir": f.input()}).to_string())
            .is_err()
    );
    assert!(
        a.batch_attach_dir("c", &json!({"dir": f.root()}).to_string())
            .is_err()
    );
    assert!(
        a.batch_attach_dir("c", &json!({"dir": a.directory()}).to_string())
            .is_err()
    );
    assert!(
        a.batch_attach_dir(
            "c",
            &json!({"dir": a.directory().join("contests")}).to_string()
        )
        .is_err()
    );
    assert!(
        a.batch_attach_dir("c", &json!({"dir": "relative/dir"}).to_string())
            .is_err()
    );
    assert!(
        a.batch_attach_dir(
            "c",
            &json!({"dir": dir.to_string_lossy(), "task": "missing"}).to_string()
        )
        .is_err()
    );
    assert!(a.batch_attach_dir("missing", &req).is_err());
    assert!(a.batch_attach_dir("c", "not json").is_err());
    Ok(())
}

#[test]
fn bloods_set_list_clear_with_unknowns() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    a.task("c", "2", "类别", "第二题")?;
    let initial = a.blood_list("c")?;
    assert_eq!(initial["entries"], json!({}));
    assert_eq!(initial["unknown"], json!(["1", "2"]));

    let set = a.blood_set("c", "1", "first", "-", "一血")?;
    assert_eq!(set["unknown"], json!(["2"]));
    assert_eq!(set["entries"]["1"]["rank"], json!("first"));
    assert_eq!(set["entries"]["1"]["at_ms"], json!(null));
    assert_eq!(set["entries"]["1"]["note"], json!("一血"));
    assert!(set["entries"]["1"]["recorded_ms"].as_u64().is_some());

    let updated = a.blood_set("c", "1", "second", "1700000000000", "")?;
    assert_eq!(updated["entries"]["1"]["rank"], json!("second"));
    assert_eq!(
        updated["entries"]["1"]["at_ms"],
        json!(1_700_000_000_000u64)
    );
    assert_eq!(updated["entries"]["1"]["note"], json!(""));
    assert_eq!(updated["unknown"], json!(["2"]));

    let empty_at = a.blood_set("c", "2", "third", "", "  备注  ")?;
    assert_eq!(empty_at["entries"]["2"]["at_ms"], json!(null));
    assert_eq!(empty_at["entries"]["2"]["note"], json!("  备注  "));
    assert_eq!(empty_at["unknown"], json!([]));

    // 落盘结构符合契约。
    let blood_file = a.base("c").join("bloods.json");
    let raw: serde_json::Value = json(&blood_file)?;
    assert_eq!(raw["schema"], json!("ccb-bloods/1"));
    assert_eq!(raw["entries"]["1"]["rank"], json!("second"));

    // 非法参数不改动已有登记。
    assert!(a.blood_set("c", "zzz", "first", "-", "").is_err());
    assert!(a.blood_set("missing", "1", "first", "-", "").is_err());
    assert!(a.blood_set("c", "1", "fourth", "-", "").is_err());
    assert!(a.blood_set("c", "1", "first", "abc", "").is_err());
    assert!(
        a.blood_set("c", "1", "first", "-", &"字".repeat(201))
            .is_err()
    );
    assert!(a.blood_set("c", "1", "first", "-", "带\n换行").is_err());
    assert!(a.blood_list("missing").is_err());
    assert!(a.blood_clear("missing", "1").is_err());
    assert!(a.blood_clear("c", "../x").is_err());
    let intact = a.blood_list("c")?;
    assert_eq!(intact["entries"]["1"]["rank"], json!("second"));
    assert_eq!(intact["entries"]["2"]["rank"], json!("third"));

    // 200 字备注边界允许。
    let maxed = a.blood_set("c", "2", "second", "-", &"字".repeat(200))?;
    assert_eq!(
        maxed["entries"]["2"]["note"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        200
    );

    // 清除后未知列表回归，重复清除成功。
    let cleared = a.blood_clear("c", "1")?;
    assert!(cleared["entries"].get("1").is_none());
    assert_eq!(cleared["unknown"], json!(["1"]));
    assert_eq!(a.blood_clear("c", "1")?, cleared);
    assert_eq!(a.blood_clear("c", "zzz")?, cleared);
    assert_eq!(a.blood_list("c")?, cleared);

    // 损坏的血联文件拒绝读取。
    fs::write(&blood_file, b"{}")?;
    assert!(a.blood_list("c").is_err());
    Ok(())
}

#[test]
fn wp_verified_snapshot_layers_and_labels() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    // 尚无核验记录：如实无数据，不伪造
    let before = a.status("c", "1")?;
    assert_eq!(before["wp_verified"]["state"], "none");
    assert!(before["wp_verified"]["sha256"].is_null());
    assert!(before["wp_verified"]["verified_ms"].is_null());
    assert!(before["wp_verified"]["revision"].is_null());
    assert_eq!(before["wp_verified"]["label"], "尚无核验快照");
    assert_eq!(before["wp_layers"]["draft"]["present"], true);
    assert_eq!(before["wp_layers"]["draft"]["matches_generated"], true);
    assert!(before["wp_layers"]["draft"]["sha256"].is_string());
    assert_eq!(before["wp_layers"]["formal"]["present"], false);
    assert!(before["wp_layers"]["formal"]["sha256"].is_null());
    assert_eq!(before["wp_layers"]["verified"], before["wp_verified"]);

    // 正式稿 + 核验页导出 → 已核验稿快照落盘
    let dir = a.find("c", "1")?;
    let formal_text = "# WP 正式稿\n\n第一版\n";
    fs::write(dir.join(FORMAL), formal_text)?;
    a.import("c", "1", Source::Note, &f.input(), "n1", 0)?;
    let head = a.verify("c", "1")?.head;
    let dest = f.0.join("WP核对.html");
    let exported = a.wp_file("c", "1", &head, &dest)?;
    assert!(exported["revision"].is_u64());
    assert!(exported["verified_ms"].is_u64());
    assert_eq!(exported["verified"]["revision"], exported["revision"]);
    assert_eq!(exported["verified"]["sha256"], exported["sha256"]);
    let formal_sha = digest(formal_text.as_bytes());
    assert_eq!(exported["verified"]["formal"]["sha256"], json!(formal_sha));
    assert!(dir.join("10-WP/.wp-verified.json").is_file());

    let after = a.status("c", "1")?;
    assert_eq!(after["wp_verified"]["state"], "verified");
    assert_eq!(after["wp_verified"]["sha256"], exported["sha256"]);
    assert_eq!(after["wp_verified"]["revision"], after["revision"]);
    assert_eq!(after["wp_verified"]["verified_ms"], exported["verified_ms"]);
    assert_eq!(after["wp_verified"]["formal_sha256"], json!(formal_sha));
    assert_eq!(
        after["wp_verified"]["current_formal_sha256"],
        json!(formal_sha)
    );
    assert_eq!(after["wp_verified"]["revision_current"], true);
    assert_eq!(after["wp_verified"]["formal_unchanged"], true);
    assert_eq!(after["wp_verified"]["stale_reasons"], json!([]));
    assert!(
        after["wp_verified"]["label"]
            .as_str()
            .unwrap()
            .contains("已核验稿"),
        "{}",
        after["wp_verified"]
    );
    assert_eq!(after["wp_layers"]["formal"]["present"], true);
    assert_eq!(after["wp_layers"]["formal"]["sha256"], json!(formal_sha));
    assert_eq!(after["wp_layers"]["verified"], after["wp_verified"]);
    assert_eq!(after["wp_layers"]["draft"]["present"], true);

    // snapshot_for 与 status 一致输出快照与标签
    let snap = a.snapshot_for(Some(("c", "1")))?;
    let row = snap["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["task"] == json!("1"))
        .unwrap();
    assert_eq!(row["wp_verified"]["state"], "verified");
    assert_eq!(row["wp_layers"]["verified"]["state"], "verified");

    // 修改正式稿：快照过期，但不丢弃记录的旧摘要
    fs::write(dir.join(FORMAL), "# WP 正式稿\n\n第二版\n")?;
    let changed = a.status("c", "1")?;
    assert_eq!(changed["wp_verified"]["state"], "stale");
    assert_eq!(changed["wp_verified"]["formal_unchanged"], false);
    assert_eq!(
        changed["wp_verified"]["stale_reasons"],
        json!(["formal_changed"])
    );
    assert!(
        changed["wp_verified"]["label"]
            .as_str()
            .unwrap()
            .contains("过期")
    );
    assert_eq!(changed["wp_verified"]["formal_sha256"], json!(formal_sha));
    assert_ne!(
        changed["wp_verified"]["current_formal_sha256"],
        json!(formal_sha)
    );

    // 恢复正式稿并重新核验；新增材料后快照标为“材料已更新”
    fs::write(dir.join(FORMAL), formal_text)?;
    let head = a.verify("c", "1")?.head;
    let dest2 = f.0.join("WP核对2.html");
    a.wp_file("c", "1", &head, &dest2)?;
    assert_eq!(a.status("c", "1")?["wp_verified"]["state"], "verified");
    a.import("c", "1", Source::Note, &f.input(), "n2", 1)?;
    let moved = a.status("c", "1")?;
    assert_eq!(moved["wp_verified"]["state"], "stale");
    assert_eq!(moved["wp_verified"]["revision_current"], false);
    assert_eq!(
        moved["wp_verified"]["stale_reasons"],
        json!(["archive_changed"])
    );
    assert!(
        moved["wp_verified"]["label"]
            .as_str()
            .unwrap()
            .contains("材料已更新")
    );
    Ok(())
}

#[test]
fn wp_verified_legacy_and_corrupt_records_degrade_without_error() -> Result<()> {
    let f = Temp::new();
    let a = f.setup()?;
    let dir = a.find("c", "1")?;
    fs::write(dir.join(FORMAL), "手写正式稿")?;
    let snap = dir.join("10-WP/.wp-verified.json");

    // 旧记录：只有 sha256/revision/verified_ms（缺 head/draft/formal 字段）
    let legacy = json!({
        "schema": "ccb-wp-verified/1",
        "sha256": "a".repeat(64),
        "revision": 0,
        "verified_ms": 1_700_000_000_000u64
    });
    fs::write(&snap, serde_json::to_vec(&legacy)?)?;
    let legacy_status = a.status("c", "1")?;
    assert_eq!(legacy_status["wp_verified"]["state"], "stale");
    assert_eq!(
        legacy_status["wp_verified"]["stale_reasons"],
        json!(["snapshot_incomplete"])
    );
    assert_eq!(
        legacy_status["wp_verified"]["sha256"],
        json!("a".repeat(64))
    );
    assert!(legacy_status["wp_verified"]["revision_current"].is_null());
    assert!(
        legacy_status["wp_verified"]["label"]
            .as_str()
            .unwrap()
            .contains("不完整")
    );

    // 缺少 schema 的旧记录仍能读取已知字段
    let head = a.verify("c", "1")?.head;
    fs::write(
        &snap,
        serde_json::to_vec(
            &json!({"sha256": "b".repeat(64), "revision": 0, "head": head, "verified_ms": 1u64}),
        )?,
    )?;
    let partial = a.status("c", "1")?;
    assert_eq!(partial["wp_verified"]["state"], "stale");
    assert_eq!(partial["wp_verified"]["sha256"], json!("b".repeat(64)));

    // 坏字段类型与坏 JSON 均降级，不报错不伪造
    fs::write(
        &snap,
        br#"{"schema":"ccb-wp-verified/1","revision":"x","formal":[],"sha256":123}"#,
    )?;
    let bad_fields = a.status("c", "1")?;
    assert_eq!(bad_fields["wp_verified"]["state"], "none");
    assert!(bad_fields["wp_verified"]["sha256"].is_null());

    fs::write(&snap, b"{not json")?;
    let corrupt = a.status("c", "1")?;
    assert_eq!(corrupt["wp_verified"]["state"], "none");
    assert_eq!(corrupt["wp_verified"]["label"], "尚无核验快照");

    // 未知 schema 不当作本版本快照
    fs::write(
        &snap,
        br#"{"schema":"other/9","sha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","revision":0,"verified_ms":1}"#,
    )?;
    assert_eq!(a.status("c", "1")?["wp_verified"]["state"], "none");

    // 坏记录不阻止重新核验：重新导出后恢复 verified
    let out = f.0.join("WP.html");
    let result = a.wp_file("c", "1", &head, &out)?;
    assert_eq!(
        result["verified"]["formal"]["sha256"],
        json!(digest("手写正式稿".as_bytes()))
    );
    assert_eq!(a.status("c", "1")?["wp_verified"]["state"], "verified");
    Ok(())
}
