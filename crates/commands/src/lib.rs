#![forbid(unsafe_code)]
use ccb_archive::{Archive, Result};
use ccb_domain::{Annotation, Source};
use serde_json::{Value, json};
use std::path::Path;
pub fn dispatch(a: &Archive, command: &str, tail: &[String]) -> Result<Value> {
    match (command, tail) {
        ("recording-index", [c, t, data, key, n]) => Ok(json!(a.link_video(
            c,
            t,
            serde_json::from_str(data)?,
            key,
            n.parse()?
        )?)),
        ("video-index", [c, t, rev]) => Ok(json!(a.video_index(c, t, rev.parse()?)?)),
        ("preview-media", [c, t]) => a.preview_media(c, t),
        ("stage-media", [c, t, parent, token]) => a.stage_media(c, t, Path::new(parent), token),
        ("identity", []) => {
            Ok(json!({"workspace_id":a.workspace_id(),"legacy":a.workspace_id().is_none()}))
        }
        ("contest", [c, name]) => {
            a.contest(c, name)?;
            Ok(json!({"contest":c}))
        }
        ("contest-create", [name, start]) => {
            let start_ms: u64 = start.parse().map_err(|_| "开始时间格式无效")?;
            let id = a.contest_create(name, start_ms)?;
            Ok(json!({"contest":id,"name":name.trim(),"started_ms":start_ms}))
        }
        ("task", [c, t, cat, name]) => Ok(json!({"path":a.task(c,t,cat,name)?,"revision":0})),
        ("snapshot", []) => a.snapshot(),
        ("snapshot", [c, t]) => a.snapshot_for(Some((c, t))),
        ("inbox", [c, page]) => a.inbox(c, page.parse()?),
        ("receive", [c, origin, p]) => {
            a.receive(c, serde_json::from_value(json!(origin))?, Path::new(p))
        }
        ("file-material", [c, t, id, key, v]) => {
            Ok(json!(a.file_material(c, t, id, key, v.parse()?)?))
        }
        ("unfile", [c, t, n, key, v]) => Ok(json!(a.unfile(c, t, n.parse()?, key, v.parse()?)?)),
        ("excerpt", [c, t, data, key, n]) => Ok(json!(a.excerpt(
            c,
            t,
            &serde_json::from_str(data)?,
            key,
            n.parse()?
        )?)),
        ("withdraw-excerpt", [c, t, rev, key, n]) => Ok(json!(a.withdraw_excerpt(
            c,
            t,
            rev.parse()?,
            key,
            n.parse()?
        )?)),
        ("search-logs", [c, t, q]) => {
            a.search_logs(c, t, serde_json::from_str(q).map_err(|_| "搜索条件无效")?)
        }
        ("log-sequence", [c, t, r, field]) => a.sequence(c, t, r.parse()?, field),
        ("log-page", [c, t, r, p]) => a.log_page(c, t, r.parse()?, p.parse()?),
        ("timeline", [c, t, n]) => a.timeline(c, t, n.parse()?),
        ("clock", [c, action, k, n]) => a.clock(c, action, k, n.parse()?),
        ("contest-plan", [c]) => a.contest_plan(c),
        ("contest-plan-set", [c, data]) => a.contest_plan_set(c, data),
        ("observe-pause", [c]) => a.observe_pause(c),
        ("observe-state", [c]) => a.observe_state(c),
        ("observe-resume", [c]) => a.observe_resume(c),
        ("recovery-summary", []) => a.recovery_summary(),
        ("batch-tasks", [c, data]) => a.batch_tasks(c, data),
        ("batch-attach-dir", [c, data]) => a.batch_attach_dir(c, data),
        ("blood-list", [c]) => a.blood_list(c),
        ("blood-set", [c, t, rank, at_ms, note]) => a.blood_set(c, t, rank, at_ms, note),
        ("blood-clear", [c, t]) => a.blood_clear(c, t),
        ("equipment", [c, fields @ .., k, n]) => a.equipment(c, fields, k, n.parse()?),
        ("budget", [c, currency, limit, key, n]) => a.budget(c, currency, limit, key, n.parse()?),
        ("statement", [c, data, k, n]) => a.statement(c, data, k, n.parse()?),
        ("quota", [c, data, k, n]) => a.quota(c, data, k, n.parse()?),
        ("profile", [c, data, k, n]) => a.profile(c, data, k, n.parse()?),
        ("wallet", [c, fields @ .., k, n]) => a.wallet(c, fields, k, n.parse()?),
        ("wp-file", [c, t, head, d]) => a.wp_file(c, t, head, Path::new(d)),
        ("wp-ai", [c, t, content]) => a.wp_ai(c, t, content),
        ("statement-csv", [c, d]) => a.statement_csv(c, Path::new(d)),
        ("model-csv", [c, d]) => a.model_csv(c, Path::new(d)),
        ("bill-file", [c, d]) => a.bill_file(c, Path::new(d)),
        ("preview-review", [c, t, options]) => a.review_preview(c, t, options),
        ("export-review", [c, t, options, code, d]) => {
            Ok(json!({"path":d,"manifest_sha256":a.export_review(c,t,options,code,Path::new(d))?}))
        }
        ("preview-logs", [c, t, ids]) => a.logs_preview(c, t, ids),
        ("export-logs", [c, t, ids, code, d]) => {
            Ok(json!({"path":d,"manifest_sha256":a.export_logs(c,t,ids,code,Path::new(d))?}))
        }
        ("preflight", []) => a.preflight(),
        ("list", []) => a.list(),
        ("import", [c, t, src, path, k, v]) => {
            let src: Source = serde_json::from_value(json!(src))?;
            let r = a.import(c, t, src, Path::new(path), k, v.parse()?)?;
            Ok(json!({"record":r,"relative_path":r.path()}))
        }
        ("review", [c, t, status, path, key, v]) => {
            let a1 = Annotation::Review {
                state: serde_json::from_value(json!(status))?,
            };
            Ok(json!(a.annotate(
                c,
                t,
                a1,
                Path::new(path),
                key,
                v.parse()?
            )?))
        }
        ("evidence", [c, t, before]) => a.evidence(c, t, before.parse()?),
        ("tool-report", [c, t, origin, run, stage, claim, path, key, v]) => {
            let note = Annotation::ToolReport {
                origin: serde_json::from_value(json!(origin))?,
                run: run.clone(),
                stage: stage.clone(),
                claim: serde_json::from_value(json!(claim))?,
            };
            Ok(json!(a.annotate(
                c,
                t,
                note,
                Path::new(path),
                key,
                v.parse()?
            )?))
        }
        ("receipt-proof", [c, t, stage, outcome, origin, stamp, path, key, v]) => {
            let note = Annotation::Receipt {
                stage: stage.clone(),
                outcome: serde_json::from_value(json!(outcome))?,
                origin: Some(serde_json::from_value(json!(origin))?),
                official_ms: if stamp == "-" {
                    None
                } else {
                    Some(stamp.parse()?)
                },
                handoff: None,
            };
            Ok(json!(a.annotate(
                c,
                t,
                note,
                Path::new(path),
                key,
                v.parse()?
            )?))
        }
        ("receipt", [c, t, stage, outcome, path, key, v]) => {
            let a1 = Annotation::Receipt {
                origin: None,
                official_ms: None,
                handoff: None,
                stage: stage.clone(),
                outcome: serde_json::from_value(json!(outcome))?,
            };
            Ok(json!(a.annotate(
                c,
                t,
                a1,
                Path::new(path),
                key,
                v.parse()?
            )?))
        }
        ("usage", [c, t, path, key, v]) => {
            let saved = a.usage(c, t, Path::new(path), key, v.parse()?)?;
            if let Some(Annotation::UsageBatch { entries }) = &saved.annotation {
                Ok(
                    json!({"revision":saved.revision,"sha256":saved.sha256,"size":saved.size,"observations":entries.len()}),
                )
            } else {
                Ok(json!(saved))
            }
        }
        ("usage-summary", [c]) => a.usage_summary(c),
        ("status", [c, t]) => a.status(c, t),
        ("report", [c, path]) => a.report(c, Path::new(path)),
        ("verify", [c, t]) => Ok(serde_json::to_value(a.verify(c, t)?)?),
        ("rebuild", []) => Ok(json!({"rebuilt_tasks":a.rebuild()?})),
        ("preview-contest", [c]) => a.contest_preview(c),
        ("export-contest", [c, d, token]) => {
            Ok(json!({"path":d,"manifest_sha256":a.export_contest(c,Path::new(d),token)?}))
        }
        ("export", [c, t, d]) => Ok(
            json!({"path":d,"manifest_sha256":a.export(c,t,Path::new(d))?,"scope":"private-local-copy"}),
        ),
        ("handoff-config", [c, bridge, platform, auto, k, n]) => {
            a.handoff_config(c, bridge, platform, auto, k, n.parse()?)
        }
        ("handoff-config", [c, bridge, platform, auto, k, n, extra]) => {
            a.handoff_config_opts(c, bridge, platform, auto, extra, k, n.parse()?)
        }
        ("handoff-ready", [c]) => a.handoff_ready(c),
        ("handoff-create", [c, t, reason, k, n]) => {
            Ok(json!(a.handoff_create(c, t, reason, k, n.parse()?)?))
        }
        ("handoff-dispatch", [c, t, k, n]) => Ok(json!(a.handoff_dispatch(c, t, k, n.parse()?)?)),
        ("handoff-collect", [c, t, k, n]) => Ok(json!(a.handoff_collect(c, t, k, n.parse()?)?)),
        ("handoff-submit", [c, t, token, k, n]) => {
            Ok(json!(a.handoff_submit(c, t, token, k, n.parse()?)?))
        }
        ("handoff-cancel", [c, t, reason, k, n]) => {
            Ok(json!(a.handoff_cancel(c, t, reason, k, n.parse()?)?))
        }
        ("handoff-view", [c, t]) => a.handoff_view(c, t),
        ("prepare-overview", [c]) => a.prepare_overview(c),
        ("prepare-scaffold", [c]) => a.prepare_scaffold(c),
        ("prepare-contest-create", [name, start]) => {
            let start_ms: u64 = start.parse().map_err(|_| "开始时间格式无效")?;
            a.prepare_contest_create(name, start_ms)
        }
        ("auto-review-status", [c, t]) => a.auto_review_status(c, t),
        ("auto-review-run", [c, t]) => a.auto_review_run(c, t),
        ("auto-review-audit", [c, t]) => a.auto_review_audit(c, t),
        ("auto-review-contest", [c]) => a.auto_review_contest(c),
        ("auto-review-requirements", [c]) => {
            Ok(serde_json::to_value(a.auto_review_requirements(c)?)?)
        }
        ("auto-review-requirements-set", [c, data]) => a.auto_review_requirements_set(c, data),
        ("collab-pool", [c]) => a.collab_pool(c),
        ("collab-sync", [c]) => a.collab_sync(c),
        ("collab-plan", [c]) => a.collab_plan(c),
        ("collab-schedule", [c]) => a.collab_schedule(c),
        ("collab-human", [c, t, action]) => a.collab_human(c, t, action),
        ("collab-assign", [c, t, who]) => a.collab_assign(c, t, who),
        ("collab-claim", [c, t, flag, source]) => a.collab_claim(c, t, flag, source),
        ("collab-prompt", [c, t]) => a.collab_prompt(c, t),
        ("collab-package", [c, t, dest]) => a.collab_package(c, t, dest),
        ("handoff-tick", [c]) => a.handoff_tick(c),
        ("handoff-token", [c, token]) => a.platform_token(c, token),
        ("handoff-forget", [c]) => a.platform_forget(c),
        _ => Err("命令或参数无效，请核对 --help".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ccb 命令-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn batch05_commands_are_dispatched() -> Result<()> {
        let dir = temp_dir();
        let root = dir.join("工作 区");
        let a = Archive::init(&root)?;
        dispatch(&a, "contest", &args(&["c", "赛事"]))?;
        let plan = json!({
            "timezone": "+08:00",
            "owner": "甲",
            "planned_start_ms": null,
            "planned_end_ms": null,
            "materials": [],
            "devices": [],
            "reminders": {
                "low_balance_cny": null,
                "stale_minutes": null,
                "review_todo": false,
                "quota_low_percent": null
            },
            "notes": ""
        })
        .to_string();
        let saved = dispatch(&a, "contest-plan-set", &args(&["c", &plan]))?;
        assert_eq!(saved["plan"]["owner"], json!("甲"));
        let got = dispatch(&a, "contest-plan", &args(&["c"]))?;
        assert_eq!(got["plan"]["timezone"], json!("+08:00"));
        assert!(got["history"].as_array().unwrap().len() == 1);
        assert!(got["clock"]["start_ms"].is_null());

        let paused = dispatch(&a, "observe-pause", &args(&["c"]))?;
        assert_eq!(paused["paused"], json!(true));
        let resumed = dispatch(&a, "observe-resume", &args(&["c"]))?;
        assert_eq!(resumed["paused"], json!(false));

        let rows = json!([
            {"task": "t1", "category": "分类", "title": "题名"},
            {"task": "t1", "category": "分类", "title": "重复"}
        ])
        .to_string();
        let batch = dispatch(&a, "batch-tasks", &args(&["c", &rows]))?;
        assert_eq!(batch["created"], json!(["t1"]));
        assert_eq!(batch["total"], json!(1));

        let summary = dispatch(&a, "recovery-summary", &args(&[]))?;
        assert_eq!(summary["tasks_total"], json!(1));
        assert_eq!(summary["index_ok"], json!(true));
        assert!(dispatch(&a, "contest-plan", &args(&["c", "extra"])).is_err());
        assert!(dispatch(&a, "batch-tasks", &args(&["c"])).is_err());
        drop(a);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn batch06_commands_are_dispatched() -> Result<()> {
        let dir = temp_dir();
        let root = dir.join("工作 区");
        let a = Archive::init(&root)?;
        dispatch(&a, "contest", &args(&["c", "赛事"]))?;
        let rows = json!([{"task": "t01", "category": "分类", "title": "题名"}]).to_string();
        dispatch(&a, "batch-tasks", &args(&["c", &rows]))?;
        let attach_dir = dir.join("附件");
        fs::create_dir(&attach_dir)?;
        fs::write(attach_dir.join("t01_题面.pdf"), b"pdf")?;
        fs::write(attach_dir.join("readme.txt"), b"readme")?;
        let req = json!({"dir": attach_dir.to_string_lossy(), "category": "附件目录"}).to_string();
        let out = dispatch(&a, "batch-attach-dir", &args(&["c", &req]))?;
        assert_eq!(out["total"], json!(2));
        assert_eq!(out["attached"][0]["task"], json!("t01"));
        assert_eq!(out["inboxed"][0]["file"], json!("readme.txt"));

        let listed = dispatch(&a, "blood-list", &args(&["c"]))?;
        assert_eq!(listed["unknown"], json!(["t01"]));
        let set = dispatch(&a, "blood-set", &args(&["c", "t01", "first", "-", "首血"]))?;
        assert_eq!(set["entries"]["t01"]["rank"], json!("first"));
        assert_eq!(set["entries"]["t01"]["at_ms"], json!(null));
        assert_eq!(set["unknown"], json!([]));
        let cleared = dispatch(&a, "blood-clear", &args(&["c", "t01"]))?;
        assert_eq!(cleared["unknown"], json!(["t01"]));
        assert!(dispatch(&a, "blood-set", &args(&["c", "t01", "first", "-"])).is_err());
        assert!(dispatch(&a, "blood-list", &args(&[])).is_err());
        assert!(dispatch(&a, "batch-attach-dir", &args(&["c"])).is_err());
        drop(a);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn batch08_wp_ai_command_is_dispatched() -> Result<()> {
        let dir = temp_dir();
        let root = dir.join("工作 区");
        let a = Archive::init(&root)?;
        dispatch(&a, "contest", &args(&["c", "赛事"]))?;
        let rows = json!([{"task": "t01", "category": "分类", "title": "题名"}]).to_string();
        dispatch(&a, "batch-tasks", &args(&["c", &rows]))?;
        let out = dispatch(&a, "wp-ai", &args(&["c", "t01", "# WP\n\n正文"]))?;
        assert_eq!(out["path"], json!("10-WP/WP正式版.md"));
        assert_eq!(out["created"], json!(true));
        assert_eq!(out["provenance"], json!("ai"));
        assert!(out["bytes"].as_u64().unwrap() > 0);
        assert!(dispatch(&a, "wp-ai", &args(&["c", "t01", "# 第二版"])).is_err());
        assert!(dispatch(&a, "wp-ai", &args(&["c", "t01"])).is_err());
        drop(a);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
