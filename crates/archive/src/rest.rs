//! Batch 05/06 rest: contest plan, observation hint, recovery summary, batch task
//! registration, attachment directory import and blood-rank tags.
use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn utc_stamp(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{ms} ms"),
            |v| v.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        )
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Reminders {
    #[serde(default)]
    low_balance_cny: Option<f64>,
    #[serde(default)]
    stale_minutes: Option<u32>,
    #[serde(default)]
    review_todo: bool,
    #[serde(default)]
    quota_low_percent: Option<u8>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct ContestPlan {
    timezone: String,
    owner: String,
    #[serde(default)]
    planned_start_ms: Option<u64>,
    #[serde(default)]
    planned_end_ms: Option<u64>,
    #[serde(default)]
    materials: Vec<String>,
    #[serde(default)]
    devices: Vec<String>,
    reminders: Reminders,
    #[serde(default)]
    notes: String,
}

impl ContestPlan {
    const FIELDS: [&'static str; 8] = [
        "timezone",
        "owner",
        "planned_start_ms",
        "planned_end_ms",
        "materials",
        "devices",
        "reminders",
        "notes",
    ];

    fn text_ok(s: &str, max: usize, allow_newlines: bool) -> bool {
        s.chars().count() <= max
            && !s
                .chars()
                .any(|c| c.is_control() && !(allow_newlines && matches!(c, '\n' | '\r' | '\t')))
    }

    fn validate(&self) -> Result<()> {
        require(
            Self::text_ok(&self.timezone, 64, false) && !self.timezone.trim().is_empty(),
            "时区不能为空且不超过 64 字",
        )?;
        require(
            Self::text_ok(&self.owner, 120, false),
            "负责人不超过 120 字",
        )?;
        if let (Some(start), Some(end)) = (self.planned_start_ms, self.planned_end_ms) {
            require(end >= start, "计划结束时间不能早于开始时间")?;
        }
        require(self.materials.len() <= 100, "材料要求最多 100 项")?;
        require(
            self.materials.iter().all(|v| Self::text_ok(v, 200, false)),
            "材料要求每项不超过 200 字",
        )?;
        require(self.devices.len() <= 100, "设备清单最多 100 项")?;
        require(
            self.devices.iter().all(|v| Self::text_ok(v, 200, false)),
            "设备清单每项不超过 200 字",
        )?;
        if let Some(v) = self.reminders.low_balance_cny {
            require(
                v.is_finite() && (0.0..=100000.0).contains(&v),
                "低余额提醒阈值须在 0 到 100000 之间",
            )?;
        }
        if let Some(v) = self.reminders.stale_minutes {
            require((1..=1440).contains(&v), "过期提醒分钟须在 1 到 1440 之间")?;
        }
        if let Some(v) = self.reminders.quota_low_percent {
            require((1..=100).contains(&v), "低配额提醒百分比须在 1 到 100 之间")?;
        }
        require(Self::text_ok(&self.notes, 2000, true), "备注不超过 2000 字")?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanHistory {
    at_ms: u64,
    changed: Vec<String>,
    previous: Option<ContestPlan>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Observe {
    paused: bool,
    since_ms: Option<u64>,
    updated_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRow {
    task: String,
    category: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachDirReq {
    dir: String,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    category: Option<String>,
}

const BLOOD_SCHEMA: &str = "ccb-bloods/1";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct BloodEntry {
    rank: String,
    #[serde(default)]
    at_ms: Option<u64>,
    #[serde(default)]
    note: String,
    recorded_ms: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Bloods {
    schema: String,
    #[serde(default)]
    entries: BTreeMap<String, BloodEntry>,
}

fn blood_rank_ok(rank: &str) -> bool {
    matches!(rank, "first" | "second" | "third")
}

fn blood_note_ok(note: &str) -> bool {
    note.chars().count() <= 200 && !note.chars().any(char::is_control)
}

type IndexRecovery = (bool, Option<(String, u64)>, Option<(u32, u32)>);

impl Archive {
    fn contest_dir(&self, c: &str) -> Result<PathBuf> {
        require(valid_id(c), "赛事编号无效")?;
        let base = self.base(c);
        require(base.join("contest.json").is_file(), "请先登记赛事")?;
        let meta: Value = json(&base.join("contest.json"))?;
        require(
            meta["id"] == c
                && meta["workspace"] == json!(self.workspace_id())
                && meta["schema"] == SCHEMA,
            "赛事身份不匹配",
        )?;
        Ok(base)
    }

    fn plan_history(&self, base: &Path) -> Result<Vec<Value>> {
        let path = base.join("plan-history.jsonl");
        if !path.try_exists()? {
            return Ok(vec![]);
        }
        require(
            fs::metadata(&path)?.len() <= 8 * 1024 * 1024,
            "计划历史过大",
        )?;
        let text = fs::read_to_string(&path)?;
        let mut rows = vec![];
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: PlanHistory = serde_json::from_str(line).map_err(|_| "计划历史记录损坏")?;
            rows.push(serde_json::to_value(entry)?);
        }
        Ok(rows)
    }

    pub fn contest_plan(&self, c: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        let plan_path = base.join("plan.json");
        let plan: Option<ContestPlan> = if plan_path.try_exists()? {
            Some(json(&plan_path)?)
        } else {
            None
        };
        let mut history = self.plan_history(&base)?;
        if history.len() > 50 {
            history.drain(..history.len() - 50);
        }
        let meta = ledger::summary(&base)?;
        require(
            meta["id"] == c && meta["workspace"] == json!(self.workspace_id()),
            "赛事身份不匹配",
        )?;
        let clock = json!({
            "start_ms": meta["started_ms"],
            "end_ms": meta["ended_ms"],
        });
        Ok(json!({"plan": plan, "history": history, "clock": clock}))
    }

    pub fn contest_plan_set(&self, c: &str, data: &str) -> Result<Value> {
        require(data.len() <= 256 * 1024, "计划内容过长")?;
        let base = self.contest_dir(c)?;
        let plan: ContestPlan = serde_json::from_str(data).map_err(|_| "计划字段格式不正确")?;
        plan.validate()?;
        let plan_path = base.join("plan.json");
        let previous: Option<ContestPlan> = if plan_path.try_exists()? {
            Some(json(&plan_path)?)
        } else {
            None
        };
        let new_val = serde_json::to_value(&plan)?;
        let changed: Vec<String> = match &previous {
            Some(old) => {
                let old_val = serde_json::to_value(old)?;
                ContestPlan::FIELDS
                    .iter()
                    .filter(|f| old_val[**f] != new_val[**f])
                    .map(|f| (*f).to_string())
                    .collect()
            }
            None => ContestPlan::FIELDS
                .iter()
                .map(|f| (*f).to_string())
                .collect(),
        };
        let at_ms = now();
        let entry = PlanHistory {
            at_ms,
            changed,
            previous,
        };
        let history_path = base.join("plan-history.jsonl");
        let mut text = if history_path.try_exists()? {
            fs::read_to_string(&history_path)?
        } else {
            String::new()
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&serde_json::to_string(&entry)?);
        text.push('\n');
        atomic(&history_path, text.as_bytes())?;
        store_json(&plan_path, &plan)?;
        self.contest_plan(c)
    }

    fn read_observe(base: &Path) -> Result<Option<Observe>> {
        let path = base.join("observe.json");
        if path.try_exists()? {
            Ok(Some(json(&path)?))
        } else {
            Ok(None)
        }
    }

    pub fn observe_state(&self, c: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        match Self::read_observe(&base)? {
            Some(state) => Ok(json!({
                "paused": state.paused,
                "since_ms": state.since_ms,
                "updated_ms": state.updated_ms,
                "note": if state.paused { "观察已暂停（入档与录像不受影响）" } else { "观察中" },
            })),
            None => {
                Ok(json!({"paused": false, "since_ms": null, "updated_ms": null, "note": "观察中"}))
            }
        }
    }

    pub fn observe_pause(&self, c: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        let at = now();
        let state = match Self::read_observe(&base)? {
            Some(old) if old.paused => Observe {
                paused: true,
                since_ms: Some(old.since_ms.unwrap_or(at)),
                updated_ms: old.updated_ms,
            },
            _ => Observe {
                paused: true,
                since_ms: Some(at),
                updated_ms: at,
            },
        };
        store_json(&base.join("observe.json"), &state)?;
        Ok(json!({
            "paused": state.paused,
            "since_ms": state.since_ms,
            "updated_ms": state.updated_ms,
            "note": "观察已暂停（入档与录像不受影响）",
        }))
    }

    pub fn observe_resume(&self, c: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        let at = now();
        let state = match Self::read_observe(&base)? {
            Some(old) if !old.paused => Observe {
                paused: false,
                since_ms: None,
                updated_ms: old.updated_ms,
            },
            _ => Observe {
                paused: false,
                since_ms: None,
                updated_ms: at,
            },
        };
        store_json(&base.join("observe.json"), &state)?;
        Ok(json!({
            "paused": state.paused,
            "since_ms": state.since_ms,
            "updated_ms": state.updated_ms,
            "note": "观察已恢复，入档与录像不受影响",
        }))
    }

    fn index_recovery(&self) -> IndexRecovery {
        let db_path = self.root.join("database/index.sqlite");
        let Ok(db) = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
            return (false, None, None);
        };
        let check: Option<String> = db.query_row("PRAGMA quick_check", [], |r| r.get(0)).ok();
        let ok = check.as_deref() == Some("ok") && index::list(&self.root).is_ok();
        let last = db
            .query_row(
                "SELECT task, saved_ms FROM materials ORDER BY saved_ms DESC, revision DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let counts = (|| -> Option<(u32, u32)> {
            let total: u64 = db
                .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
                .ok()?;
            let without: u64 = db
                .query_row(
                    "SELECT count(*) FROM tasks t WHERE NOT EXISTS (SELECT 1 FROM materials m WHERE m.contest=t.contest AND m.id=t.task)",
                    [],
                    |r| r.get(0),
                )
                .ok()?;
            Some((u32::try_from(total).ok()?, u32::try_from(without).ok()?))
        })();
        (ok, last, counts)
    }

    fn task_dirs_raw(&self) -> Option<Vec<PathBuf>> {
        let mut out = vec![];
        let contests = fs::read_dir(self.root.join("contests")).ok()?;
        for c in contests {
            let c = c.ok()?.path();
            let tasks = match fs::read_dir(c.join("tasks")) {
                Ok(v) => v,
                Err(_) => continue,
            };
            for cat in tasks {
                let cat = match cat {
                    Ok(v) => v.path(),
                    Err(_) => return None,
                };
                if !cat.is_dir() {
                    continue;
                }
                let items = match fs::read_dir(&cat) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                for t in items {
                    let t = match t {
                        Ok(v) => v.path(),
                        Err(_) => return None,
                    };
                    if t.is_dir() && t.join("task.json").is_file() {
                        out.push(t);
                    }
                }
            }
        }
        out.sort();
        Some(out)
    }

    fn pending_staging_count(&self) -> Option<u32> {
        let mut n: u64 = 0;
        let staging = fs::read_dir(self.root.join("staging")).ok()?;
        for e in staging {
            e.ok()?;
            n += 1;
        }
        for t in self.task_dirs_raw()? {
            if t.join(PENDING).try_exists().ok()? {
                n += 1;
            }
        }
        u32::try_from(n).ok()
    }

    fn inbox_pending_count(&self) -> Option<u32> {
        let mut all: BTreeSet<String> = BTreeSet::new();
        let contests = fs::read_dir(self.root.join("contests")).ok()?;
        for c in contests {
            let c = c.ok()?.path();
            let inbox = c.join("inbox");
            if !inbox.try_exists().ok()? {
                continue;
            }
            for e in fs::read_dir(&inbox).ok()? {
                let e = e.ok()?;
                all.insert(e.file_name().into_string().ok()?);
            }
        }
        let mut active: BTreeSet<String> = BTreeSet::new();
        for p in self.all().ok()? {
            let b = verified_bundle(&p, false).ok()?;
            for r in &b.records {
                if let Some(Annotation::Filing { id, .. }) = &r.annotation
                    && !b.withdrawn(r.revision)
                {
                    active.insert(id.clone());
                }
            }
        }
        if !active.is_subset(&all) {
            return None;
        }
        u32::try_from(all.len() - active.len()).ok()
    }

    pub fn recovery_summary(&self) -> Result<Value> {
        let computed_ms = now();
        let (index_ok, index_last, index_counts) = self.index_recovery();
        let paths = match self.all() {
            Ok(v) => Some(v),
            Err(_) => self.task_dirs_raw(),
        };
        let mut tasks_total = 0u32;
        let mut tasks_without_material = 0u32;
        let mut verify_bad = None;
        let mut bundle_last: Option<(u64, String)> = None;
        if let Some(paths) = paths {
            let mut bad = 0u32;
            for dir in paths {
                tasks_total = tasks_total.saturating_add(1);
                match verified_bundle(&dir, false) {
                    Ok(b) => {
                        if b.records.is_empty() {
                            tasks_without_material = tasks_without_material.saturating_add(1);
                        }
                        if let Some(r) = b.records.last()
                            && bundle_last.as_ref().is_none_or(|(ms, _)| r.saved_ms >= *ms)
                        {
                            bundle_last = Some((r.saved_ms, b.task.id.clone()));
                        }
                    }
                    Err(_) => {
                        bad = bad.saturating_add(1);
                        let empty = fs::read_dir(dir.join(".history/revisions"))
                            .map(|mut d| d.next().is_none())
                            .unwrap_or(true);
                        if empty {
                            tasks_without_material = tasks_without_material.saturating_add(1);
                        }
                    }
                }
            }
            verify_bad = Some(bad);
        } else if let Some((total, without)) = index_counts {
            tasks_total = total;
            tasks_without_material = without;
        }
        let (last_record_ms, last_record_task) = match (&index_last, &bundle_last) {
            (Some((task, ms)), _) if index_ok => (Some(*ms), Some(task.clone())),
            (_, Some((ms, task))) => (Some(*ms), Some(task.clone())),
            _ => (None, None),
        };
        Ok(json!({
            "computed_ms": computed_ms,
            "workspace_id": self.workspace_id(),
            "index_ok": index_ok,
            "last_record_ms": last_record_ms,
            "last_record_task": last_record_task,
            "pending_staging": self.pending_staging_count(),
            "inbox_pending": self.inbox_pending_count(),
            "tasks_total": tasks_total,
            "tasks_without_material": tasks_without_material,
            "verify_bad": verify_bad,
        }))
    }

    fn create_task_raw(
        &self,
        contest: &str,
        id: &str,
        category: &str,
        title: &str,
    ) -> Result<PathBuf> {
        let task = Task {
            workspace: self.workspace.clone(),
            schema: SCHEMA,
            contest: contest.into(),
            id: id.into(),
            category: category.into(),
            title: title.into(),
            created_ms: now(),
        };
        let dst = self.base(contest).join(task.rel());
        fs::create_dir_all(dst.parent().ok_or("路径错误")?)?;
        require(!dst.try_exists()?, "目录冲突")?;
        let s = self.new_stage()?;
        for d in FOLDERS {
            fs::create_dir(s.join(d))?;
        }
        fs::create_dir_all(s.join(".history/revisions"))?;
        store_json(&s.join("task.json"), &task)?;
        let head = stream(&s.join("task.json"), None)?.0;
        write_new(&s.join(".history/genesis"), head.as_bytes())?;
        refresh(
            &s,
            &Bundle {
                task,
                records: vec![],
                head,
            },
        )?;
        fs::rename(s, &dst)?;
        Ok(dst)
    }

    pub fn batch_tasks(&self, c: &str, data: &str) -> Result<Value> {
        require(data.len() <= 1024 * 1024, "批量登记内容过长")?;
        let _ = self.contest_dir(c)?;
        let rows: Vec<Value> =
            serde_json::from_str(data).map_err(|_| "批量登记数据须为 JSON 数组")?;
        require(rows.len() <= 10_000, "单次批量登记最多 10000 行")?;
        let mut existing = BTreeSet::new();
        for p in self.contest_paths(c)? {
            let (t, _) = genesis(&p)?;
            require(t.contest == c, "题目归属不匹配")?;
            existing.insert(t.id);
        }
        let mut created: Vec<String> = vec![];
        let mut exist_out: Vec<String> = vec![];
        let mut failed: Vec<Value> = vec![];
        let mut seen = BTreeSet::new();
        let mut made = 0usize;
        for (i, row) in rows.iter().enumerate() {
            let row_no = i + 1;
            let parsed: std::result::Result<BatchRow, _> = serde_json::from_value(row.clone());
            let Ok(r) = parsed else {
                let task = row
                    .get("task")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                failed.push(json!({
                    "row": row_no,
                    "task": task,
                    "reason": "每行须为 {task, category, title} 对象",
                }));
                continue;
            };
            if !valid_id(&r.task) {
                failed.push(json!({
                    "row": row_no,
                    "task": r.task,
                    "reason": "题号须为 1–48 位小写字母、数字、短横线或下划线",
                }));
                continue;
            }
            if !title_ok(&r.category) || r.category.chars().count() > 128 {
                failed.push(json!({
                    "row": row_no,
                    "task": r.task,
                    "reason": "分类不能为空，不超过 128 字，且不含控制字符",
                }));
                continue;
            }
            if !title_ok(&r.title) {
                failed.push(json!({
                    "row": row_no,
                    "task": r.task,
                    "reason": "题名不能为空，不超过 768 字，且不含控制字符",
                }));
                continue;
            }
            if !seen.insert(r.task.clone()) {
                // Duplicate within the same batch is counted once.
                continue;
            }
            if existing.contains(&r.task) {
                exist_out.push(r.task);
                continue;
            }
            match self.create_task_raw(c, &r.task, &r.category, &r.title) {
                Ok(_) => {
                    made += 1;
                    created.push(r.task);
                }
                Err(e) => failed.push(json!({
                    "row": row_no,
                    "task": r.task,
                    "reason": e.to_string(),
                })),
            }
        }
        if made > 0 {
            self.sync(false)?;
        }
        let total = created.len() + exist_out.len() + failed.len();
        Ok(json!({
            "created": created,
            "existing": exist_out,
            "failed": failed,
            "total": total,
        }))
    }

    fn contest_task_ids(&self, c: &str) -> Result<BTreeSet<String>> {
        let mut ids = BTreeSet::new();
        for p in self.contest_paths(c)? {
            let (t, _) = genesis(&p)?;
            require(t.contest == c, "题目归属不匹配")?;
            ids.insert(t.id);
        }
        Ok(ids)
    }

    pub fn batch_attach_dir(&self, c: &str, data: &str) -> Result<Value> {
        require(data.len() <= 64 * 1024, "附件目录请求过长")?;
        let req: AttachDirReq = serde_json::from_str(data)
            .map_err(|_| "附件目录请求须为 {dir, task, category} JSON")?;
        let _ = self.contest_dir(c)?;
        let existing = self.contest_task_ids(c)?;
        let target = req.task.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(t) = target {
            require(
                valid_id(t) && existing.contains(t),
                "目标题号不存在于本题赛事",
            )?;
        }
        let raw = req.dir.trim();
        require(
            !raw.is_empty() && Path::new(raw).is_absolute(),
            "附件目录须为本机绝对路径",
        )?;
        let src = Path::new(raw);
        let meta = fs::symlink_metadata(src).map_err(|_| "附件目录不存在")?;
        local(src).map_err(|_| "附件目录不可用（链接或特殊路径）")?;
        require(meta.is_dir(), "附件目录不是目录")?;
        let dir = work_path(src).map_err(|_| "附件目录不可用")?;
        require(!dir.starts_with(&self.root), "附件目录必须在工作区之外")?;
        let mut candidates: Vec<(String, PathBuf, fs::Metadata)> = vec![];
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                continue;
            };
            if m.is_dir() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x2 != 0 {
                    continue;
                }
            }
            candidates.push((name, path, m));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        require(
            candidates.len() <= 2000,
            "附件目录顶层文件超过 2000 个，请分批导入",
        )?;
        let total = candidates.len();
        let mut cache: BTreeMap<String, (u64, BTreeSet<String>)> = BTreeMap::new();
        let mut attached: Vec<Value> = vec![];
        let mut duplicates: Vec<Value> = vec![];
        let mut inboxed: Vec<Value> = vec![];
        let mut skipped: Vec<Value> = vec![];
        for (name, path, meta) in candidates {
            if !meta.is_file() || local(&path).is_err() {
                skipped.push(json!({"file": name, "reason": "非常规文件或链接，已跳过"}));
                continue;
            }
            if meta.len() == 0 {
                skipped.push(json!({"file": name, "reason": "空文件已跳过"}));
                continue;
            }
            let (sha, size) = match stream(&path, None) {
                Ok(v) => v,
                Err(e) => {
                    skipped.push(json!({"file": name, "reason": e.to_string()}));
                    continue;
                }
            };
            if size == 0 {
                skipped.push(json!({"file": name, "reason": "空文件已跳过"}));
                continue;
            }
            let task = match target {
                Some(t) => Some(t.to_string()),
                None => {
                    let stem = Path::new(&name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    let prefix = stem.split(['_', '-', ' ']).next().unwrap_or("");
                    if valid_id(prefix) && existing.contains(prefix) {
                        Some(prefix.to_string())
                    } else {
                        None
                    }
                }
            };
            match task {
                Some(t) => {
                    if !cache.contains_key(&t) {
                        let b = self.verify(c, &t)?;
                        let hashes: BTreeSet<String> =
                            b.records.iter().map(|r| r.sha256.clone()).collect();
                        cache.insert(t.clone(), (b.records.len() as u64, hashes));
                    }
                    if cache[&t].1.contains(&sha) {
                        duplicates.push(json!({"file": name, "task": t}));
                        continue;
                    }
                    let rev = cache[&t].0;
                    let key = format!("attach-{}", &sha[..12]);
                    match self.import(c, &t, Source::Attachment, &path, &key, rev) {
                        Ok(r) => {
                            if let Some(entry) = cache.get_mut(&t) {
                                entry.0 = r.revision;
                                entry.1.insert(r.sha256.clone());
                            }
                            attached.push(json!({
                                "file": name,
                                "task": t,
                                "revision": r.revision,
                                "sha256": r.sha256,
                            }));
                        }
                        Err(e) => skipped.push(json!({"file": name, "reason": e.to_string()})),
                    }
                }
                None => match self.receive(c, Source::Attachment, &path) {
                    Ok(v) => {
                        let id = v["id"].as_str().unwrap_or("").to_string();
                        inboxed.push(json!({"file": name, "id": id}));
                    }
                    Err(e) => skipped.push(json!({"file": name, "reason": e.to_string()})),
                },
            }
        }
        Ok(json!({
            "dir": dir.to_string_lossy().to_string(),
            "attached": attached,
            "duplicates": duplicates,
            "inboxed": inboxed,
            "skipped": skipped,
            "total": total,
        }))
    }

    fn blood_read(&self, base: &Path) -> Result<Bloods> {
        let path = base.join("bloods.json");
        if !path.try_exists()? {
            return Ok(Bloods {
                schema: BLOOD_SCHEMA.to_string(),
                entries: BTreeMap::new(),
            });
        }
        let bloods: Bloods = json(&path).map_err(|_| "血联登记文件损坏")?;
        require(bloods.schema == BLOOD_SCHEMA, "血联登记版本不兼容")?;
        for (task, entry) in &bloods.entries {
            require(
                valid_id(task) && blood_rank_ok(&entry.rank) && blood_note_ok(&entry.note),
                "血联登记内容异常",
            )?;
        }
        Ok(bloods)
    }

    fn blood_view(&self, c: &str, bloods: &Bloods) -> Result<Value> {
        let ids = self.contest_task_ids(c)?;
        let unknown: Vec<String> = ids
            .into_iter()
            .filter(|id| !bloods.entries.contains_key(id))
            .collect();
        Ok(json!({"entries": &bloods.entries, "unknown": unknown}))
    }

    pub fn blood_list(&self, c: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        let bloods = self.blood_read(&base)?;
        self.blood_view(c, &bloods)
    }

    pub fn blood_set(
        &self,
        c: &str,
        t: &str,
        rank: &str,
        at_ms: &str,
        note: &str,
    ) -> Result<Value> {
        let base = self.contest_dir(c)?;
        let ids = self.contest_task_ids(c)?;
        require(valid_id(t) && ids.contains(t), "题号不存在于本题赛事")?;
        require(blood_rank_ok(rank), "血位须为 first、second 或 third")?;
        let at = at_ms.trim();
        let at = if at.is_empty() || at == "-" {
            None
        } else {
            Some(
                at.parse::<u64>()
                    .map_err(|_| "血位时间须为 Unix 毫秒或 -")?,
            )
        };
        require(blood_note_ok(note), "备注不超过 200 字且不含控制字符")?;
        let mut bloods = self.blood_read(&base)?;
        bloods.entries.insert(
            t.to_string(),
            BloodEntry {
                rank: rank.to_string(),
                at_ms: at,
                note: note.to_string(),
                recorded_ms: now(),
            },
        );
        store_json(&base.join("bloods.json"), &bloods)?;
        self.blood_view(c, &bloods)
    }

    pub fn blood_clear(&self, c: &str, t: &str) -> Result<Value> {
        let base = self.contest_dir(c)?;
        require(valid_id(t), "题号无效")?;
        let mut bloods = self.blood_read(&base)?;
        if bloods.entries.remove(t).is_some() {
            store_json(&base.join("bloods.json"), &bloods)?;
        }
        self.blood_view(c, &bloods)
    }

    pub fn wp_ai(&self, c: &str, t: &str, content: &str) -> Result<Value> {
        require(!content.trim().is_empty(), "WP 正文不能为空")?;
        require(content.len() <= 200_000, "WP 正文过长（最多 200000 字节）")?;
        require(!content.contains('\0'), "WP 正文不能包含 NUL 字符")?;
        let dir = self.find(c, t)?;
        let wp_dir = dir.join("10-WP");
        let path = dir.join(FORMAL);
        if path.try_exists()? {
            local(&path)?;
            let meta = fs::symlink_metadata(&path)?;
            require(meta.is_file(), "WP正式版.md 不是常规文件")?;
            require(
                meta.len() == 0,
                "已存在 WP正式版.md：AI 不覆盖正式稿；如需重写请先人工移走该文件",
            )?;
        }
        fs::create_dir_all(&wp_dir)?;
        local(&wp_dir)?;
        let mut text = format!(
            "> 由中控台 AI 于 {} 根据本地档案整理，须由本人审阅后定稿；材料与引用以档案为准。\n\n",
            utc_stamp(now())
        );
        text.push_str(content);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        atomic(&path, text.as_bytes())?;
        Ok(json!({
            "path": FORMAL,
            "bytes": text.len(),
            "created": true,
            "provenance": "ai",
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-wp-ai-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn setup(&self) -> Result<Archive> {
            let a = Archive::init(&self.0.join("工作区"))?;
            a.contest("c", "赛事")?;
            a.task("c", "1", "类别", "题目")?;
            Ok(a)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn wp_ai_creates_formal_with_provenance_and_returns_fields() -> Result<()> {
        let f = Temp::new();
        let a = f.setup()?;
        let dir = a.find("c", "1")?;
        fs::remove_dir_all(dir.join("10-WP"))?;
        let out = a.wp_ai("c", "1", "# t1 WP\n\n## 思路\n本地档案整理。")?;
        let formal = dir.join(FORMAL);
        assert!(formal.is_file());
        assert_eq!(out["path"], json!("10-WP/WP正式版.md"));
        assert_eq!(out["created"], json!(true));
        assert_eq!(out["provenance"], json!("ai"));
        let text = fs::read_to_string(&formal)?;
        assert_eq!(out["bytes"], json!(text.len()));
        assert_eq!(out["bytes"], json!(fs::metadata(&formal)?.len()));
        assert!(text.starts_with("> 由中控台 AI 于 "), "{text}");
        assert!(
            text.contains(" UTC 根据本地档案整理，须由本人审阅后定稿；材料与引用以档案为准。\n\n"),
            "{text}"
        );
        assert!(
            text.ends_with("\n\n# t1 WP\n\n## 思路\n本地档案整理。\n"),
            "{text}"
        );
        assert!(text.ends_with('\n'));
        Ok(())
    }

    #[test]
    fn wp_ai_refuses_existing_formal_and_keeps_original() -> Result<()> {
        let f = Temp::new();
        let a = f.setup()?;
        let dir = a.find("c", "1")?;
        let formal = dir.join(FORMAL);
        let first = a.wp_ai("c", "1", "# 第一次\n")?;
        assert_eq!(first["created"], json!(true));
        let original = fs::read(&formal)?;
        let err = a.wp_ai("c", "1", "# 第二次\n").unwrap_err().to_string();
        assert_eq!(
            err,
            "已存在 WP正式版.md：AI 不覆盖正式稿；如需重写请先人工移走该文件"
        );
        assert_eq!(fs::read(&formal)?, original);

        fs::write(&formal, "人工正式稿")?;
        let err = a.wp_ai("c", "1", "# 第三次\n").unwrap_err().to_string();
        assert_eq!(
            err,
            "已存在 WP正式版.md：AI 不覆盖正式稿；如需重写请先人工移走该文件"
        );
        assert_eq!(fs::read_to_string(&formal)?, "人工正式稿");
        Ok(())
    }

    #[test]
    fn wp_ai_validates_content_and_unknown_task() -> Result<()> {
        let f = Temp::new();
        let a = f.setup()?;
        let formal = a.find("c", "1")?.join(FORMAL);
        assert_eq!(
            a.wp_ai("c", "1", "  \n\t ").unwrap_err().to_string(),
            "WP 正文不能为空"
        );
        assert_eq!(
            a.wp_ai("c", "1", &"a".repeat(200_001))
                .unwrap_err()
                .to_string(),
            "WP 正文过长（最多 200000 字节）"
        );
        assert_eq!(
            a.wp_ai("c", "1", "abc\0def").unwrap_err().to_string(),
            "WP 正文不能包含 NUL 字符"
        );
        assert_eq!(
            a.wp_ai("c", "missing", "# 未知题").unwrap_err().to_string(),
            "未找到题号"
        );
        assert_eq!(
            a.wp_ai("missing", "1", "# 未知赛").unwrap_err().to_string(),
            "未找到题号"
        );
        assert!(!formal.exists());

        // 200000 字节为允许边界
        let max = "a".repeat(200_000);
        let out = a.wp_ai("c", "1", &max)?;
        assert_eq!(out["created"], json!(true));
        assert!(formal.is_file());
        Ok(())
    }
}
