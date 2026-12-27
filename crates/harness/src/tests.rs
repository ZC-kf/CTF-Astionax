use crate::automation;
use crate::presets;
use crate::settings;
use crate::store;
use crate::tools;
use crate::{agent, handles, request};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn temp_layout() -> (Layout, PathBuf) {
    let base = std::env::temp_dir()
        .join(format!(
            "ccb-harness-test-{}-{}",
            std::process::id(),
            store::now_ms()
        ))
        .join(store::random_hex());
    fs::create_dir_all(&base).unwrap();
    (Layout::from_base(&base), base)
}

fn registry_names() -> BTreeSet<String> {
    tools::registry()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn builtin_presets_are_complete() {
    assert_eq!(presets::BUILTIN_SKILLS.len(), 10);
    let expected = [
        "match-brief",
        "material-tidy",
        "task-file-audit",
        "review-assist",
        "bulk-import",
        "contest-export",
        "wp-draft",
        "handoff-to-btfly",
        "swarm-duty",
        "settings-helper",
    ];
    let names = registry_names();
    let mut seen = BTreeSet::new();
    for skill in presets::BUILTIN_SKILLS {
        assert!(seen.insert(skill.name));
        assert!(expected.contains(&skill.name), "unexpected {}", skill.name);
        let meta = presets::parse_skill(skill.content).expect(skill.name);
        assert_eq!(meta.field("name"), Some(skill.name));
        for key in ["description", "trigger", "risk", "inputs", "output"] {
            assert!(
                meta.field(key).is_some_and(|v| !v.is_empty()),
                "{} {}",
                skill.name,
                key
            );
        }
        assert_eq!(meta.field("version"), Some("1"));
        assert_eq!(meta.field("source"), Some("builtin"));
        assert!(matches!(meta.field("risk"), Some("T0" | "T1" | "T2")));
        let tool_list = meta.tools();
        assert!(!tool_list.is_empty());
        for name in &tool_list {
            assert!(
                names.contains(name),
                "{} references unknown tool {}",
                skill.name,
                name
            );
        }
        assert!(
            skill.content.contains("步骤"),
            "{} missing 步骤",
            skill.name
        );
        assert!(
            skill.content.contains("安全边界"),
            "{} missing 安全边界",
            skill.name
        );
        assert!(
            skill.content.contains("输出格式"),
            "{} missing 输出格式",
            skill.name
        );
        assert!(
            !skill.content.contains("terminal"),
            "{} mentions terminal",
            skill.name
        );
        assert!(
            !skill.content.contains("settings_set"),
            "{} mentions settings_set",
            skill.name
        );
    }
    for name in expected {
        assert!(seen.contains(name), "missing skill {name}");
    }
    let exps = presets::default_experiences(1000);
    assert_eq!(exps.len(), 5);
    for (i, exp) in exps.iter().enumerate() {
        assert_eq!(exp["id"], format!("e{:04}", i + 1));
        assert_eq!(exp["confidence"], "confirmed");
        assert_eq!(exp["scope"], "global");
        assert_eq!(exp["source"], "preset");
        assert_eq!(exp["enabled"], true);
        assert_eq!(exp["created_ms"], 1000 + i as u64);
        assert!(exp["trigger"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(exp["lesson"].as_str().is_some_and(|s| !s.is_empty()));
    }
}

#[test]
fn tool_registry_has_unique_tiers_and_args() {
    let registry = tools::registry();
    assert_eq!(registry["ok"], true);
    let rows = registry["tools"].as_array().unwrap();
    assert!(rows.len() >= 40);
    let mut names = BTreeSet::new();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        assert!(names.insert(name.to_string()), "duplicate tool {name}");
        let tier = row["tier"].as_str().unwrap();
        assert!(matches!(tier, "T0" | "T1" | "T2"));
        assert_eq!(row["confirm"], tier == "T2");
        assert!(row["label"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(row["description"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(row["args"].is_object());
        assert_eq!(tools::tier_of(name), Some(tier));
    }
    for expected in [
        "snapshot",
        "list_tasks",
        "task_detail",
        "contest_plan",
        "observe_state",
        "handoff_view",
        "preflight",
        "recovery_summary",
        "inbox_list",
        "skill_list",
        "skill_load",
        "experience_search",
        "knowledge_search",
        "knowledge_read",
        "web_search",
        "settings_list",
        "model_status",
        "btfly_status",
        "swarm_status",
        "automation_get",
        "observe_pause",
        "observe_resume",
        "contest_plan_set",
        "handoff_create",
        "handoff_dispatch",
        "handoff_collect",
        "handoff_cancel",
        "handoff_tick",
        "rebuild",
        "batch_tasks",
        "file_inbox_item",
        "unfile_entry",
        "review_set",
        "export_contest",
        "set_automation",
        "swarm_send_message",
        "wp_draft",
        "handoff_config",
        "handoff_submit",
        "batch_attach_dir",
        "btfly_start",
        "btfly_abort",
        "swarm_start",
        "swarm_stop",
    ] {
        assert!(names.contains(expected), "missing tool {expected}");
    }
    assert!(tools::is_t2("wp_draft"));
    assert!(tools::is_t2("handoff_submit"));
    assert!(!tools::is_t2("observe_pause"));
    for read_only in ["knowledge_search", "knowledge_read", "web_search"] {
        assert_eq!(tools::tier_of(read_only), Some("T0"), "{read_only}");
        assert!(!tools::is_t2(read_only));
    }
    assert_eq!(tools::tier_of("nope"), None);
    let row = |name: &str| {
        rows.iter()
            .find(|r| r["name"] == name)
            .unwrap_or_else(|| panic!("missing tool {name}"))
    };
    let keys = |name: &str| {
        let mut keys: Vec<String> = row(name)["args"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    };
    assert_eq!(keys("knowledge_search"), ["family", "limit", "query"]);
    assert_eq!(keys("knowledge_read"), ["id"]);
    assert_eq!(keys("web_search"), ["limit", "query"]);
    assert!(
        row("knowledge_search")["description"]
            .as_str()
            .unwrap()
            .contains("知识库")
    );
    assert!(
        row("web_search")["description"]
            .as_str()
            .unwrap()
            .contains("联网")
    );
}

#[test]
fn parse_skill_handles_frontmatter_and_errors() {
    let meta = presets::parse_skill(
        "---\nname: demo-skill\ndescription: \"示例\"\ntools: [snapshot, list_tasks]\nrisk: T0\n---\n## 步骤\n- 做事\n",
    )
    .unwrap();
    assert_eq!(meta.field("name"), Some("demo-skill"));
    assert_eq!(meta.field("description"), Some("示例"));
    assert_eq!(
        meta.tools(),
        vec!["snapshot".to_string(), "list_tasks".to_string()]
    );
    assert!(meta.body.contains("## 步骤"));
    let meta = presets::parse_skill(
        "---\nname: block-tools\ntools:\n  - observe_pause\n  - review_set\n---\nbody\n",
    )
    .unwrap();
    assert_eq!(
        meta.tools(),
        vec!["observe_pause".to_string(), "review_set".to_string()]
    );
    assert!(presets::parse_skill("no frontmatter").is_none());
    assert!(presets::parse_skill("---\nname: open\nno close\n").is_none());
    assert!(presets::parse_skill("").is_none());
}

#[test]
fn sanitize_for_model_removes_windows_paths_and_truncates() {
    let text = "读取 C:\\Users\\Example\\secret\\flag.txt 与 D:/work/data.bin 以及 \\\\server\\share\\x 后回答";
    let clean = store::sanitize_for_model(text);
    assert!(clean.contains("[路径已省略]"));
    assert!(!clean.contains("C:"));
    assert!(!clean.contains("D:"));
    assert!(!clean.contains("server"));
    assert_eq!(clean.matches("[路径已省略]").count(), 3);
    assert!(clean.contains("后回答"));
    assert_eq!(
        store::sanitize_for_model("普通文本 http://127.0.0.1:8080/msg"),
        "普通文本 http://127.0.0.1:8080/msg"
    );
    let long = "长".repeat(5000);
    let cut = store::sanitize_for_model(&long);
    assert!(cut.chars().count() <= store::SANITIZE_MAX_CHARS);
    assert!(cut.ends_with('…'));
    let nested =
        store::sanitize_json(&json!({"a": ["E:/x/y", "flag{ok}"], "b": {"c": "C:\\temp\\z"}}));
    assert_eq!(nested["a"][1], "flag{ok}");
    assert_eq!(nested["a"][0], "[路径已省略]");
    assert_eq!(nested["b"]["c"], "[路径已省略]");
}

#[test]
fn ensure_seeded_creates_defaults_without_overwriting() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let dir = store::harness_dir(&layout);
    for rel in [
        "presets.json",
        "skills-state.json",
        "experiences.jsonl",
        "rules.md",
        "automation.json",
        "policy.json",
        "state.json",
    ] {
        assert!(dir.join(rel).is_file(), "missing {rel}");
    }
    let skills = fs::read_dir(store::skills_dir(&layout)).unwrap().count();
    assert_eq!(skills, 10);
    let exps = store::read_jsonl(&store::experiences_path(&layout));
    assert_eq!(exps.len(), 5);
    let auto = store::read_automation(&layout);
    assert_eq!(auto["schema"], "ccb-harness-auto/1");
    assert_eq!(auto["auto_handoff_btfly"], true);
    assert_eq!(auto["paused"], false);
    assert_eq!(auto["defaults_version"], store::AUTO_DEFAULTS_VERSION);
    assert_eq!(auto["tick_seconds"], 20);
    assert_eq!(auto["max_steps"], 6);
    assert_eq!(auto["swarm_msg_port"], 9400);
    let policy = store::read_policy(&layout);
    assert_eq!(policy["schema"], "ccb-harness-policy/1");
    assert_eq!(policy["allow"], json!([]));
    let state = store::read_state(&layout);
    assert_eq!(state["schema"], "ccb-harness-state/1");
    assert!(state["btfly"].is_object());
    assert_eq!(state["last_auto_tick_ms"], 0);
    // 用户改过的内容不会被重新补种子覆盖
    store::write_rules(&layout, "自定义规则\n").unwrap();
    store::merge_automation(&layout, &json!({"tick_seconds": 7})).unwrap();
    store::ensure_seeded(&layout).unwrap();
    assert_eq!(store::read_rules(&layout), "自定义规则\n");
    assert_eq!(store::read_automation(&layout)["tick_seconds"], 7);
    assert_eq!(
        fs::read_dir(store::skills_dir(&layout)).unwrap().count(),
        10
    );
}

#[test]
fn session_events_roundtrip_and_validation() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    assert!(store::valid_session_id("s20261225-010203-ab12"));
    assert!(store::valid_session_id("sess-01"));
    assert!(!store::valid_session_id("short"));
    assert!(!store::valid_session_id("../sessions/x"));
    assert!(!store::valid_session_id("sess_01"));
    let id = store::session_id_at(store::now_ms());
    agent::push_event(
        &layout,
        &id,
        json!({"type": "user", "text": "帮我查看赛况与导出进度"}),
    )
    .unwrap();
    agent::push_event(&layout, &id, json!({"type": "tool", "tool": "snapshot", "args": {}, "tier": "T0", "ok": true, "summary": "ok", "duration_ms": 1})).unwrap();
    agent::push_event(&layout, &id, json!({"type": "assistant", "text": "已完成"})).unwrap();
    let events = agent::read_events(&layout, &id);
    assert_eq!(events.len(), 3);
    assert!(events.iter().all(|ev| ev["ts"].as_u64().is_some()));
    assert_eq!(events[0]["text"], "帮我查看赛况与导出进度");
    let list = agent::session_list(&layout).unwrap();
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], id.as_str());
    assert_eq!(rows[0]["events"], 3);
    assert_eq!(rows[0]["title"], "帮我查看赛况与导出进度");
    let got = agent::session_get(&layout, &json!({"id": id})).unwrap();
    assert_eq!(got["events"].as_array().unwrap().len(), 3);
    assert!(agent::session_get(&layout, &json!({"id": "../x"})).is_err());
    assert!(agent::session_get(&layout, &json!({"id": "absent-01"})).is_err());
    let cancelled = agent::cancel(&layout, &json!({"session": id})).unwrap();
    assert_eq!(cancelled["ok"], true);
    assert!(
        store::sessions_dir(&layout)
            .join(format!("{id}.cancel"))
            .is_file()
    );
    assert!(agent::cancel(&layout, &json!({"session": "../bad"})).is_err());
    // 损坏行按缺失/忽略处理，不崩溃
    let path = store::sessions_dir(&layout).join(format!("{id}.jsonl"));
    let mut raw = fs::read_to_string(&path).unwrap();
    raw.push_str("not json\n");
    fs::write(&path, raw).unwrap();
    assert_eq!(agent::read_events(&layout, &id).len(), 3);
}

#[test]
fn session_delete_removes_only_target_and_rejects_bad_ids() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let first = store::session_id_at(store::now_ms());
    let second = "s20261225-010203-ab12".to_string();
    for (id, text) in [(&first, "第一个会话"), (&second, "第二个会话")] {
        agent::push_event(&layout, id, json!({"type": "user", "text": text})).unwrap();
    }
    agent::cancel(&layout, &json!({"session": first})).unwrap();
    let jobs = store::harness_dir(&layout).join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    store::write_json(
        &jobs.join("j1.json"),
        &json!({"state": "done", "session": first}),
    )
    .unwrap();
    fs::write(jobs.join("j1.jsonl"), b"{}\n").unwrap();
    store::write_json(
        &jobs.join("j2.json"),
        &json!({"state": "done", "session": second}),
    )
    .unwrap();

    assert!(agent::session_delete(&layout, &json!({"sessionId": "../sessions/x"})).is_err());
    assert!(agent::session_delete(&layout, &json!({"sessionId": "absent-01"})).is_err());
    assert!(agent::session_delete(&layout, &json!({})).is_err());

    let removed = agent::session_delete(&layout, &json!({"sessionId": first})).unwrap();
    assert_eq!(removed["ok"], true);
    assert_eq!(removed["session"], first.as_str());
    assert_eq!(removed["removed_jobs"], 1);
    assert!(
        !store::sessions_dir(&layout)
            .join(format!("{first}.jsonl"))
            .exists()
    );
    assert!(
        !store::sessions_dir(&layout)
            .join(format!("{first}.cancel"))
            .exists()
    );
    assert!(!jobs.join("j1.json").exists());
    assert!(!jobs.join("j1.jsonl").exists());
    // 其他会话与关联任务不受影响
    assert!(
        store::sessions_dir(&layout)
            .join(format!("{second}.jsonl"))
            .is_file()
    );
    assert_eq!(agent::read_events(&layout, &second).len(), 1);
    assert!(jobs.join("j2.json").is_file());
    assert!(agent::session_delete(&layout, &json!({"sessionId": first})).is_err());
}

#[test]
fn knowledge_and_web_tools_dispatch_and_validate_args() {
    let (layout, base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let root = base.join("ws");
    drop(ccb_archive::Archive::init(&root).unwrap());
    let secret = base.join("secret");
    fs::create_dir_all(&secret).unwrap();
    let host = tools::Host {
        layout: &layout,
        secret_dir: &secret,
        root: &root,
        workspace_id: "",
        archive: None,
        archive_lock: None,
    };
    let ws = tools::Workspace::open_direct(&root, "").unwrap();
    let failed = |tool: &str, args: Value| {
        let r = tools::execute(&host, &ws, tool, &args);
        assert_eq!(r["ok"], false, "{tool} {args}");
        r["error"].as_str().unwrap_or("").to_string()
    };
    assert!(failed("knowledge_search", json!({})).contains("缺少必填参数：query"));
    assert!(failed("knowledge_read", json!({})).contains("缺少必填参数：id"));
    assert!(failed("web_search", json!({})).contains("缺少必填参数：query"));
    assert!(failed("knowledge_search", json!({"query": "x", "limit": "bad"})).contains("limit"));
    // 临时布局没有安装知识库目录：分发会真正调用档案接口并给出明确失败。
    assert!(failed("knowledge_search", json!({"query": "xctf"})).contains("知识库检索失败"));
    assert!(failed("knowledge_read", json!({"id": "missing-node"})).contains("知识库"));
}

#[test]
fn skills_list_load_save_and_state() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let list = agent::skill_list(&layout).unwrap();
    assert_eq!(list["skills"].as_array().unwrap().len(), 10);
    let first = &list["skills"][0];
    assert_eq!(first["source"], "builtin");
    assert_eq!(first["enabled"], true);
    let loaded = agent::skill_load(&layout, &json!({"name": "match-brief"})).unwrap();
    assert!(loaded["content"].as_str().unwrap().contains("步骤"));
    assert!(agent::skill_load(&layout, &json!({"name": "../etc"})).is_err());
    assert!(agent::skill_load(&layout, &json!({"name": "absent-skill"})).is_err());
    let saved = agent::skill_save(
        &layout,
        &json!({"name": "my-skill", "content": "---\nname: my-skill\ndescription: 自建\ntrigger: 测试\n---\n## 步骤\n1. 只读\n"}),
    )
    .unwrap();
    assert_eq!(saved["name"], "my-skill");
    assert_eq!(saved["source"], "user");
    assert_eq!(saved["enabled"], true);
    let off = agent::skill_save(&layout, &json!({"name": "my-skill", "enabled": false})).unwrap();
    assert_eq!(off["enabled"], false);
    let list = agent::skill_list(&layout).unwrap();
    let row = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "my-skill")
        .unwrap();
    assert_eq!(row["enabled"], false);
    assert_eq!(row["source"], "user");
    assert!(
        agent::skill_save(
            &layout,
            &json!({"name": "Bad_Name", "content": "---\n---\n"})
        )
        .is_err()
    );
    assert!(agent::skill_save(&layout, &json!({"name": "no-front"})).is_err());
    assert!(
        agent::skill_save(
            &layout,
            &json!({"name": "bad-front", "content": "no frontmatter"})
        )
        .is_err()
    );
    assert!(
        agent::skill_save(&layout, &json!({"name": "missing-skill", "enabled": true})).is_err()
    );
    let too_long = format!("---\nname: big\n---\n{}", "字".repeat(20001));
    assert!(
        agent::skill_save(&layout, &json!({"name": "big-skill", "content": too_long})).is_err()
    );
}

#[test]
fn experiences_search_save_and_candidates() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let list = agent::experience_list(&layout).unwrap();
    assert_eq!(list["count"], 5);
    let has = agent::experience_search(&layout, &json!({"query": "导出"})).unwrap();
    let items = has["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "e0002");
    assert_eq!(items[0]["uses"], 1);
    assert!(items[0]["last_used_ms"].as_u64().unwrap() > 0);
    let rerun = agent::experience_search(&layout, &json!({"query": "导出", "limit": 1})).unwrap();
    assert_eq!(rerun["items"][0]["uses"], 2);
    assert!(
        agent::experience_search(&layout, &json!({"query": "导出", "limit": 99})).unwrap()["items"]
            .as_array()
            .unwrap()
            .len()
            <= 8
    );
    let created = agent::experience_save(
        &layout,
        &json!({"trigger": "用户偏好", "lesson": "导出前先跑体检", "confidence": "candidate"}),
    )
    .unwrap();
    let new_id = created["experience"]["id"].as_str().unwrap().to_string();
    assert_eq!(new_id, "e0006");
    assert_eq!(created["experience"]["scope"], "global");
    assert_eq!(created["experience"]["confidence"], "candidate");
    // 候选不参与 experience-search（无 query 走最近 confirmed top 4）
    let no_query = agent::experience_search(&layout, &json!({})).unwrap();
    let ids: Vec<&str> = no_query["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert!(!ids.contains(&new_id.as_str()));
    assert!(ids.len() <= 4);
    let confirmed =
        agent::experience_save(&layout, &json!({"id": new_id, "confidence": "confirmed"})).unwrap();
    assert_eq!(confirmed["experience"]["confidence"], "confirmed");
    let after = agent::experience_search(&layout, &json!({})).unwrap();
    let ids: Vec<&str> = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&new_id.as_str()));
    assert!(agent::experience_save(&layout, &json!({"trigger": "", "lesson": "x"})).is_err());
    assert!(
        agent::experience_save(&layout, &json!({"trigger": "t", "lesson": "x".repeat(501)}))
            .is_err()
    );
    assert!(agent::experience_save(&layout, &json!({"id": "e9999", "lesson": "x"})).is_err());
    assert!(agent::experience_save(&layout, &json!({"id": new_id, "confidence": "bad"})).is_err());
    assert!(agent::experience_save(&layout, &json!({"delete": true, "id": new_id})).is_ok());
    assert!(agent::experience_save(&layout, &json!({"delete": true, "id": new_id})).is_err());
    let final_list = agent::experience_list(&layout).unwrap();
    assert_eq!(final_list["count"], 5);
}

#[test]
fn policy_set_validates_tier_and_persists() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    assert_eq!(
        agent::policy_get(&layout).unwrap()["policy"]["allow"],
        json!([])
    );
    assert!(!store::policy_allows(&layout, "wp_draft"));
    assert!(agent::policy_set(&layout, &json!({"tool": "snapshot", "allow": true})).is_err());
    assert!(agent::policy_set(&layout, &json!({"tool": "nope", "allow": true})).is_err());
    assert!(agent::policy_set(&layout, &json!({"tool": "wp_draft"})).is_err());
    let set = agent::policy_set(&layout, &json!({"tool": "wp_draft", "allow": true})).unwrap();
    assert_eq!(set["ok"], true);
    assert_eq!(set["policy"]["allow"], json!(["wp_draft"]));
    assert!(store::policy_allows(&layout, "wp_draft"));
    let cleared = agent::policy_set(&layout, &json!({"tool": "wp_draft", "allow": false})).unwrap();
    assert_eq!(cleared["policy"]["allow"], json!([]));
    assert!(!store::policy_allows(&layout, "wp_draft"));
}

#[test]
fn settings_validation_rejects_bad_changes_without_side_effects() {
    let view = json!({"groups": [{"id": "g", "label": "G", "items": [
        {"key": "ok.bool", "label": "b", "value": false, "type": "bool", "editable": true, "requires_form": null, "risk": "T1", "effect": "immediate"},
        {"key": "ok.int", "label": "i", "value": 5, "type": "int", "editable": true, "requires_form": null, "risk": "T1", "effect": "immediate", "min": 5, "max": 900},
        {"key": "ro.items", "label": "r", "value": 1, "type": "int", "editable": false, "requires_form": null, "risk": "T0", "effect": "immediate"},
        {"key": "models.console.secret", "label": "s", "value": null, "type": "string", "editable": false, "requires_form": "models", "risk": "T0", "effect": "immediate"},
        {"key": "prefs.exports_dir", "label": "p", "value": null, "type": "string", "editable": true, "requires_form": null, "risk": "T2", "effect": "immediate"},
        {"key": "plan.c1.timezone", "label": "tz", "value": "+08:00", "type": "string", "editable": true, "requires_form": null, "risk": "T1", "effect": "immediate"}
    ]}]});
    let err = |key: &str, value: Value| settings::validate_view(&view, key, &value);
    assert!(err("nope", json!(1)).unwrap().contains("未知设置项"));
    assert!(err("ro.items", json!(2)).unwrap().contains("只读"));
    assert!(
        err("models.console.secret", json!("sk-x"))
            .unwrap()
            .contains("界面表单")
    );
    assert!(err("ok.int", json!(4)).unwrap().contains("不能小于"));
    assert!(err("ok.int", json!(901)).unwrap().contains("不能大于"));
    assert!(err("ok.int", json!("x")).is_some());
    assert!(err("ok.int", json!(5.5)).is_some());
    assert!(err("ok.int", json!(5)).is_none());
    assert!(err("ok.int", json!(null)).is_some());
    assert!(err("ok.bool", json!("yes")).is_some());
    assert!(err("ok.bool", json!(true)).is_none());
    assert!(
        err("prefs.exports_dir", json!("relative\\dir"))
            .unwrap()
            .contains("绝对路径")
    );
    assert!(err("prefs.exports_dir", json!("")).is_some());
    assert!(err("prefs.exports_dir", json!("C:\\backup")).is_none());
    assert!(err("plan.c1.timezone", json!(null)).is_none());
    assert!(err("plan.c1.timezone", json!("+08:00")).is_none());
    // 校验不写入任何文件（settings-list / settings-set 的真实落盘由 E2E 覆盖）
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    assert!(settings::validate_view(&view, "ok.int", &json!(100)).is_none());
    assert!(!store::harness_dir(&layout).join("settings").exists());
}

#[test]
fn model_reply_parser_is_tolerant() {
    let parsed = agent::parse_model_reply(
        "```json\n{\"say\":\"先查赛况\",\"done\":false,\"actions\":[{\"tool\":\"snapshot\",\"args\":{}}]}\n```",
    );
    assert!(!parsed.plain);
    assert_eq!(parsed.say, "先查赛况");
    assert!(!parsed.done);
    assert_eq!(parsed.actions.len(), 1);
    assert_eq!(parsed.actions[0]["tool"], "snapshot");
    let plain = agent::parse_model_reply("直接给用户的最终回答");
    assert!(plain.plain);
    assert_eq!(plain.say, "直接给用户的最终回答");
    assert!(plain.done);
    assert!(plain.actions.is_empty());
    let ask = agent::parse_model_reply("{\"say\":\"需要确认\",\"ask\":\"导出目录用哪个？\"}");
    assert!(!ask.plain);
    assert_eq!(ask.ask, "导出目录用哪个？");
    assert!(!ask.done);
    let raw = agent::parse_model_reply("{\"done\":true,\"say\":\"完成\"}");
    assert!(!raw.plain);
    assert!(raw.done);
    assert_eq!(raw.say, "完成");
    let text_array = agent::parse_model_reply("[1,2,3]");
    assert!(text_array.plain);
    assert_eq!(text_array.say, "[1,2,3]");
    let unknown_obj = agent::parse_model_reply("{\"foo\":\"bar\"}");
    assert!(unknown_obj.plain);
    let no_done = agent::parse_model_reply("{\"actions\":[{\"tool\":\"snapshot\"}]}");
    assert!(!no_done.done);
    let default_done = agent::parse_model_reply("{\"say\":\"好了\"}");
    assert!(default_done.done);
    let fenced_plain = agent::parse_model_reply("```\n纯文本答案\n```");
    assert!(fenced_plain.plain);
    assert_eq!(fenced_plain.say, "纯文本答案");
}

#[test]
fn automation_helpers_map_extract_and_outbox_protocol() {
    assert_eq!(automation::map_category("Web"), "web");
    assert_eq!(automation::map_category("CRYPTO"), "crypto");
    assert_eq!(automation::map_category("pwn"), "pwn");
    assert_eq!(automation::map_category("Reverse"), "reverse");
    assert_eq!(automation::map_category("forensics"), "forensics");
    assert_eq!(automation::map_category("misc"), "misc");
    assert_eq!(automation::map_category("未分类"), "misc");
    assert_eq!(automation::map_category(""), "misc");
    assert_eq!(
        automation::extract_task_id(&json!({"id": "t-1"})).as_deref(),
        Some("t-1")
    );
    assert_eq!(
        automation::extract_task_id(&json!({"task": {"id": 42}})).as_deref(),
        Some("42")
    );
    assert_eq!(
        automation::extract_task_id(&json!({"taskId": 7})).as_deref(),
        Some("7")
    );
    assert_eq!(automation::extract_task_id(&json!({"id": null})), None);
    assert_eq!(
        automation::extract_flag(&json!({"flag": "flag{direct}"})).as_deref(),
        Some("flag{direct}")
    );
    assert_eq!(
        automation::extract_flag(&json!({"flags": ["flag{first}", "flag{second}"]})).as_deref(),
        Some("flag{first}")
    );
    let writeup = json!({"writeup": "过程略\n## 最终 Flag\n```\nflag{from_block}\n```\n结束"});
    assert_eq!(
        automation::extract_flag(&writeup).as_deref(),
        Some("flag{from_block}")
    );
    let text = "结果：CTF_ab{regex_flag} 以及 FLAG{second}";
    assert_eq!(
        automation::extract_flag_from_text(text).as_deref(),
        Some("CTF_ab{regex_flag}")
    );
    assert_eq!(
        automation::extract_flag(&json!({"writeup": "无 flag 信息"})),
        None
    );
    assert_eq!(automation::extract_flag(&json!({})), None);

    let (layout, base) = temp_layout();
    let bridge = base.join("bridge");
    fs::create_dir_all(&bridge).unwrap();
    let written = automation::write_outbox(
        &bridge,
        "c1",
        "t1",
        "h1",
        "bt-9",
        "solved",
        Some("flag{ok}"),
        "completed",
    )
    .unwrap();
    assert!(written);
    let path = bridge.join("outbox").join("c1-t1-h1.json");
    let body: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(body["handoff"], "h1");
    assert_eq!(body["contest"], "c1");
    assert_eq!(body["task"], "t1");
    assert_eq!(body["status"], "solved");
    assert_eq!(body["flag"], "flag{ok}");
    assert_eq!(body["solver"], "CTF-BTFly");
    assert_eq!(body["data"], "BTFLy 任务 bt-9 状态 completed");
    let again = automation::write_outbox(
        &bridge, "c1", "t1", "h1", "bt-9", "unsolved", None, "failed",
    )
    .unwrap();
    assert!(!again);
    let unchanged: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(unchanged["status"], "solved");
    let written = automation::write_outbox(
        &bridge,
        "c1",
        "t2",
        "h2",
        "bt-10",
        "unsolved",
        None,
        "completed",
    )
    .unwrap();
    assert!(written);
    let body: Value = serde_json::from_str(
        &fs::read_to_string(bridge.join("outbox").join("c1-t2-h2.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(body["status"], "unsolved");
    assert!(body.get("flag").is_none());
    assert_eq!(body["data"], "BTFLy 任务 bt-10 状态 completed");
    let _ = layout;
}

#[test]
fn auto_tick_interval_and_disabled_paths() {
    let (layout, base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let secret = base.join("secret");
    fs::create_dir_all(&secret).unwrap();
    let root = base.join("workspace");
    let host = tools::Host {
        layout: &layout,
        secret_dir: &secret,
        root: &root,
        workspace_id: "",
        archive: None,
        archive_lock: None,
    };
    let now = store::now_ms();
    let mut state = store::read_state(&layout);
    state["last_auto_tick_ms"] = json!(now);
    store::write_state(&layout, &state).unwrap();
    let skipped = automation::auto_tick(&host, &json!({})).unwrap();
    assert_eq!(skipped["ok"], true);
    assert_eq!(skipped["skipped"], "interval");
    assert!(skipped["at_ms"].as_u64().is_some());
    assert_eq!(
        store::read_state(&layout)["last_auto_tick_ms"]
            .as_u64()
            .unwrap(),
        now
    );
    // 第 9 条：全局自动交接默认开启；显式关闭后才进入 disabled 路径。
    store::merge_automation(&layout, &json!({"auto_handoff_btfly": false})).unwrap();
    let disabled = automation::auto_tick(&host, &json!({"force": true})).unwrap();
    assert_eq!(disabled["ok"], true);
    assert_eq!(disabled["enabled"], false);
    let state = store::read_state(&layout);
    assert!(state["last_auto_tick_ms"].as_u64().unwrap() >= now);
    assert_eq!(state["last_auto_result"]["enabled"], false);
}

#[test]
fn handles_and_request_argument_checks() {
    for op in [
        "harness-tools",
        "harness-chat",
        "harness-approve",
        "harness-cancel",
        "harness-session-list",
        "harness-session-delete",
        "harness-session",
        "harness-status",
        "harness-policy-get",
        "harness-policy-set",
        "harness-auto-tick",
        "settings-list",
        "settings-set",
        "skill-list",
        "skill-load",
        "skill-save",
        "experience-list",
        "experience-search",
        "experience-save",
        "automation-get",
        "automation-set",
    ] {
        assert!(handles(op), "handles missing {op}");
    }
    assert!(!handles("snapshot"));
    assert!(!handles("settings"));
    assert!(!handles("skill-delete"));
    assert!(request("harness-tools", &[]).is_err());
    assert!(request("harness-tools", &["a".into(), "b".into()]).is_err());
    assert!(
        request(
            "harness-tools",
            &["a".into(), "b".into(), "not-json".into()]
        )
        .is_err()
    );
}

#[test]
fn automation_patch_validation_and_merge() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    assert!(store::validate_automation_patch(&json!({"unknown": 1})).is_err());
    assert!(store::validate_automation_patch(&json!({"tick_seconds": 4})).is_err());
    assert!(store::validate_automation_patch(&json!({"tick_seconds": 901})).is_err());
    assert!(store::validate_automation_patch(&json!({"max_steps": 1})).is_err());
    assert!(store::validate_automation_patch(&json!({"max_steps": 13})).is_err());
    assert!(store::validate_automation_patch(&json!({"swarm_msg_port": 0})).is_err());
    assert!(store::validate_automation_patch(&json!({"swarm_msg_port": 65536})).is_err());
    assert!(store::validate_automation_patch(&json!({"auto_handoff_btfly": "yes"})).is_err());
    assert!(store::validate_automation_patch(&json!({"paused": "yes"})).is_err());
    assert!(store::validate_automation_patch(&json!({"defaults_version": 3})).is_err());
    assert!(store::validate_automation_patch(&json!({"schema": "x"})).is_err());
    assert_eq!(
        store::validate_automation_patch(&json!({"paused": true})).unwrap(),
        json!({"paused": true})
    );
    let merged = store::merge_automation(
        &layout,
        &json!({"auto_handoff_btfly": true, "tick_seconds": 5, "max_steps": 12, "swarm_msg_port": 65535}),
    )
    .unwrap();
    assert_eq!(merged["auto_handoff_btfly"], true);
    assert_eq!(merged["tick_seconds"], 5);
    assert_eq!(merged["max_steps"], 12);
    assert_eq!(merged["swarm_msg_port"], 65535);
    assert!(merged["updated_ms"].as_u64().unwrap() > 0);
    let partial = store::merge_automation(&layout, &json!({"max_steps": 3})).unwrap();
    assert_eq!(partial["max_steps"], 3);
    assert_eq!(partial["tick_seconds"], 5);
    assert_eq!(partial["auto_handoff_btfly"], true);

    // C41：paused 可保存/回读，且不影响其他字段
    let paused = store::merge_automation(&layout, &json!({"paused": true})).unwrap();
    assert_eq!(paused["paused"], true);
    assert_eq!(paused["auto_handoff_btfly"], true);
    assert_eq!(store::read_automation(&layout)["paused"], true);
    let resumed = store::merge_automation(&layout, &json!({"paused": false})).unwrap();
    assert_eq!(resumed["paused"], false);
    assert_eq!(resumed["auto_handoff_btfly"], true);
}

#[test]
fn automation_legacy_config_migrates_auto_handoff_on_once() {
    let (layout, _base) = temp_layout();
    store::ensure_seeded(&layout).unwrap();
    let path = store::automation_path(&layout);
    // 旧配置：无 defaults_version，auto_handoff_btfly=false（旧默认）
    fs::write(
        &path,
        r#"{"schema":"ccb-harness-auto/1","auto_handoff_btfly":false,"tick_seconds":30,"max_steps":8,"swarm_msg_port":9500,"updated_ms":111}"#,
    )
    .unwrap();
    let migrated = store::read_automation(&layout);
    assert_eq!(
        migrated["auto_handoff_btfly"], true,
        "旧配置一次性迁移为开启"
    );
    assert_eq!(
        migrated["defaults_version"],
        store::AUTO_DEFAULTS_VERSION,
        "迁移后写入标记"
    );
    assert_eq!(migrated["tick_seconds"], 30, "保留旧配置其他字段");
    assert_eq!(migrated["max_steps"], 8);
    assert_eq!(migrated["swarm_msg_port"], 9500);
    assert!(migrated["updated_ms"].as_u64().unwrap() > 111);
    assert!(!migrated["paused"].as_bool().unwrap_or(true));
    // 已写回磁盘
    let raw: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["auto_handoff_btfly"], true);
    assert_eq!(raw["defaults_version"], store::AUTO_DEFAULTS_VERSION);
    // 迁移后用户手动关闭可保存为 false，不再被迁移覆盖
    let off = store::merge_automation(&layout, &json!({"auto_handoff_btfly": false})).unwrap();
    assert_eq!(off["auto_handoff_btfly"], false);
    assert_eq!(off["defaults_version"], store::AUTO_DEFAULTS_VERSION);
    let again = store::read_automation(&layout);
    assert_eq!(
        again["auto_handoff_btfly"], false,
        "带标记的配置不得被再次迁移"
    );
    // 也允许显式保存 true
    let on = store::merge_automation(&layout, &json!({"auto_handoff_btfly": true})).unwrap();
    assert_eq!(on["auto_handoff_btfly"], true);
}
