use super::*;
use ccb_domain::{Outcome, Review};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

type SnapshotCache = Mutex<HashMap<(PathBuf, String), (u64, std::time::Instant, Value)>>;
/// 外部直接编辑 WP 文件不会触发归档写代次；用短 TTL 兜底刷新。
const SNAPSHOT_CACHE_TTL: std::time::Duration = std::time::Duration::from_millis(2000);

fn snapshot_cache() -> &'static SnapshotCache {
    static CACHE: OnceLock<SnapshotCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

struct Summary {
    review: Option<Review>,
    tool_reports: usize,
    receipts: BTreeMap<String, BTreeSet<Outcome>>,
    missing: Vec<&'static str>,
    formal: bool,
    draft: bool,
    unclassified: usize,
    handoff: Option<Value>,
    /// WP 底稿/正式稿/已核验稿三层快照（只含摘要与是否存在，不伪造核验状态）。
    wp_layers: Value,
}
impl Summary {
    fn annotations(b: &Bundle) -> Self {
        let mut s = Self {
            review: None,
            tool_reports: 0,
            receipts: BTreeMap::new(),
            missing: vec![],
            formal: false,
            draft: false,
            unclassified: 0,
            handoff: crate::handoff::latest(b),
            wp_layers: Value::Null,
        };
        for r in &b.records {
            match &r.annotation {
                Some(Annotation::Review { state }) => s.review = Some(*state),
                Some(Annotation::ToolReport { .. }) => s.tool_reports += 1,
                Some(Annotation::Receipt { stage, outcome, .. }) => {
                    s.receipts
                        .entry(stage.clone())
                        .or_default()
                        .insert(*outcome);
                }
                None if r.source == Source::Receipt => s.unclassified += 1,
                None
                | Some(
                    Annotation::Log { .. }
                    | Annotation::Filing { .. }
                    | Annotation::Unfile { .. }
                    | Annotation::Excerpt { .. }
                    | Annotation::Withdrawal { .. }
                    | Annotation::Usage { .. }
                    | Annotation::UsageBatch { .. }
                    | Annotation::Video { .. }
                    | Annotation::Handoff { .. }
                    | Annotation::HandoffDispatch { .. }
                    | Annotation::BtflyResult { .. }
                    | Annotation::HandoffCancel { .. },
                ) => (),
            }
        }
        s
    }
    /// 回执侧真正需要人工行动的依据。普通“尚未收到回执/等待平台”只是等待状态，
    /// 不算异常，也不进入人工待办；只有已有回执出现冲突、未知或未分类时才需本人核对。
    fn receipt_issues(&self) -> Vec<&'static str> {
        let mut issues = Vec::new();
        if self.conflict() {
            issues.push("conflict");
        }
        if self.unclassified != 0 {
            issues.push("unclassified_receipts");
        }
        if self
            .receipts
            .values()
            .any(|outcomes| outcomes.contains(&Outcome::Unknown))
        {
            issues.push("unknown_outcome");
        }
        issues
    }
    fn needs_receipt_review(&self) -> bool {
        !self.receipt_issues().is_empty()
    }
    /// 尚无任何已分类回执：等待平台/队员补录的普通状态，只作提示，不计人工待办。
    fn awaiting_receipt(&self) -> bool {
        self.receipts.is_empty()
    }
    fn receipt_state(&self) -> &'static str {
        if self.needs_receipt_review() {
            "needs_review"
        } else if self.awaiting_receipt() {
            "awaiting_receipt"
        } else {
            "recorded"
        }
    }
    fn receipt_state_label(&self) -> &'static str {
        match self.receipt_state() {
            "needs_review" => "回执需人工核对",
            "awaiting_receipt" => "等待回执（无需人工处理）",
            _ => "回执已记录",
        }
    }
    fn receipt_hint(&self) -> &'static str {
        match self.receipt_state() {
            "needs_review" => "已有回执存在冲突、未知或未分类，需人工核对",
            "awaiting_receipt" => "尚未收到平台回执，普通等待状态，不计人工待办",
            _ => "回执已记录，未发现冲突",
        }
    }
    fn todo_level(&self) -> &'static str {
        match self.receipt_state() {
            "needs_review" => "action",
            "awaiting_receipt" => "hint",
            _ => "none",
        }
    }
    fn of(b: &Bundle, p: &Path) -> Result<Self> {
        let mut s = Self::annotations(b);
        s.formal = p.join(FORMAL).try_exists()? && fs::metadata(p.join(FORMAL))?.len() > 0;
        s.draft = p.join(DRAFT).try_exists()? && fs::read(p.join(DRAFT))? == draft(b).as_bytes();
        s.wp_layers = wp_layers(b, p);
        for src in [
            Source::Attachment,
            Source::Screenshot,
            Source::Video,
            Source::Receipt,
        ] {
            if !b
                .records
                .iter()
                .any(|r| r.source == src && !b.withdrawn(r.revision))
            {
                s.missing.push(src.folder());
            }
        }
        Ok(s)
    }
    fn review_label(&self) -> &'static str {
        self.review.map_or("未登记", Review::label)
    }
    fn conflict(&self) -> bool {
        self.receipts.values().any(|st| st.len() > 1)
    }
    fn receipt_label(&self) -> String {
        let mut parts = vec![];
        for (stage, outcomes) in &self.receipts {
            let states = outcomes
                .iter()
                .map(|x| x.label())
                .collect::<Vec<_>>()
                .join("、");
            parts.push(format!(
                "{} / {}{}",
                stage,
                if outcomes.len() > 1 {
                    "多种结果，需核对："
                } else {
                    ""
                },
                states
            ));
        }
        if self.unclassified != 0 {
            parts.push(format!("{} 份凭证未分类", self.unclassified));
        }
        if parts.is_empty() {
            "无回执".into()
        } else {
            parts.join("　")
        }
    }
    fn wp(&self) -> &'static str {
        match (self.formal, self.draft) {
            (true, true) => "有正式稿文件，待本人确认",
            (false, true) => "底稿可用",
            (true, false) => "有正式稿，底稿待核",
            _ => "底稿待核",
        }
    }
    fn value(&self, b: &Bundle) -> Value {
        let evidence_revision = b
            .records
            .iter()
            .rev()
            .find(|r| {
                r.source == Source::Receipt
                    || matches!(
                        r.annotation,
                        Some(Annotation::ToolReport { .. } | Annotation::Review { .. })
                    )
            })
            .map(|r| r.revision);
        json!({"contest":b.task.contest,"task":b.task.id,"title":b.task.title,"category":b.task.category,"revision":b.records.len(),
            "evidence_revision":evidence_revision,"tool_report_count":self.tool_reports,"receipt_conflict":self.conflict(),
            "review":self.review,"review_label":self.review_label(),"receipt_observations":self.receipts,"receipt_label":self.receipt_label(),
            "needs_receipt_review":self.needs_receipt_review(),
            "receipt_state":self.receipt_state(),"receipt_state_label":self.receipt_state_label(),
            "receipt_hint":self.receipt_hint(),"receipt_review_reasons":self.receipt_issues(),
            "awaiting_receipt":self.awaiting_receipt(),"todo_level":self.todo_level(),
            "handoff":self.handoff,
            "unclassified_receipts":self.unclassified,"receipt_source":"operator-supplied","archive_integrity":"verified",
            "coverage":"not-assessed","unregistered":self.missing,"wp":self.wp(),
            "wp_layers":self.wp_layers,
            "wp_verified":self.wp_layers.get("verified").cloned().unwrap_or(Value::Null),
            "head":b.head})
    }
}

const WP_LAYER_MAX_BYTES: u64 = 8 * 1024 * 1024;

fn bounded_stamp(path: &Path) -> Option<(String, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > WP_LAYER_MAX_BYTES {
        return None;
    }
    stream(path, None).ok()
}

/// WP 分层快照：底稿、正式稿仅报告当前文件事实；已核验稿只依据 wp-file 落盘的核验记录。
fn wp_layers(b: &Bundle, p: &Path) -> Value {
    let draft_path = p.join(DRAFT);
    let draft_bytes = fs::symlink_metadata(&draft_path)
        .ok()
        .filter(|m| m.is_file() && m.len() <= WP_LAYER_MAX_BYTES)
        .and_then(|_| fs::read(&draft_path).ok());
    let generated = draft(b);
    let draft_present = draft_bytes.is_some();
    let draft_matches = draft_bytes.as_deref() == Some(generated.as_bytes());
    let draft_sha = draft_bytes.as_ref().map(|bytes| digest(bytes));
    let draft_len = draft_bytes.as_ref().map(|bytes| bytes.len() as u64);

    let formal_path = p.join(FORMAL);
    let formal_len = fs::symlink_metadata(&formal_path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len());
    let formal_present = formal_len.is_some_and(|n| n > 0);
    let formal_stamp = if formal_present {
        bounded_stamp(&formal_path)
    } else {
        None
    };
    let snapshot = crate::wp::read_wp_verified(p);
    let verified = wp_verified_value(b, snapshot, formal_stamp.as_ref(), formal_present);
    json!({
        "draft": {
            "present": draft_present,
            "matches_generated": draft_matches,
            "sha256": draft_sha,
            "bytes": draft_len,
        },
        "formal": {
            "present": formal_present,
            "sha256": formal_stamp.as_ref().map(|(sha, _)| sha.clone()),
            "bytes": formal_stamp.as_ref().map(|(_, bytes)| *bytes),
        },
        "verified": verified,
    })
}

fn wp_verified_value(
    b: &Bundle,
    snapshot: Option<crate::wp::WpVerifiedSnapshot>,
    formal_now: Option<&(String, u64)>,
    formal_present: bool,
) -> Value {
    let Some(snap) = snapshot else {
        return json!({
            "state": "none",
            "label": "尚无核验快照",
            "revision": null,
            "head": null,
            "verified_ms": null,
            "sha256": null,
            "bytes": null,
            "draft_sha256": null,
            "formal_sha256": null,
            "current_formal_sha256": null,
            "revision_current": null,
            "formal_unchanged": null,
            "stale_reasons": [],
        });
    };
    let core_complete = snap.revision.is_some()
        && snap.head.is_some()
        && snap.verified_ms.is_some()
        && snap.sha256.is_some()
        && snap.formal_recorded;
    let revision_current = core_complete
        && snap.revision == Some(b.records.len() as u64)
        && snap.head.as_deref() == Some(b.head.as_str());
    let recorded_formal = snap.formal.as_ref().and_then(|f| f.sha256.clone());
    let current_formal = formal_now.map(|(sha, _)| sha.clone());
    let formal_unchanged = match (recorded_formal.as_deref(), current_formal.as_deref()) {
        (Some(rec), Some(cur)) => Some(rec.eq_ignore_ascii_case(cur)),
        (None, None) => Some(true),
        (None, Some(_)) => None,
        (Some(_), None) => Some(false),
    };
    let mut reasons: Vec<&'static str> = Vec::new();
    if !core_complete {
        reasons.push("snapshot_incomplete");
    } else if !revision_current {
        reasons.push("archive_changed");
    }
    match formal_unchanged {
        Some(false) => reasons.push("formal_changed"),
        None if !snap.formal_recorded => {
            if !reasons.contains(&"snapshot_incomplete") {
                reasons.push("snapshot_incomplete");
            }
        }
        None if formal_present && formal_now.is_none() => reasons.push("formal_unreadable"),
        None => reasons.push("formal_added"),
        _ => {}
    }
    let state = if reasons.is_empty() {
        "verified"
    } else {
        "stale"
    };
    let label = if reasons.contains(&"snapshot_incomplete") {
        "核验快照不完整，待重新核验"
    } else if reasons.contains(&"formal_unreadable") {
        "正式稿无法读取或过大，核验快照待复核"
    } else if reasons.contains(&"formal_changed") && reasons.contains(&"archive_changed") {
        "正式稿与材料均已变化，核验快照已过期"
    } else if reasons.contains(&"formal_changed") {
        "正式稿已变更，核验快照已过期"
    } else if reasons.contains(&"formal_added") && reasons.contains(&"archive_changed") {
        "材料已更新且正式稿为核验后新增，核验快照已过期"
    } else if reasons.contains(&"formal_added") {
        "正式稿在核验后新增，核验快照已过期"
    } else if reasons.contains(&"archive_changed") {
        "材料已更新，核验快照已过期"
    } else if formal_present {
        "已核验稿与当前正式稿一致"
    } else {
        "已核验（当前无正式稿）"
    };
    json!({
        "state": state,
        "label": label,
        "revision": snap.revision,
        "head": snap.head.clone(),
        "verified_ms": snap.verified_ms,
        "sha256": snap.sha256.clone(),
        "bytes": snap.bytes,
        "draft_sha256": snap.draft.as_ref().and_then(|d| d.sha256.clone()),
        "formal_sha256": recorded_formal,
        "current_formal_sha256": current_formal,
        "revision_current": core_complete.then_some(revision_current),
        "formal_unchanged": formal_unchanged,
        "stale_reasons": reasons,
    })
}
impl Archive {
    pub(super) fn verified_status(b: &Bundle, p: &Path) -> Result<Value> {
        Ok(Summary::of(b, p)?.value(b))
    }
    pub fn status(&self, c: &str, t: &str) -> Result<Value> {
        let p = self.find(c, t)?;
        let b = self.verify(c, t)?;
        Self::verified_status(&b, &p)
    }
    pub fn report(&self, c: &str, out: &Path) -> Result<Value> {
        require(valid_id(c), "赛事ID无效")?;
        let file = create_outside(&self.root, out)?;
        require(
            file.extension().and_then(|s| s.to_str()) == Some("html"),
            "请指定 .html 文件名",
        )?;
        let meta: Value = json(&self.base(c).join("contest.json"))?;
        let title = html(meta["name"].as_str().ok_or("缺赛事名")?);
        let time = now();
        let mut usage_items = vec![];
        let mut rows = String::new();
        let mut total = 0;
        let mut todo = 0;
        let mut no_receipt = 0;
        let mut receipt_action = 0;
        let mut issue = 0;
        for p in self.all()? {
            let (task, _) = genesis(&p)?;
            if task.contest != c {
                continue;
            }
            total += 1;
            let name = format!(
                "<small>{} / {}</small><h2>{}</h2>",
                html(&task.category),
                html(&task.id),
                html(&task.title)
            );
            let read = (|| -> Result<_> {
                let b = verified_bundle(&p, true)?;
                let s = Summary::of(&b, &p)?;
                Ok((b, s))
            })();
            let Ok((b, s)) = read else {
                issue += 1;
                rows.push_str(&format!("<article>{name}<strong>校验未通过或保存中断</strong><p>请先运行 verify 核查，保留原文件。</p></article>"));
                continue;
            };
            if matches!(
                s.review,
                Some(Review::Pending | Review::InReview | Review::Deferred)
            ) {
                todo += 1;
            }
            if s.receipts.is_empty() {
                no_receipt += 1;
            }
            if s.needs_receipt_review() {
                receipt_action += 1;
            }
            let gaps = if s.missing.is_empty() {
                "已登记所查四类，完整性仍待核对".into()
            } else {
                s.missing.join("、")
            };
            rows.push_str(&format!("<article>{name}<dl><dt>工具自报</dt><dd>{} 条，未计作回执</dd><dt>人工复核</dt><dd>{}</dd><dt>回执记录</dt><dd>{}</dd><dt>尚未登记</dt><dd>{}</dd><dt>Write-up</dt><dd>{}</dd></dl><details><summary>材料时间线 · {} 项</summary><ol>",
                s.tool_reports,s.review_label(),html(&s.receipt_label()),html(&gaps),s.wp(),b.records.len()));
            for r in b.records.iter().rev() {
                let label = r
                    .annotation
                    .as_ref()
                    .map(|a| a.label())
                    .unwrap_or_else(|| r.source.folder().to_string());
                rows.push_str(&format!(
                    "<li><b>r{}　{}</b>　{}<br><small>{} 字节　入档 {} UTC</small></li>",
                    r.revision,
                    html(&label),
                    html(&r.filename),
                    r.size,
                    stamp(r.saved_ms)
                ));
            }
            rows.push_str("</ol></details></article>");
            usage_items.push(Ok(b));
        }
        if total == 0 {
            rows.push_str("<p>本场尚未建题。</p>");
        }
        let usage_line = if issue > 0 {
            "部分题目档案异常，暂不汇总用量。".to_owned()
        } else {
            match usage::summarize(c, usage_items) {
                Ok(v) => usage_label(&v),
                Err(_) => "用量汇总失败，请使用 usage-summary 核查。".to_owned(),
            }
        };
        let mut page = include_str!("report.html").to_string();
        page.push_str(&format!("<header>CCB　/　私人档案快照　 · 　{} UTC</header><main><h1>{title}</h1><p>回执由队员登记，未经平台联查。文件校验不等于材料完整。仅供本机复核，含题名与文件名。</p><div class=\"totals\"><div>全部题目<b>{total}</b></div><div>已登记待复核<b>{todo}</b></div><div>缺已分类回执<b>{no_receipt}</b></div><div>档案异常<b>{issue}</b></div></div><p>复核与回执统计仅含通过校验的档案。</p><p class=\"usage\">{}</p>{rows}</main></body></html>",stamp(time),html(&usage_line)));
        write_new(&file, page.as_bytes())?;
        Ok(
            json!({"tasks":total,"needs_review":todo,"no_classified_receipt":no_receipt,"receipt_action_required":receipt_action,"integrity_issues":issue,"path":file,"as_of_ms":time}),
        )
    }
}

// Gregorian UTC from elapsed whole days, using 400-year eras.
pub(crate) fn stamp(ms: u64) -> String {
    let z = ms / 86400000 + 719468;
    let era = z / 146097;
    let day = z % 146097;
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let doy = day - (365 * year + year / 4 - year / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = year + era * 400 + u64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        ms / 3600000 % 24,
        ms / 60000 % 60,
        ms / 1000 % 60
    )
}

fn usage_label(v: &Value) -> String {
    let mut parts = vec![match v["tokens"].as_u64() {
        Some(n) => format!("本地已归属 · {} 次请求 · {n} Token", v["requests"]),
        None => "尚无可归属的用量记录".into(),
    }];
    for (field, name) in [("actual_micros", "实付"), ("estimated_micros", "估算")] {
        if let Some(map) = v[field].as_object() {
            for (currency, value) in map {
                if let Some(cost) = super::usage::display_amount(v, field, currency, value) {
                    parts.push(format!(
                        "{name} {currency} {}",
                        cost.trim_end_matches('0').trim_end_matches('.')
                    ));
                }
            }
        }
    }
    for (n, label) in [
        (
            v["conflicts"].as_array().map_or(0, |v| v.len() as u64),
            "条归属或金额冲突未计入",
        ),
        (v["unknown_cost"].as_u64().unwrap_or(0), "次费用未知"),
        (v["unstructured"].as_u64().unwrap_or(0), "份原始记录未计入"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {label}"));
        }
    }
    parts.join("　·　")
}

impl Archive {
    /// Restricted local summaries. Keep revision bindings internal to the host.
    pub fn summary_index(&self, contest: &str) -> Result<(Value, Vec<Value>, String)> {
        let paths = self.contest_paths(contest)?;
        let meta = ledger::summary(&self.base(contest))?;
        require(
            meta["id"] == contest && meta["workspace"] == json!(self.workspace_id()),
            "赛事身份异常",
        )?;
        let mut rows = BTreeMap::new();
        let mut heads = BTreeMap::new();
        for path in paths {
            let b = verified_bundle(&path, false)?;
            require(b.task.contest == contest, "题目归属不匹配")?;
            let s = Summary::annotations(&b);
            let row = json!({"id":b.task.id,"revision":b.records.len(),"review":s.review,
                "needs_receipt_review":s.needs_receipt_review(),"awaiting_receipt":s.awaiting_receipt(),
                "receipt_state":s.receipt_state(),"receipt_hint":s.receipt_hint(),
                "receipt_review_reasons":s.receipt_issues(),"todo_level":s.todo_level(),
                "last_ms":b.records.last().map(|r|r.saved_ms)});
            rows.insert(b.task.id.clone(), row);
            heads.insert(b.task.id, b.head);
        }
        let clock = json!({"started_ms":meta["started_ms"],"ended_ms":meta["ended_ms"]});
        Ok((
            clock,
            rows.into_values().collect(),
            digest(&serde_json::to_vec(&heads)?),
        ))
    }
    /// Ordered metadata only, no filenames, source bodies, hashes, labels or paths.
    pub fn summary_page(
        &self,
        contest: &str,
        task: &str,
        offset: usize,
        limit: usize,
    ) -> Result<(usize, Vec<Value>, String)> {
        require(
            valid_id(contest) && valid_id(task) && (1..=50).contains(&limit),
            "题目或页大小无效",
        )?;
        let found = self.paths_in(Some(contest), Some((contest, task)))?.pop();
        let b = verified_bundle(&found.ok_or("未找到题号")?, false)?;
        require(
            b.task.contest == contest && b.task.id == task,
            "题目归属不匹配",
        )?;
        let rows=b.records.iter().rev().skip(offset).take(limit).map(|r|json!({
            "revision":r.revision,"source":r.source.folder(),"bytes":r.size,"time_ms":r.saved_ms,
            "withdrawn":matches!(r.annotation,Some(Annotation::Filing{..}|Annotation::Excerpt{..}))&&b.withdrawn(r.revision)
        })).collect();
        Ok((b.records.len(), rows, b.head))
    }
    /// Metadata-only view. Full content verification is explicit and never implied by a tile.
    pub fn snapshot(&self) -> Result<Value> {
        self.snapshot_for(None)
    }
    pub fn snapshot_for(&self, focus: Option<(&str, &str)>) -> Result<Value> {
        let cache_key = if focus.is_none() {
            Some((
                self.root.clone(),
                self.workspace_id().unwrap_or("").to_string(),
            ))
        } else {
            None
        };
        let generation = snapshot_generation();
        if let Some(key) = cache_key.as_ref()
            && let Ok(cache) = snapshot_cache().lock()
            && let Some((cached_generation, cached_at, cached)) = cache.get(key)
            && *cached_generation == generation
            && cached_at.elapsed() < SNAPSHOT_CACHE_TTL
        {
            let mut value = cached.clone();
            value["as_of_ms"] = json!(now());
            return Ok(value);
        }
        let mut timeline = None;
        let mut contests = vec![];
        let paths = self.all()?;
        for p in dirs(&self.root.join("contests"))? {
            let meta = ledger::summary(&p)?;
            contests.push(meta);
        }
        let mut tasks = vec![];
        for p in paths {
            let b = verified_bundle(&p, false)?;
            if focus == Some((&b.task.contest, &b.task.id)) {
                timeline = Some(Self::timeline_value(&b, 0));
            }
            let mut row = Summary::of(&b, &p)?.value(&b);
            row["archive_integrity"] = json!("metadata-only");
            row["usage_revision"] = json!(
                b.records
                    .iter()
                    .rev()
                    .find(|r| r.source == Source::Usage)
                    .map(|r| r.revision)
            );
            let mut origins = BTreeMap::new();
            let mut runs = BTreeSet::new();
            for r in &b.records {
                *origins.entry(r.source.folder()).or_insert(0usize) += 1;
                if let Some(Annotation::Log { span }) = &r.annotation {
                    runs.insert((span.origin.folder(), &span.run));
                }
            }
            row["runs"] = json!(runs.len());
            row["origins"] = json!(origins);
            row["last_ms"] = json!(b.records.last().map(|r| r.saved_ms));
            row["source"] = json!(b.records.last().map(|r| r.source.folder()));
            row["path"] = json!(format!("contests/c-{}/{}", b.task.contest, b.task.rel()));
            tasks.push(row);
        }
        let mut value = json!({"contests":contests,"tasks":tasks,"as_of_ms":now(),"workspace_id":self.workspace_id()});
        if let Some(items) = timeline {
            value["timeline"] = items;
        }
        if let Some(key) = cache_key
            && snapshot_generation() == generation
            && let Ok(mut cache) = snapshot_cache().lock()
        {
            if cache.len() > 64 {
                cache.clear();
            }
            cache.insert(key, (generation, std::time::Instant::now(), value.clone()));
        }
        Ok(value)
    }
    pub fn directory(&self) -> &Path {
        &self.root
    }
    pub fn timeline(&self, c: &str, t: &str, before: u64) -> Result<Value> {
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, false)?;
        Ok(Self::timeline_value(&b, before))
    }
    fn timeline_value(b: &Bundle, before: u64) -> Value {
        let rows=b.records.iter().rev()
            .filter(|r|before==0||r.revision<before)
            .take(50)
            .map(|r|{
                let video=match &r.annotation{
                    Some(Annotation::Video{index})=>json!({
                        "session":index.session, "range":index.range(),
                        "parts":index.positions().collect::<Vec<_>>()
                    }),
                    _=>Value::Null
                };
                let run=match &r.annotation{Some(Annotation::Log{span})=>Some(&span.run),Some(Annotation::ToolReport{run,..})=>Some(run),_=>None};
                let excerpt=match &r.annotation { Some(Annotation::Excerpt{reference})=>Some(reference), _=>None };
                let filed=matches!(r.annotation,Some(Annotation::Filing{..}));
                let withdrawn=(filed||excerpt.is_some()) && b.withdrawn(r.revision);
                json!({"rev":r.revision,"video":video,"excerpt":excerpt,"withdrawn":withdrawn,
                    "filed":filed,"withdrawal":matches!(r.annotation,Some(Annotation::Withdrawal{..}|Annotation::Unfile{..})),"previous":r.previous,"file":r.filename,
                    "run":run,"source":r.source.folder(),"bytes":r.size,"path":r.path(),
                    "time":r.saved_ms,"label":r.annotation.as_ref().map(|v|if withdrawn{format!("已撤销 · {}",v.label())}else{v.label()}),"sha256":r.sha256})
            }).collect::<Vec<_>>();
        let first_hash = rows.first().and_then(|row| row["rev"].as_u64()).map(|n| {
            b.records
                .get(n as usize)
                .map_or(b.head.as_str(), |next| next.previous.as_str())
        });
        json!({"items":rows,"first_hash":first_hash,"head":b.head,"revision":b.records.len()})
    }
}

impl Archive {
    /// Only tagged observations and unclassified receipts. Do not parse material bodies.
    pub fn evidence(&self, c: &str, t: &str, before: u64) -> Result<Value> {
        let b = verified_bundle(&self.find(c, t)?, false)?;
        require(b.task.contest == c && b.task.id == t, "题目身份已改变")?;
        let mut rows = vec![];
        let mut next = None;
        for r in b
            .records
            .iter()
            .rev()
            .filter(|r| before == 0 || r.revision < before)
        {
            let (mut item, label) = match &r.annotation {
                Some(
                    a @ (Annotation::ToolReport { .. }
                    | Annotation::Review { .. }
                    | Annotation::Receipt { .. }),
                ) => (serde_json::to_value(a)?, a.label()),
                None if r.source == Source::Receipt => {
                    (json!({"kind":"unclassified"}), "未分类回执".into())
                }
                _ => continue,
            };
            if rows.len() == 20 {
                next = rows.last().and_then(|v: &Value| v["revision"].as_u64());
                break;
            }
            item["label"] = json!(label);
            item["revision"] = json!(r.revision);
            item["filename"] = json!(r.filename);
            item["saved_ms"] = json!(r.saved_ms);
            item["path"] = json!(r.path());
            item["sha256"] = json!(r.sha256);
            rows.push(item);
        }
        Ok(json!({"items":rows,"next":next,"revision":b.records.len(),"head":b.head}))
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
                "ccb-summary-{}-{}-{}",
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
        fn input(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, b"receipt proof").unwrap();
            p
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn receipt(stage: &str, outcome: Outcome) -> Annotation {
        Annotation::Receipt {
            stage: stage.into(),
            outcome,
            origin: None,
            official_ms: None,
            handoff: None,
        }
    }

    fn snapshot_task<'a>(snap: &'a Value, task: &str) -> &'a Value {
        snap["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["task"] == task)
            .unwrap()
    }

    #[test]
    fn awaiting_receipt_is_hint_not_manual_action() -> Result<()> {
        let f = Temp::new();
        let a = Archive::init(&f.root())?;
        a.contest("c", "赛事")?;
        a.task("c", "t1", "类别", "题目")?;

        let st = a.status("c", "t1")?;
        assert_eq!(st["needs_receipt_review"], false, "无回执不得算人工待办");
        assert_eq!(st["awaiting_receipt"], true);
        assert_eq!(st["receipt_state"], "awaiting_receipt");
        assert_eq!(st["todo_level"], "hint");
        assert_eq!(st["receipt_label"], "无回执", "保留未见回执总数口径");
        assert_eq!(st["receipt_review_reasons"], json!([]));
        assert!(
            st["receipt_hint"]
                .as_str()
                .unwrap()
                .contains("不计人工待办")
        );

        let snap = a.snapshot_for(Some(("c", "t1")))?;
        let row = snapshot_task(&snap, "t1");
        assert_eq!(row["needs_receipt_review"], false);
        assert_eq!(row["awaiting_receipt"], true);
        assert_eq!(row["receipt_state"], "awaiting_receipt");
        assert_eq!(row["todo_level"], "hint");

        let (_, rows, _) = a.summary_index("c")?;
        assert_eq!(rows[0]["needs_receipt_review"], false);
        assert_eq!(rows[0]["awaiting_receipt"], true);
        assert_eq!(rows[0]["receipt_state"], "awaiting_receipt");
        assert_eq!(rows[0]["todo_level"], "hint");

        let out = f.0.join("report.html");
        let report = a.report("c", &out)?;
        assert_eq!(report["no_classified_receipt"], 1);
        assert_eq!(report["receipt_action_required"], 0);
        assert_eq!(report["needs_review"], 0);
        Ok(())
    }

    #[test]
    fn receipt_anomalies_require_manual_action() -> Result<()> {
        let f = Temp::new();
        let a = Archive::init(&f.root())?;
        a.contest("c", "赛事")?;
        a.task("c", "t1", "类别", "冲突题")?;
        a.task("c", "t2", "类别", "未知题")?;
        a.task("c", "t3", "类别", "未分类题")?;
        let input = f.input("proof.txt");

        a.annotate("c", "t1", receipt("p1", Outcome::Correct), &input, "k1", 0)?;
        a.annotate(
            "c",
            "t1",
            receipt("p1", Outcome::Incorrect),
            &input,
            "k2",
            1,
        )?;
        a.annotate("c", "t2", receipt("p1", Outcome::Unknown), &input, "k3", 0)?;
        a.import("c", "t3", Source::Receipt, &input, "k4", 0)?;

        let t1 = a.status("c", "t1")?;
        assert_eq!(t1["needs_receipt_review"], true);
        assert_eq!(t1["receipt_state"], "needs_review");
        assert_eq!(t1["todo_level"], "action");
        assert_eq!(t1["awaiting_receipt"], false);
        assert_eq!(t1["receipt_review_reasons"], json!(["conflict"]));

        let t2 = a.status("c", "t2")?;
        assert_eq!(t2["needs_receipt_review"], true);
        assert_eq!(t2["receipt_state"], "needs_review");
        assert_eq!(t2["receipt_review_reasons"], json!(["unknown_outcome"]));

        let t3 = a.status("c", "t3")?;
        assert_eq!(t3["needs_receipt_review"], true);
        assert_eq!(t3["receipt_state"], "needs_review");
        assert_eq!(
            t3["receipt_review_reasons"],
            json!(["unclassified_receipts"])
        );

        let snap = a.snapshot_for(Some(("c", "t1")))?;
        for task in ["t1", "t2", "t3"] {
            let row = snapshot_task(&snap, task);
            assert_eq!(row["needs_receipt_review"], true, "{task}");
            assert_eq!(row["receipt_state"], "needs_review", "{task}");
            assert_eq!(row["todo_level"], "action", "{task}");
        }

        let out = f.0.join("report.html");
        let report = a.report("c", &out)?;
        assert_eq!(report["receipt_action_required"], 3);
        assert_eq!(report["no_classified_receipt"], 1);
        Ok(())
    }

    #[test]
    fn recorded_receipts_without_anomaly_are_not_action() -> Result<()> {
        let f = Temp::new();
        let a = Archive::init(&f.root())?;
        a.contest("c", "赛事")?;
        a.task("c", "t1", "类别", "已登记")?;
        a.task("c", "t2", "类别", "明确错误结果")?;
        let input = f.input("proof.txt");

        a.annotate("c", "t1", receipt("p1", Outcome::Correct), &input, "k1", 0)?;
        a.annotate(
            "c",
            "t1",
            receipt("p2", Outcome::AlreadySolved),
            &input,
            "k2",
            1,
        )?;
        a.annotate(
            "c",
            "t2",
            receipt("p1", Outcome::Incorrect),
            &input,
            "k3",
            0,
        )?;

        let t1 = a.status("c", "t1")?;
        assert_eq!(t1["needs_receipt_review"], false);
        assert_eq!(t1["awaiting_receipt"], false);
        assert_eq!(t1["receipt_state"], "recorded");
        assert_eq!(t1["todo_level"], "none");
        assert_eq!(t1["receipt_review_reasons"], json!([]));
        assert!(t1["receipt_hint"].as_str().unwrap().contains("未发现冲突"));

        let t2 = a.status("c", "t2")?;
        assert_eq!(
            t2["needs_receipt_review"], false,
            "明确错误结果不是待核异常"
        );
        assert_eq!(t2["receipt_state"], "recorded");
        assert_eq!(t2["todo_level"], "none");
        Ok(())
    }
}
