//! 批次 D（V-P0-13 / V-P0-14 后端）：BTFLy 单题候选池、分层调度、首解仲裁、
//! 人工接管、解题提示词与解题包（zip）。
//!
//! 候选池落在 `<赛事档案目录>\人工解题\candidate_pool.json`（独立于档案 schema，
//! 不改 models.json / 任务修订链 schema），重启可恢复；调度元数据（难度/优先级/提示词版本）
//! 全部保存在该文件。
//!
//! 安全边界：
//! - 首解仲裁单题锁：同一题同一时刻只允许一个 `submitting`；相同 flag 以 SHA-256 去重，
//!   不重复提交平台；不保存、不打印、不返回平台令牌或 API Key。
//! - 平台提交复用 `handoff` 的现有门禁、平台地址、DPAPI 令牌与 CTFd attempt 逻辑
//!   （`handoff::submit_raw_flag` 最小包装），不新建平台客户端、不连非配置平台。
//! - 提示词/解题包只含本题元数据、本题附件与只读原理参考；绝不包含平台令牌、API Key、
//!   其他题目、其他队伍资料或中枢配置；zip 由本模块用标准 ZIP（store）写出，不新增 crate。
use super::*;
use ccb_domain::{HandoffStatus, Outcome, ReceiptOrigin, flag_ok};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// 候选池文件 schema 版本。
pub const POOL_SCHEMA: &str = "ccb-collab-pool/1";
/// 提示词模板版本标记（写入指纹，模板改动会递增每题提示词版本）。
const PROMPT_TEMPLATE_ID: &str = "collab-prompt-v1";
const COLLAB_DIR: &str = "人工解题";
const POOL_FILE: &str = "candidate_pool.json";
const ARCHIVE_SUBDIR: &str = "留档";
const PROMPT_FILENAME: &str = "提示词.md";
const MANIFEST_FILENAME: &str = "包清单.json";
const SOLVED_KEEP_MAX: usize = 50;
const SOLVED_RECENT_MAX: usize = 20;
const CLAIM_STALE_MS: u64 = 300_000;
/// BTFLy 同一题自动重试上限（默认 2 次；达到后转 returned，不再自动重派）。
const MAX_BTFLY_ATTEMPTS: u32 = 2;
/// BTFLy 同时可处理的题目容量（候选池 active 上限与交接槽位上限一致）。
pub const BTFLY_CAPACITY: usize = 1;
/// 蜂群简单/中等题随题原理参考文本上限（3–5 条、≤约 1200 字）。
const PRINCIPLE_TEXT_MAX_CHARS: usize = 1200;
const LARGE_ATTACHMENT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ATTACHMENT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PACKAGE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const KNOWLEDGE_MAX_HITS: usize = 5;
const KNOWLEDGE_LINE_MAX: usize = 1024 * 1024;

static POOL_LOCK: Mutex<()> = Mutex::new(());

fn pool_lock() -> MutexGuard<'static, ()> {
    POOL_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

fn plain_path(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn difficulty_label(d: &str) -> &'static str {
    match d {
        "easy" => "简单",
        "hard" => "困难",
        _ => "中等",
    }
}

fn normalize_difficulty(s: &str) -> Option<String> {
    let low = s.trim().to_ascii_lowercase();
    match low.as_str() {
        "easy" | "simple" | "beginner" | "low" | "简单" | "入门" | "低" => Some("easy".into()),
        "medium" | "normal" | "middle" | "中等" | "中" | "普通" => Some("medium".into()),
        "hard" | "difficult" | "expert" | "advanced" | "high" | "困难" | "高" | "高级" => {
            Some("hard".into())
        }
        _ => match low.parse::<u32>() {
            Ok(1) => Some("easy".into()),
            Ok(2) => Some("medium".into()),
            Ok(3) => Some("hard".into()),
            _ => None,
        },
    }
}

fn compute_priority(difficulty: &str, score: Option<u64>) -> i64 {
    let base: i64 = match difficulty {
        "hard" => 3_000_000,
        "medium" => 2_000_000,
        _ => 1_000_000,
    };
    base + score.unwrap_or(0).min(900_000) as i64
}

/// 难度自动分类：平台字段优先；否则按本场相对分值；再按解出人数；再按分类/题名关键词；
/// 无法判断默认中等。首次分类后由候选池保存，后续同步不反复改动。
fn classify_difficulty(
    platform: Option<&str>,
    score: Option<u64>,
    all_scores: &[u64],
    solves: Option<u64>,
    category: &str,
    title: &str,
    extra_text: &str,
) -> (String, &'static str) {
    if let Some(d) = platform.and_then(normalize_difficulty) {
        return (d, "platform");
    }
    let text = format!("{category} {title} {extra_text}").to_lowercase();
    for key in ["入门", "签到", "简单", "低难", "basic", "easy", "beginner"] {
        if text.contains(key) {
            return ("easy".into(), "rule");
        }
    }
    for key in ["困难", "高难", "难题", "高级", "hard", "expert", "advanced"] {
        if text.contains(key) {
            return ("hard".into(), "rule");
        }
    }
    if let Some(s) = score {
        if all_scores.len() >= 3 {
            let mut sorted = all_scores.to_vec();
            sorted.sort_unstable();
            let n = sorted.len();
            let rank = sorted.partition_point(|x| *x < s);
            if rank * 3 < n {
                return ("easy".into(), "rule");
            }
            if rank * 3 >= 2 * n - 1 {
                return ("hard".into(), "rule");
            }
            return ("medium".into(), "rule");
        }
        if s <= 150 {
            return ("easy".into(), "rule");
        }
        if s >= 500 {
            return ("hard".into(), "rule");
        }
        return ("medium".into(), "rule");
    }
    if let Some(n) = solves {
        if n >= 10 {
            return ("easy".into(), "rule");
        }
        if (3..10).contains(&n) {
            return ("medium".into(), "rule");
        }
    }
    ("medium".into(), "default")
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
struct TriedFlag {
    sha256: String,
    result: String,
    at_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct PoolEntry {
    task_id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    difficulty: String,
    #[serde(default)]
    difficulty_source: String,
    #[serde(default)]
    score: Option<u64>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    priority: i64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    enqueued_ms: u64,
    #[serde(default)]
    started_ms: Option<u64>,
    #[serde(default)]
    finished_ms: Option<u64>,
    #[serde(default)]
    last_flag_result: Option<String>,
    #[serde(default)]
    prompt_version: u64,
    #[serde(default)]
    prompt_sha256: Option<String>,
    #[serde(default)]
    prompt_fingerprint: Option<String>,
    #[serde(default)]
    archive_dir: String,
    #[serde(default)]
    was_active: bool,
    #[serde(default)]
    collab_active: bool,
    #[serde(default)]
    platform_solved: bool,
    #[serde(default)]
    submitting_ms: Option<u64>,
    #[serde(default)]
    resume_status: Option<String>,
    #[serde(default)]
    pending_flag_sha256: Option<String>,
    #[serde(default)]
    claim_seq: u32,
    #[serde(default)]
    tried_flags: Vec<TriedFlag>,
    /// 已计入 attempts 的最后一条 BTFLy 回传编号（避免重复同步反复累加）。
    #[serde(default)]
    last_btfly_result_id: Option<String>,
    /// 屏幕墙指定解题方：""自动 / swarm / btfly / human / paused
    #[serde(default)]
    assigned_to: String,
}

impl PoolEntry {
    #[allow(clippy::too_many_arguments)]
    fn new(
        task_id: &str,
        title: &str,
        category: &str,
        difficulty: &str,
        difficulty_source: &str,
        score: Option<u64>,
        source: &str,
        priority: i64,
        archive_dir: String,
        now_ms: u64,
    ) -> Self {
        Self {
            task_id: task_id.to_string(),
            title: title.to_string(),
            category: category.to_string(),
            difficulty: difficulty.to_string(),
            difficulty_source: difficulty_source.to_string(),
            score,
            source: source.to_string(),
            priority,
            status: "queued".into(),
            attempts: 0,
            enqueued_ms: now_ms,
            started_ms: None,
            finished_ms: None,
            last_flag_result: None,
            prompt_version: 0,
            prompt_sha256: None,
            prompt_fingerprint: None,
            archive_dir,
            was_active: false,
            collab_active: false,
            platform_solved: false,
            submitting_ms: None,
            resume_status: None,
            pending_flag_sha256: None,
            claim_seq: 0,
            tried_flags: vec![],
            last_btfly_result_id: None,
            assigned_to: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct PoolFile {
    schema: String,
    contest: String,
    #[serde(default)]
    updated_ms: u64,
    /// 兼容旧字段：等于 `active_tasks` 的第一名；没有 active 时保留旧口径的占用题。
    #[serde(default)]
    active_task: Option<String>,
    /// 当前全部 active 题号（最多 `BTFLY_CAPACITY` 个，按优先级/入池时间排序）。
    #[serde(default)]
    active_tasks: Vec<String>,
    #[serde(default)]
    entries: Vec<PoolEntry>,
}

impl PoolFile {
    fn new(contest: &str) -> Self {
        Self {
            schema: POOL_SCHEMA.into(),
            contest: contest.into(),
            updated_ms: 0,
            active_task: None,
            active_tasks: vec![],
            entries: vec![],
        }
    }
}

#[derive(Clone, Default, Debug)]
struct PlatformTaskInfo {
    id: Option<String>,
    name: Option<String>,
    difficulty: Option<String>,
    score: Option<u64>,
    solves: Option<u64>,
    solved_by_me: bool,
    priority: Option<i64>,
}

fn value_string(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        match v.get(*k) {
            Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.clone()),
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}

fn value_u64(v: &Value, keys: &[&str]) -> Option<u64> {
    for k in keys {
        if let Some(n) = v.get(*k).and_then(Value::as_u64) {
            return Some(n);
        }
    }
    None
}

fn parse_platform_item(v: &Value, id_hint: Option<&str>) -> Option<PlatformTaskInfo> {
    if !v.is_object() {
        return None;
    }
    let difficulty = v
        .get("difficulty")
        .and_then(|d| match d {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Object(o) => o
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| o.get("id").and_then(Value::as_u64).map(|n| n.to_string())),
            _ => None,
        })
        .or_else(|| value_string(v, &["level", "difficulty_name"]));
    let solves = v
        .get("solves")
        .and_then(|s| s.as_u64().or_else(|| s.as_array().map(|a| a.len() as u64)));
    let solves = solves.or_else(|| value_u64(v, &["solve_count", "solves_count", "solved_count"]));
    let solved_by_me = v
        .get("solved_by_me")
        .and_then(Value::as_bool)
        .or_else(|| v.get("solved").and_then(Value::as_bool))
        .unwrap_or(false);
    let info = PlatformTaskInfo {
        id: value_string(v, &["id", "task_id", "task", "challenge_id"])
            .or_else(|| id_hint.map(str::to_owned)),
        name: value_string(v, &["name", "title"]),
        difficulty,
        score: value_u64(v, &["value", "score", "points"]),
        solves,
        solved_by_me,
        priority: v.get("priority").and_then(Value::as_i64),
    };
    (info.id.is_some() || info.name.is_some()).then_some(info)
}

fn platform_rows(v: &Value) -> Vec<PlatformTaskInfo> {
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| parse_platform_item(x, None))
            .collect();
    }
    if let Some(obj) = v.as_object() {
        for key in ["challenges", "tasks", "data"] {
            if let Some(inner) = obj.get(key) {
                if let Some(arr) = inner.as_array() {
                    return arr
                        .iter()
                        .filter_map(|x| parse_platform_item(x, None))
                        .collect();
                }
                if let Some(map) = inner.as_object() {
                    return map
                        .iter()
                        .filter_map(|(k, val)| parse_platform_item(val, Some(k)))
                        .collect();
                }
            }
        }
        return obj
            .iter()
            .filter_map(|(k, val)| parse_platform_item(val, Some(k)))
            .collect();
    }
    vec![]
}

/// 可选的平台题目缓存（只读）：供难度/分值/平台已解信息使用。不修改档案 schema。
/// 依次尝试 `人工解题/platform_tasks.json`、`platform/challenges.json`、`platform_tasks.json`。
fn read_platform_infos(base: &Path) -> Vec<PlatformTaskInfo> {
    let candidates = [
        base.join(COLLAB_DIR).join("platform_tasks.json"),
        base.join("platform").join("challenges.json"),
        base.join("platform_tasks.json"),
    ];
    for path in candidates {
        if let Ok(text) = fs::read_to_string(&path)
            && let Ok(v) = serde_json::from_str::<Value>(&text)
        {
            let rows = platform_rows(&v);
            if !rows.is_empty() {
                return rows;
            }
        }
    }
    vec![]
}

fn info_for<'a>(
    infos: &'a [PlatformTaskInfo],
    task_id: &str,
    title: &str,
) -> Option<&'a PlatformTaskInfo> {
    infos
        .iter()
        .find(|i| i.id.as_deref() == Some(task_id) || i.name.as_deref() == Some(title))
}

fn receipt_solved_label(b: &Bundle) -> Option<&'static str> {
    let mut already = false;
    for r in &b.records {
        if let Some(Annotation::Receipt { outcome, .. }) = &r.annotation {
            match outcome {
                Outcome::Correct => return Some("correct"),
                Outcome::AlreadySolved => already = true,
                _ => {}
            }
        }
    }
    already.then_some("already_solved")
}

fn btfly_returned_unsolved(b: &Bundle) -> bool {
    b.records
        .iter()
        .rev()
        .find_map(|r| match &r.annotation {
            Some(Annotation::BtflyResult { status, .. }) => Some(*status),
            _ => None,
        })
        .is_some_and(|s| !matches!(s, HandoffStatus::Solved))
}

fn handoff_timeout_unresolved(b: &Bundle) -> bool {
    crate::handoff::states(b).iter().any(|r| {
        r.reason == "timeout-unresolved"
            && r.state != "cancelled"
            && !matches!(
                r.outcome,
                Some(Outcome::Correct) | Some(Outcome::AlreadySolved)
            )
    })
}

fn unsolved_signal(b: &Bundle) -> bool {
    crate::handoff::swarm_unresolved(b)
        || btfly_returned_unsolved(b)
        || handoff_timeout_unresolved(b)
}

/// 最近一条 BTFLy 回传：返回 (交接单编号, 是否为未解回传)。
fn latest_btfly_result(b: &Bundle) -> Option<(String, bool)> {
    b.records.iter().rev().find_map(|r| match &r.annotation {
        Some(Annotation::BtflyResult { id, status, .. }) => {
            Some((id.clone(), *status != HandoffStatus::Solved))
        }
        _ => None,
    })
}

fn archive_dir_for(base: &Path, task: &str) -> PathBuf {
    base.join(COLLAB_DIR).join(task).join(ARCHIVE_SUBDIR)
}

fn archive_dir_string(base: &Path, task: &str) -> String {
    plain_path(&archive_dir_for(base, task))
}

fn pool_path(base: &Path) -> PathBuf {
    base.join(COLLAB_DIR).join(POOL_FILE)
}

fn load_pool(base: &Path, c: &str) -> Result<PoolFile> {
    let path = pool_path(base);
    if !path.try_exists()? {
        return Ok(PoolFile::new(c));
    }
    let pool: PoolFile = json(&path).map_err(|_| "候选池文件损坏，请备份后检查或重建")?;
    require(pool.schema == POOL_SCHEMA, "候选池版本不兼容")?;
    require(pool.contest == c, "候选池赛事不匹配")?;
    Ok(pool)
}

fn save_pool(base: &Path, pool: &mut PoolFile, now_ms: u64) -> Result<()> {
    let dir = base.join(COLLAB_DIR);
    fs::create_dir_all(&dir)?;
    pool.updated_ms = now_ms;
    store_json(&pool_path(base), pool)
}

fn normalize_pool(pool: &mut PoolFile, base: &Path, now_ms: u64) {
    // 同题去重（保留第一条）。
    let mut seen = BTreeSet::new();
    let mut deduped: Vec<PoolEntry> = Vec::with_capacity(pool.entries.len());
    for mut e in pool.entries.drain(..) {
        let adir = archive_dir_string(base, &e.task_id);
        if e.archive_dir != adir {
            e.archive_dir = adir;
        }
        if !valid_id(&e.task_id) || !seen.insert(e.task_id.clone()) {
            continue;
        }
        if let Some(d) = normalize_difficulty(&e.difficulty) {
            if e.difficulty != d {
                e.difficulty = d;
            }
        } else {
            e.difficulty = "medium".into();
            e.difficulty_source = "default".into();
        }
        if e.source.is_empty() {
            e.source = "manual".into();
        }
        if !matches!(e.assigned_to.as_str(), "" | "swarm" | "btfly" | "human" | "paused") {
            e.assigned_to.clear();
        }
        if e.assigned_to == "human" && e.status == "queued" {
            // 人工指定但尚未接管时仍留在候选池，不自动派发给 BTFLy
        }
        if e.priority == 0 {
            e.priority = compute_priority(&e.difficulty, e.score);
        }
        if !matches!(
            e.status.as_str(),
            "queued"
                | "active"
                | "human_working"
                | "returned"
                | "solved"
                | "removed"
                | "submitting"
        ) {
            e.status = "queued".into();
        }
        if matches!(e.status.as_str(), "queued" | "active") && e.attempts >= MAX_BTFLY_ATTEMPTS {
            e.status = "returned".into();
            e.finished_ms.get_or_insert(now_ms);
            e.collab_active = false;
            e.was_active = false;
        }
        if e.enqueued_ms == 0 {
            e.enqueued_ms = now_ms;
        }
        // 崩溃遗留的 submitting 超过时限按「结果未知」收口，避免永久卡住。
        if e.status == "submitting"
            && e.submitting_ms
                .is_none_or(|t| now_ms.saturating_sub(t) > CLAIM_STALE_MS)
        {
            if let Some(hash) = e.pending_flag_sha256.take()
                && !e.tried_flags.iter().any(|f| f.sha256 == hash)
            {
                e.tried_flags.push(TriedFlag {
                    sha256: hash,
                    result: "unknown".into(),
                    at_ms: now_ms,
                });
                e.last_flag_result = Some("unknown".into());
            }
            let resume = e.resume_status.take().unwrap_or_else(|| "queued".into());
            e.status = if resume == "submitting" {
                "queued".into()
            } else {
                resume
            };
            e.submitting_ms = None;
        }
        deduped.push(e);
    }
    pool.entries = deduped;

    // 最多 BTFLY_CAPACITY 个 active：按优先级/入池时间/开始时间保留前 5，其余降回 queued。
    let mut actives: Vec<usize> = pool
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.status == "active")
        .map(|(i, _)| i)
        .collect();
    actives.sort_by(|&a, &b| {
        let ea = &pool.entries[a];
        let eb = &pool.entries[b];
        eb.priority
            .cmp(&ea.priority)
            .then(ea.enqueued_ms.cmp(&eb.enqueued_ms))
            .then(ea.started_ms.cmp(&eb.started_ms))
            .then(ea.task_id.cmp(&eb.task_id))
    });
    if actives.len() > BTFLY_CAPACITY {
        for &i in actives.iter().skip(BTFLY_CAPACITY) {
            let e = &mut pool.entries[i];
            e.status = "queued".into();
            e.collab_active = false;
            e.was_active = false;
        }
        actives.truncate(BTFLY_CAPACITY);
    }
    let active_ids: Vec<String> = actives
        .iter()
        .map(|&i| pool.entries[i].task_id.clone())
        .collect();

    let occupies = |e: &PoolEntry| {
        e.status == "active"
            || (e.status == "submitting" && e.resume_status.as_deref() == Some("active"))
            || (e.status == "human_working" && (e.collab_active || e.was_active))
    };
    let legacy_active = match pool.active_task.as_deref() {
        Some(id) => pool
            .entries
            .iter()
            .position(|e| e.task_id == id && occupies(e)),
        None => None,
    }
    .or_else(|| {
        pool.entries
            .iter()
            .position(|e| e.status == "human_working" && (e.collab_active || e.was_active))
    });
    if let Some(first) = active_ids.first() {
        pool.active_task = Some(first.clone());
    } else {
        pool.active_task = legacy_active.map(|i| pool.entries[i].task_id.clone());
    }
    pool.active_tasks = if active_ids.is_empty() {
        pool.active_task.iter().cloned().collect()
    } else {
        active_ids
    };

    // 最近已解记录只保留有限条，避免候选池无限增长。
    let mut solved: Vec<(u64, usize)> = pool
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.status == "solved")
        .map(|(i, e)| (e.finished_ms.unwrap_or(e.enqueued_ms), i))
        .collect();
    if solved.len() > SOLVED_KEEP_MAX {
        solved.sort_by_key(|(t, i)| (*t, *i));
        let mut drop_set = BTreeSet::new();
        for &(_, i) in solved.iter().take(solved.len() - SOLVED_KEEP_MAX) {
            drop_set.insert(i);
        }
        let mut idx = 0usize;
        pool.entries.retain(|_| {
            let keep = !drop_set.contains(&idx);
            idx += 1;
            keep
        });
    }
}

fn entry_status_rank(status: &str) -> u8 {
    match status {
        "active" | "submitting" => 0,
        "human_working" => 1,
        "queued" => 2,
        _ => 3,
    }
}

fn entry_value(e: &PoolEntry) -> Value {
    json!({
        "task_id": e.task_id,
        "title": e.title,
        "category": e.category,
        "difficulty": e.difficulty,
        "difficulty_label": difficulty_label(&e.difficulty),
        "score": e.score,
        "source": e.source,
        "priority": e.priority,
        "status": e.status,
        "attempts": e.attempts,
        "enqueued_ms": e.enqueued_ms,
        "started_ms": e.started_ms,
        "finished_ms": e.finished_ms,
        "last_flag_result": e.last_flag_result,
        "prompt_version": e.prompt_version,
        "archive_dir": e.archive_dir,
        "was_active": e.was_active,
        "collab_active": e.collab_active,
        "platform_solved": e.platform_solved,
        "assigned_to": e.assigned_to
    })
}

fn pool_value(c: &str, pool: &PoolFile, stats: Option<&SyncStats>) -> Value {
    let mut active: Vec<&PoolEntry> = pool
        .entries
        .iter()
        .filter(|e| e.status != "solved" && e.status != "removed")
        .collect();
    active.sort_by(|a, b| {
        entry_status_rank(&a.status)
            .cmp(&entry_status_rank(&b.status))
            .then(b.priority.cmp(&a.priority))
            .then(a.enqueued_ms.cmp(&b.enqueued_ms))
            .then(a.task_id.cmp(&b.task_id))
    });
    let mut solved: Vec<&PoolEntry> = pool
        .entries
        .iter()
        .filter(|e| e.status == "solved")
        .collect();
    solved.sort_by(|a, b| {
        b.finished_ms
            .unwrap_or(0)
            .cmp(&a.finished_ms.unwrap_or(0))
            .then(a.task_id.cmp(&b.task_id))
    });
    let mut out = json!({
        "ok": true,
        "contest": c,
        "updated_ms": pool.updated_ms,
        "capacity": BTFLY_CAPACITY,
        "active_task": pool.active_task,
        "active_tasks": pool.active_tasks,
        "entries": active.into_iter().map(entry_value).collect::<Vec<_>>(),
        "solved_recent": solved.into_iter().take(SOLVED_RECENT_MAX).map(entry_value).collect::<Vec<_>>()
    });
    if let Some(s) = stats {
        out["sync"] = s.value();
    }
    out
}

#[derive(Default, Clone, Copy, Debug)]
struct SyncStats {
    added: usize,
    solved: usize,
    updated: usize,
    unreadable: usize,
    task_count: usize,
}

impl SyncStats {
    fn changed(&self) -> bool {
        self.added + self.solved + self.updated > 0
    }
    fn value(&self) -> Value {
        json!({
            "added": self.added,
            "solved": self.solved,
            "updated": self.updated,
            "unreadable": self.unreadable,
            "task_count": self.task_count
        })
    }
}

struct TaskView {
    id: String,
    title: String,
    category: String,
    score: Option<u64>,
    difficulty_hint: Option<String>,
    solves: Option<u64>,
    solved_by_me: bool,
    solved_label: Option<&'static str>,
    unsolved: bool,
    priority_hint: Option<i64>,
    /// BTFLy 是否已回传未解结果，以及对应交接单编号。
    btfly_returned: bool,
    btfly_result_id: Option<String>,
}

impl Archive {
    /// 找到安装目录下蜂群 extension 的协作计划路径（仅当存在 `01-Swarm/extension` 时）。
    fn swarm_plan_path(&self) -> Option<PathBuf> {
        let mut cur = Some(self.root.as_path());
        for _ in 0..8 {
            let dir = cur?.join("01-Swarm").join("extension");
            if dir.is_dir() {
                return Some(dir.join("collab-plan.json"));
            }
            cur = cur?.parent();
        }
        None
    }

    /// 将分层调度计划原子导出给蜂群协调器（只含题目标识/原理文本，不含凭据）。
    pub fn export_collab_plan(&self, c: &str, plan: &Value) -> Result<Option<PathBuf>> {
        let Some(path) = self.swarm_plan_path() else {
            return Ok(None);
        };
        let mut out = plan.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.insert("schema".into(), json!("ccb-collab-plan-export/1"));
            obj.insert("contest".into(), json!(c));
            obj.insert("contest_name".into(), json!(contest_name(&self.base(c))));
            obj.insert("exported_ms".into(), json!(now()));
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&out)?)?;
        fs::rename(&tmp, &path)?;
        Ok(Some(path))
    }

    /// 无活动赛事时移除导出的协作计划，避免蜂群读取过期阶段。
    pub fn clear_collab_plan_export(&self) {
        if let Some(path) = self.swarm_plan_path() {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(path.with_extension("json.tmp"));
        }
    }

    fn collab_base(&self, c: &str) -> Result<PathBuf> {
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
}

fn contest_name(base: &Path) -> String {
    json::<Value>(&base.join("contest.json"))
        .ok()
        .and_then(|v| v["name"].as_str().map(str::to_owned))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "未命名赛事".into())
}

/// 分层调度规划用的单题观测（由任务视图 + 候选池快照投影）。
#[derive(Clone, Debug)]
struct PlanTask {
    task_id: String,
    title: String,
    category: String,
    difficulty: String,
    score: Option<u64>,
    priority: i64,
    solves: Option<u64>,
    solved: bool,
    failed: bool,
    human: bool,
}

impl PlanTask {
    /// 蜂群仍待领取的题：未解出、未失败进池、未被人工占用。
    fn open(&self) -> bool {
        !self.solved && !self.failed && !self.human
    }
}

fn difficulty_rank(d: &str) -> u8 {
    match d {
        "easy" => 1,
        "medium" => 2,
        "hard" => 3,
        _ => 4,
    }
}

/// 蜂群批量题排序：难度升序 → 相对分值升序（先易/低分抢速度）→ 解出人数降序。
fn sorted_swarm_tasks(mut tasks: Vec<&PlanTask>) -> Vec<&PlanTask> {
    tasks.sort_by(|a, b| {
        difficulty_rank(&a.difficulty)
            .cmp(&difficulty_rank(&b.difficulty))
            .then(
                a.score
                    .unwrap_or(u64::MAX)
                    .cmp(&b.score.unwrap_or(u64::MAX)),
            )
            .then(b.solves.unwrap_or(0).cmp(&a.solves.unwrap_or(0)))
            .then(a.task_id.cmp(&b.task_id))
    });
    tasks
}

fn bounded_principles_text(refs: &[PrincipleRef]) -> String {
    let mut text = String::new();
    for p in refs {
        text.push_str(&format!("- [{}] {}：{}\n", p.node_id, p.title, p.summary));
    }
    if text.chars().count() > PRINCIPLE_TEXT_MAX_CHARS {
        truncate_chars(&text, PRINCIPLE_TEXT_MAX_CHARS.saturating_sub(1))
    } else {
        text
    }
}

fn plan_task_value(
    t: &PlanTask,
    paired: bool,
    need_principles: bool,
    refs: &[PrincipleRef],
) -> Value {
    json!({
        "task_id": t.task_id,
        "title": t.title,
        "category": t.category,
        "difficulty": t.difficulty,
        "difficulty_label": difficulty_label(&t.difficulty),
        "score": t.score,
        "priority": t.priority,
        "paired_with_btfly": paired,
        "need_principles": need_principles,
        "principles_count": refs.len(),
        "principles": refs,
        "principles_text": bounded_principles_text(refs)
    })
}

/// 三阶段分层调度规划（纯函数，无 IO/无网络）：
/// ① 开局蜂群简单题（带 3–5 条精简原理、≤1200 字）→ ② 中等题 → ③ 与 BTFLy 同题攻坚困难。
/// BTFLy 候选池容量 5 题；人工占用题不自动派发；三阶段切换不丢已入池的失败题。
fn plan_layered_schedule<F>(tasks: &[PlanTask], pool: &PoolFile, principles_for: &F) -> Value
where
    F: Fn(&PlanTask) -> Vec<PrincipleRef>,
{
    let active_id = pool.active_task.clone().filter(|id| {
        pool.entries
            .iter()
            .any(|e| &e.task_id == id && !matches!(e.status.as_str(), "solved" | "removed"))
    });
    let mut queue: Vec<&PoolEntry> = pool
        .entries
        .iter()
        .filter(|e| !matches!(e.status.as_str(), "solved" | "removed"))
        .collect();
    queue.sort_by(|a, b| {
        entry_status_rank(&a.status)
            .cmp(&entry_status_rank(&b.status))
            .then(b.priority.cmp(&a.priority))
            .then(a.enqueued_ms.cmp(&b.enqueued_ms))
            .then(a.task_id.cmp(&b.task_id))
    });
    let btfly_next = if active_id.is_none() {
        queue
            .iter()
            .find(|e| e.status == "queued" && !e.platform_solved)
            .map(|e| e.task_id.clone())
    } else {
        None
    };

    let easy: Vec<&PlanTask> = sorted_swarm_tasks(
        tasks
            .iter()
            .filter(|t| t.difficulty == "easy" && t.open())
            .collect(),
    );
    let medium: Vec<&PlanTask> = sorted_swarm_tasks(
        tasks
            .iter()
            .filter(|t| t.difficulty == "medium" && t.open())
            .collect(),
    );
    let (stage, phase, label, reason, swarm_refs, paired): (
        u8,
        &str,
        &str,
        String,
        Vec<PlanTask>,
        Option<String>,
    ) = if !easy.is_empty() {
        (
            1,
            "easy",
            "① 开局·抢简单",
            format!(
                "开局阶段：蜂群优先清简单题（剩余 {} 题，随题附精简原理参考），BTFLy 同时最多做候选池 {} 题",
                easy.len(),
                BTFLY_CAPACITY
            ),
            easy.into_iter().cloned().collect(),
            None,
        )
    } else if !medium.is_empty() {
        (
            2,
            "medium",
            "② 蜂群清中等",
            format!(
                "简单题已全部结束：蜂群转入中等题（剩余 {} 题）；失败题已在候选池排队",
                medium.len()
            ),
            medium.into_iter().cloned().collect(),
            None,
        )
    } else {
        let active_entry = active_id
            .as_deref()
            .and_then(|id| pool.entries.iter().find(|e| e.task_id == id));
        let paired_id = active_entry
            .filter(|e| e.difficulty == "hard" && e.status != "human_working")
            .map(|e| e.task_id.clone())
            .or_else(|| {
                queue
                    .iter()
                    .find(|e| e.difficulty == "hard" && e.status == "queued" && !e.platform_solved)
                    .map(|e| e.task_id.clone())
            });
        let mut hard_refs: Vec<PlanTask> = vec![];
        if let Some(id) = paired_id.as_deref() {
            if let Some(t) = tasks.iter().find(|t| t.task_id == id) {
                hard_refs.push(t.clone());
            } else if let Some(e) = pool.entries.iter().find(|e| e.task_id == id) {
                // 池中有记录但任务视图缺失时仍按池元数据规划。
                hard_refs.push(PlanTask {
                    task_id: e.task_id.clone(),
                    title: e.title.clone(),
                    category: e.category.clone(),
                    difficulty: "hard".into(),
                    score: e.score,
                    priority: e.priority,
                    solves: None,
                    solved: false,
                    failed: true,
                    human: false,
                });
            }
        }
        let reason = if paired_id.is_some() {
            "简单/中等已清完：蜂群加入 BTFLy 当前困难题同题攻坚（谁先解出谁走首解仲裁）".into()
        } else {
            "无待攻坚困难题，蜂群空闲".into()
        };
        (3, "hard", "③ 攻坚困难", reason, hard_refs, paired_id)
    };

    let swarm_tasks: Vec<Value> = swarm_refs
        .iter()
        .map(|t| {
            let is_paired = paired.as_deref() == Some(t.task_id.as_str());
            let need_principles = matches!(t.difficulty.as_str(), "easy" | "medium");
            let refs: Vec<PrincipleRef> = if need_principles {
                principles_for(t)
                    .into_iter()
                    .take(KNOWLEDGE_MAX_HITS)
                    .collect()
            } else {
                vec![]
            };
            plan_task_value(t, is_paired, need_principles, &refs)
        })
        .collect();
    let human_tasks: Vec<&str> = pool
        .entries
        .iter()
        .filter(|e| e.status == "human_working")
        .map(|e| e.task_id.as_str())
        .collect();
    let candidate_queue: Vec<Value> = queue
        .iter()
        .map(|e| {
            json!({
                "task_id": e.task_id,
                "title": e.title,
                "difficulty": e.difficulty,
                "difficulty_label": difficulty_label(&e.difficulty),
                "priority": e.priority,
                "status": e.status,
                "attempts": e.attempts,
                "source": e.source,
                "enqueued_ms": e.enqueued_ms
            })
        })
        .collect();
    let idle = swarm_tasks.is_empty() && active_id.is_none();
    json!({
        "phase": phase,
        "stage": stage,
        "stage_label": label,
        "swarm_tasks": swarm_tasks,
        "btfly_active": active_id,
        "btfly_active_tasks": pool.active_tasks,
        "btfly_capacity": BTFLY_CAPACITY,
        "btfly_next": btfly_next,
        "paired_with_btfly": paired,
        "candidate_queue": candidate_queue,
        "human_tasks": human_tasks,
        "idle": idle,
        "reason": reason
    })
}

impl Archive {
    /// 读取本场全部任务视图（档案 + 可选平台缓存），供候选池同步与分层调度共用。
    fn collect_task_views(&self, c: &str, base: &Path) -> Result<(Vec<TaskView>, usize)> {
        let infos = read_platform_infos(base);
        let mut views: Vec<TaskView> = vec![];
        let mut unreadable = 0usize;
        for p in self.contest_paths(c)? {
            let b = match verified_bundle(&p, false) {
                Ok(b) => b,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            let info = info_for(&infos, &b.task.id, &b.task.title);
            let (btfly_result_id, btfly_returned) = latest_btfly_result(&b)
                .map_or((None, false), |(id, returned)| (Some(id), returned));
            views.push(TaskView {
                id: b.task.id.clone(),
                title: b.task.title.clone(),
                category: b.task.category.clone(),
                score: info.and_then(|i| i.score),
                difficulty_hint: info.and_then(|i| i.difficulty.clone()),
                solves: info.and_then(|i| i.solves),
                solved_by_me: info.is_some_and(|i| i.solved_by_me),
                solved_label: receipt_solved_label(&b),
                unsolved: unsolved_signal(&b),
                priority_hint: info.and_then(|i| i.priority),
                btfly_returned,
                btfly_result_id,
            });
        }
        Ok((views, unreadable))
    }

    fn sync_pool_locked(
        &self,
        c: &str,
        base: &Path,
        pool: &mut PoolFile,
        now_ms: u64,
    ) -> Result<SyncStats> {
        let (views, unreadable) = self.collect_task_views(c, base)?;
        let mut stats = SyncStats {
            unreadable,
            ..Default::default()
        };
        stats.task_count = views.len();
        let all_scores: Vec<u64> = views.iter().filter_map(|v| v.score).collect();
        for v in &views {
            let solved = if let Some(label) = v.solved_label {
                Some(label)
            } else if v.solved_by_me {
                Some("already_solved")
            } else {
                None
            };
            if let Some(i) = pool.entries.iter().position(|e| e.task_id == v.id) {
                let mut clear_active = false;
                {
                    let e = &mut pool.entries[i];
                    if e.title != v.title {
                        e.title = v.title.clone();
                        stats.updated += 1;
                    }
                    if e.category != v.category {
                        e.category = v.category.clone();
                        stats.updated += 1;
                    }
                    let adir = archive_dir_string(base, &v.id);
                    if e.archive_dir != adir {
                        e.archive_dir = adir;
                        stats.updated += 1;
                    }
                    if v.score.is_some() && e.score != v.score {
                        e.score = v.score;
                        e.priority = compute_priority(&e.difficulty, e.score);
                        stats.updated += 1;
                    }
                    if let Some(label) = solved
                        && e.status != "solved"
                    {
                        e.status = "solved".into();
                        e.finished_ms = Some(now_ms);
                        if e.last_flag_result.is_none() {
                            e.last_flag_result = Some(label.to_string());
                        }
                        if label == "already_solved" {
                            e.platform_solved = true;
                        }
                        e.collab_active = false;
                        e.was_active = false;
                        e.resume_status = None;
                        e.submitting_ms = None;
                        e.pending_flag_sha256 = None;
                        if pool.active_task.as_deref() == Some(v.id.as_str()) {
                            clear_active = true;
                        }
                        stats.solved += 1;
                    } else if v.btfly_returned
                        && v.btfly_result_id.is_some()
                        && e.last_btfly_result_id != v.btfly_result_id
                        && !matches!(
                            e.status.as_str(),
                            "solved" | "removed" | "submitting" | "returned"
                        )
                    {
                        // BTFLy 回传未解/出错：attempts+1；未达上限回 queued 再派发，
                        // 达到上限转 returned 留给人，不无限循环。人工占用中只记录回传，
                        // 不抢走人工题。
                        e.last_btfly_result_id = v.btfly_result_id.clone();
                        if e.status == "human_working" {
                            stats.updated += 1;
                        } else {
                            e.attempts = e.attempts.saturating_add(1);
                            e.last_flag_result = Some("btfly_unsolved".into());
                            e.was_active = false;
                            e.collab_active = false;
                            if e.attempts >= MAX_BTFLY_ATTEMPTS {
                                e.status = "returned".into();
                                e.finished_ms = Some(now_ms);
                            } else {
                                e.status = "queued".into();
                                e.started_ms = None;
                            }
                            if pool.active_task.as_deref() == Some(v.id.as_str()) {
                                clear_active = true;
                            }
                            stats.updated += 1;
                        }
                    }
                }
                if clear_active {
                    pool.active_task = None;
                }
                continue;
            }
            if solved.is_some() {
                continue;
            }
            let (difficulty, dsource) = classify_difficulty(
                v.difficulty_hint.as_deref(),
                v.score,
                &all_scores,
                v.solves,
                &v.category,
                &v.title,
                "",
            );
            if difficulty == "hard" || v.unsolved {
                let source = if difficulty == "hard" {
                    "hard_start"
                } else {
                    "swarm_unsolved"
                };
                let priority = v
                    .priority_hint
                    .unwrap_or_else(|| compute_priority(&difficulty, v.score));
                let mut entry = PoolEntry::new(
                    &v.id,
                    &v.title,
                    &v.category,
                    &difficulty,
                    dsource,
                    v.score,
                    source,
                    priority,
                    archive_dir_string(base, &v.id),
                    now_ms,
                );
                if v.btfly_returned {
                    entry.attempts = 1;
                    entry.last_btfly_result_id = v.btfly_result_id.clone();
                    entry.last_flag_result = Some("btfly_unsolved".into());
                    if entry.attempts >= MAX_BTFLY_ATTEMPTS {
                        entry.status = "returned".into();
                        entry.finished_ms = Some(now_ms);
                    }
                }
                pool.entries.push(entry);
                stats.added += 1;
            }
        }
        Ok(stats)
    }

    fn ensure_pool_entry(
        &self,
        c: &str,
        base: &Path,
        pool: &mut PoolFile,
        t: &str,
        source: &str,
        now_ms: u64,
    ) -> Result<usize> {
        if let Some(i) = pool.entries.iter().position(|e| e.task_id == t) {
            return Ok(i);
        }
        let p = self.find(c, t)?;
        let b = verified_bundle(&p, false)?;
        let infos = read_platform_infos(base);
        let info = info_for(&infos, &b.task.id, &b.task.title);
        let all_scores: Vec<u64> = infos.iter().filter_map(|i| i.score).collect();
        let score = info.and_then(|i| i.score);
        let (difficulty, dsource) = classify_difficulty(
            info.and_then(|i| i.difficulty.as_deref()),
            score,
            &all_scores,
            info.and_then(|i| i.solves),
            &b.task.category,
            &b.task.title,
            "",
        );
        let priority = info
            .and_then(|i| i.priority)
            .unwrap_or_else(|| compute_priority(&difficulty, score));
        pool.entries.push(PoolEntry::new(
            &b.task.id,
            &b.task.title,
            &b.task.category,
            &difficulty,
            dsource,
            score,
            source,
            priority,
            archive_dir_string(base, t),
            now_ms,
        ));
        Ok(pool.entries.len() - 1)
    }

    fn load_synced_pool(&self, c: &str, base: &Path) -> Result<(PoolFile, SyncStats, bool, bool)> {
        let existed = pool_path(base).try_exists()?;
        let mut pool = load_pool(base, c)?;
        let now_ms = now();
        let stats = self.sync_pool_locked(c, base, &mut pool, now_ms)?;
        let before = pool.clone();
        normalize_pool(&mut pool, base, now_ms);
        let dirty = !existed || stats.changed() || pool != before;
        Ok((pool, stats, dirty, existed))
    }

    /// 1) `collab-pool [contest]`：读/初始化候选池，合并当前任务状态并返回快照。
    pub fn collab_pool(&self, c: &str) -> Result<Value> {
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        if dirty {
            save_pool(&base, &mut pool, now())?;
        }
        Ok(pool_value(c, &pool, Some(&stats)))
    }

    /// （2）`collab-sync [contest]`：按档案/任务/交接状态同步候选池（难度、困难题开局入池、
    /// 蜂群未解入池、已解出移出并保留最近已解记录）。
    pub fn collab_sync(&self, c: &str) -> Result<Value> {
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        if dirty {
            save_pool(&base, &mut pool, now())?;
        }
        Ok(pool_value(c, &pool, Some(&stats)))
    }

    fn active_entry(pool: &PoolFile) -> Option<&PoolEntry> {
        let id = pool.active_task.as_deref()?;
        pool.entries.iter().find(|e| e.task_id == id)
    }

    /// （3）`collab-schedule [contest]`：BTFLy 候选池容量 `BTFLY_CAPACITY`（5）个 active；
    /// 当 active 少于容量时从 queued 按优先级（困难高分优先 + 入池时间）一次补齐多题，
    /// 满 5 时不再派发；人工 human_working 与已完成/提交中状态不被抢占。
    pub fn collab_schedule(&self, c: &str) -> Result<Value> {
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let now_ms = now();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        let mut changed = dirty;
        let active_before = pool.entries.iter().filter(|e| e.status == "active").count();
        let mut selected: Vec<String> = vec![];
        let mut dispatched_tasks: Vec<Value> = vec![];
        let reason: String;
        if active_before >= BTFLY_CAPACITY {
            reason = format!(
                "BTFLy 容量已满（{active_before}/{BTFLY_CAPACITY} 个 active），暂不派发新题"
            );
        } else {
            let slots = BTFLY_CAPACITY - active_before;
            let mut candidates: Vec<usize> = pool
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.status == "queued"
                        && !e.platform_solved
                        && (e.assigned_to.is_empty() || e.assigned_to == "btfly")
                })
                .map(|(i, _)| i)
                .collect();
            candidates.sort_by(|&a, &b| {
                let ea = &pool.entries[a];
                let eb = &pool.entries[b];
                eb.priority
                    .cmp(&ea.priority)
                    .then(ea.enqueued_ms.cmp(&eb.enqueued_ms))
                    .then(eb.score.unwrap_or(0).cmp(&ea.score.unwrap_or(0)))
                    .then(ea.task_id.cmp(&eb.task_id))
            });
            for &i in candidates.iter().take(slots) {
                let (id, value) = {
                    let e = &mut pool.entries[i];
                    e.status = "active".into();
                    e.started_ms = Some(now_ms);
                    e.finished_ms = None;
                    (e.task_id.clone(), entry_value(e))
                };
                selected.push(id);
                dispatched_tasks.push(value);
            }
            if !selected.is_empty() {
                changed = true;
                reason = format!(
                    "按困难高分优先与入池时间补齐 {} 题（BTFLy 容量 {}/{}）",
                    selected.len(),
                    active_before + selected.len(),
                    BTFLY_CAPACITY
                );
            } else if pool.entries.iter().any(|e| e.status == "human_working") {
                reason = "候选池仅有手工处理中的题目，不自动抢占".into();
            } else {
                reason = "候选池没有可派发的排队题目".into();
            }
        }
        normalize_pool(&mut pool, &base, now_ms);
        if changed {
            save_pool(&base, &mut pool, now_ms)?;
        }
        let entry = Self::active_entry(&pool).map(entry_value);
        let active = pool.active_task.clone();
        let dispatched = !selected.is_empty();
        Ok(json!({
            "ok": true,
            "contest": c,
            "updated_ms": pool.updated_ms,
            "capacity": BTFLY_CAPACITY,
            "active": active,
            "active_task": active,
            "active_tasks": pool.active_tasks,
            "active_entry": entry,
            "dispatched": dispatched,
            "selected": selected,
            "dispatched_tasks": dispatched_tasks,
            "entry": entry,
            "reason": reason,
            "sync": stats.value()
        }))
    }

    /// `collab-plan [contest]`（新入口，暂未在 commands/desktop 接线，主控后续接入）：
    /// 三阶段分层调度规划（确定性、只读+候选池同步，不派发、不提交）。
    /// 返回字段：`ok` / `contest` / `updated_ms` / `phase`(easy|medium|hard) / `stage`(1..3) /
    /// `stage_label` / `swarm_tasks`（每题 task_id/title/category/difficulty/difficulty_label/
    /// score/priority/paired_with_btfly/need_principles/principles_count/principles/
    /// principles_text，3–5 条、≤1200 字）/ `btfly_active` / `btfly_next` /
    /// `paired_with_btfly` / `candidate_queue` / `human_tasks` / `idle` / `reason` /
    /// `unreadable` / `sync`。
    pub fn collab_plan(&self, c: &str) -> Result<Value> {
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let now_ms = now();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        if dirty {
            save_pool(&base, &mut pool, now_ms)?;
        }
        let (views, unreadable) = self.collect_task_views(c, &base)?;
        let all_scores: Vec<u64> = views.iter().filter_map(|v| v.score).collect();
        let tasks: Vec<PlanTask> = views
            .iter()
            .map(|v| {
                let entry = pool.entries.iter().find(|e| e.task_id == v.id);
                let difficulty = match entry {
                    Some(e) => e.difficulty.clone(),
                    None => {
                        classify_difficulty(
                            v.difficulty_hint.as_deref(),
                            v.score,
                            &all_scores,
                            v.solves,
                            &v.category,
                            &v.title,
                            "",
                        )
                        .0
                    }
                };
                let priority = entry.map(|e| e.priority).unwrap_or_else(|| {
                    v.priority_hint
                        .unwrap_or_else(|| compute_priority(&difficulty, v.score))
                });
                let solved = v.solved_label.is_some()
                    || v.solved_by_me
                    || entry.is_some_and(|e| e.status == "solved");
                let human = entry.is_some_and(|e| e.status == "human_working");
                let failed = !solved && v.unsolved;
                PlanTask {
                    task_id: v.id.clone(),
                    title: v.title.clone(),
                    category: v.category.clone(),
                    difficulty,
                    score: v.score,
                    priority,
                    solves: v.solves,
                    solved,
                    failed,
                    human,
                }
            })
            .collect();
        let kb = resolve_knowledge_root();
        let principles_for = |t: &PlanTask| -> Vec<PrincipleRef> {
            kb.as_ref()
                .map(|root| {
                    let query = format!(
                        "{} {} {}",
                        t.title,
                        t.category,
                        difficulty_label(&t.difficulty)
                    );
                    search_principles_at(root, &query, KNOWLEDGE_MAX_HITS)
                })
                .unwrap_or_default()
        };
        let mut out = plan_layered_schedule(&tasks, &pool, &principles_for);
        out["ok"] = json!(true);
        out["contest"] = json!(c);
        out["updated_ms"] = json!(pool.updated_ms);
        out["unreadable"] = json!(unreadable);
        out["sync"] = stats.value();
        Ok(out)
    }

    /// （4）`collab-human [contest, task_id, action]`：action=take 置 human_working（若 BTFLy
    /// 同题 active 则记录 was_active/collab_active 保留同题标记）；release 回 queued。
    pub fn collab_human(&self, c: &str, t: &str, action: &str) -> Result<Value> {
        require(valid_id(t), "题号无效")?;
        require(
            matches!(action, "take" | "release"),
            "action 只能是 take 或 release",
        )?;
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let now_ms = now();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        let mut changed = dirty;
        let idx = match pool.entries.iter().position(|e| e.task_id == t) {
            Some(i) => i,
            None => {
                if action == "release" {
                    return Err("未找到候选题目".into());
                }
                let i = self.ensure_pool_entry(c, &base, &mut pool, t, "manual", now_ms)?;
                changed = true;
                i
            }
        };
        let status = pool.entries[idx].status.clone();
        let was_active;
        let message;
        if action == "take" {
            if matches!(status.as_str(), "solved" | "removed") {
                return Err("该题已解出或已移出候选池，无法接手".into());
            }
            if status == "submitting" {
                return Err("该题正在提交仲裁，请等待结果后再接手".into());
            }
            if status == "human_working" {
                was_active = pool.entries[idx].was_active || pool.entries[idx].collab_active;
                message = "该题已处于人工处理中".to_string();
            } else {
                was_active = pool.active_tasks.iter().any(|id| id == t)
                    || pool.active_task.as_deref() == Some(t)
                    || status == "active";
                {
                    let e = &mut pool.entries[idx];
                    e.status = "human_working".into();
                    e.assigned_to = "human".into();
                    e.was_active = was_active;
                    e.collab_active = was_active;
                }
                changed = true;
                message = if was_active {
                    "已标记人工处理中；BTFLy 当前同题继续协同，谁先解出谁走首解仲裁".into()
                } else {
                    "已标记人工处理中，暂停自动派发给 BTFLy".into()
                };
            }
        } else {
            match status.as_str() {
                "solved" | "removed" => {
                    return Err("该题已解出或已移出候选池，无需交回".into());
                }
                "submitting" => {
                    return Err("该题正在提交仲裁，请等待结果后再交回队列".into());
                }
                "queued" => {
                    was_active = false;
                    message = "该题已在自动队列中".to_string();
                }
                _ => {
                    was_active = pool.entries[idx].was_active || pool.entries[idx].collab_active;
                    {
                        let e = &mut pool.entries[idx];
                        e.status = "queued".into();
                        e.assigned_to.clear();
                        e.was_active = false;
                        e.collab_active = false;
                        e.started_ms = None;
                        e.finished_ms = None;
                    }
                    changed = true;
                    if pool.active_task.as_deref() == Some(t) {
                        pool.active_task = None;
                    }
                    pool.active_tasks.retain(|id| id != t);
                    message = "已交回自动队列，保留尝试次数与入池时间".into();
                }
            }
        }
        normalize_pool(&mut pool, &base, now_ms);
        if changed {
            save_pool(&base, &mut pool, now_ms)?;
        }
        let entry = pool
            .entries
            .iter()
            .find(|e| e.task_id == t)
            .map(entry_value)
            .unwrap_or(Value::Null);
        let mut out = pool_value(c, &pool, Some(&stats));
        out["action"] = json!(action);
        out["was_active"] = json!(was_active);
        out["entry"] = entry;
        out["message"] = json!(message);
        Ok(out)
    }

    /// `collab-assign [contest, task_id, who]`：屏幕墙指定解题方。
    /// who = ""/auto | swarm | btfly | human | paused（也接受中文别名）。
    /// 只调整候选池分配与队列，不直接提交 flag，不修改档案与历史。
    pub fn collab_assign(&self, c: &str, t: &str, who: &str) -> Result<Value> {
        require(valid_id(t), "题号无效")?;
        let raw = who.trim();
        let who_norm = match raw.to_ascii_lowercase().as_str() {
            "" | "auto" | "自动" => "",
            "swarm" | "蜂群" => "swarm",
            "btfly" | "btf" => "btfly",
            "human" | "manual" | "人工" => "human",
            "paused" | "pause" | "暂停" | "pause_all" => "paused",
            _ => return Err("解题方无效（仅支持 auto/swarm/btfly/human/paused）".into()),
        };
        let base = self.collab_base(c)?;
        let _guard = pool_lock();
        let now_ms = now();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        let mut changed = dirty;
        let idx = match pool.entries.iter().position(|e| e.task_id == t) {
            Some(i) => i,
            None => {
                if who_norm.is_empty() {
                    return Err("未找到候选题目".into());
                }
                let i = self.ensure_pool_entry(c, &base, &mut pool, t, "manual", now_ms)?;
                changed = true;
                i
            }
        };
        let status = pool.entries[idx].status.clone();
        if status == "solved" || pool.entries[idx].platform_solved {
            return Err("该题已解出，无需设置解题方".into());
        }
        if status == "submitting" {
            return Err("该题正在提交仲裁，请等待结果后再设置".into());
        }
        let was_active = status == "active";
        let message;
        match who_norm {
            "" => {
                {
                    let e = &mut pool.entries[idx];
                    e.assigned_to.clear();
                    if !was_active {
                        e.status = "queued".into();
                        e.attempts = 0;
                        e.priority = compute_priority(&e.difficulty, e.score);
                        e.was_active = false;
                        e.collab_active = false;
                        e.started_ms = None;
                        e.finished_ms = None;
                    }
                }
                message = "已恢复自动调度".to_string();
            }
            "swarm" => {
                {
                    let e = &mut pool.entries[idx];
                    e.assigned_to = "swarm".into();
                    if !was_active {
                        e.status = "queued".into();
                        e.was_active = false;
                        e.collab_active = false;
                        e.finished_ms = None;
                        e.priority = -1;
                    }
                }
                message = "已指定由蜂群主攻（一次只解一道，按蜂群队列顺序）".to_string();
            }
            "btfly" => {
                {
                    let e = &mut pool.entries[idx];
                    e.assigned_to = "btfly".into();
                    if !was_active {
                        e.status = "queued".into();
                        e.attempts = 0;
                        e.enqueued_ms = now_ms;
                        e.finished_ms = None;
                        e.was_active = false;
                        e.collab_active = false;
                        e.source = "manual".into();
                        e.priority = 3_000_000 + e.score.unwrap_or(0).min(900_000) as i64;
                    }
                }
                message = "已指定由 BTFLy 解题（容量 1，按候选池优先级排队）".to_string();
            }
            "human" => {
                {
                    let e = &mut pool.entries[idx];
                    e.assigned_to = "human".into();
                    if !was_active {
                        e.status = "human_working".into();
                        e.was_active = false;
                        e.collab_active = false;
                        e.started_ms = None;
                        e.finished_ms = None;
                    }
                }
                message = if was_active {
                    "已标记人工处理中；BTFLy 当前同题继续协同，谁先解出谁走首解仲裁".to_string()
                } else {
                    "已标记人工处理中，暂停自动派发给 BTFLy".to_string()
                };
            }
            "paused" => {
                {
                    let e = &mut pool.entries[idx];
                    e.assigned_to = "paused".into();
                    if !was_active {
                        e.status = "returned".into();
                        e.was_active = false;
                        e.collab_active = false;
                        e.finished_ms = Some(now_ms);
                    }
                }
                message = "已暂停该题的自动调度".to_string();
            }
            _ => return Err("解题方无效".into()),
        }
        changed = true;
        normalize_pool(&mut pool, &base, now_ms);
        if changed {
            save_pool(&base, &mut pool, now_ms)?;
        }
        let entry = pool.entries.iter().find(|e| e.task_id == t).map(entry_value).unwrap_or(Value::Null);
        let mut out = pool_value(c, &pool, Some(&stats));
        out["entry"] = entry;
        out["assigned_to"] = json!(who_norm);
        out["message"] = json!(message);
        Ok(out)
    }
}

fn normalize_claim_source(source: &str) -> Result<String> {
    let s = source.trim();
    if s.is_empty() || s == "-" {
        return Ok("manual".into());
    }
    match s.to_lowercase().as_str() {
        "swarm" | "蜂群" => Ok("swarm".into()),
        "btfly" | "btf" => Ok("btfly".into()),
        "human" | "manual" | "人工" | "user" => Ok("human".into()),
        "platform" | "sync" => Ok("platform".into()),
        _ => {
            require(
                s.len() <= 32
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "来源参数无效（仅支持 swarm/btfly/human/manual）",
            )?;
            Ok(s.to_string())
        }
    }
}

fn claim_op_key(c: &str, t: &str, flag_hash: &str, seq: u32) -> String {
    format!(
        "cb-{}",
        &digest(format!("collab-claim|{c}|{t}|{flag_hash}|{seq}").as_bytes())[..20]
    )
}

/// 单题首解仲裁的准入判定（纯函数，可离线测试）：第一份到达的 claim 取得提交权；
/// 已解/已移出直接拒绝；相同 flag 去重；正在提交时同 flag 等待、不同 flag 排队。
#[derive(Clone, Debug, PartialEq, Eq)]
enum ClaimAdmission {
    Submit,
    Dedup { result: String },
    SameFlagSubmitting,
    AlreadySolved,
    BusySubmitting,
}

fn claim_admission(entry: &PoolEntry, flag_sha256: &str) -> ClaimAdmission {
    if matches!(entry.status.as_str(), "solved" | "removed") {
        return ClaimAdmission::AlreadySolved;
    }
    if let Some(prev) = entry.tried_flags.iter().find(|f| f.sha256 == flag_sha256) {
        return ClaimAdmission::Dedup {
            result: prev.result.clone(),
        };
    }
    if entry.status == "submitting" {
        if entry.pending_flag_sha256.as_deref() == Some(flag_sha256) {
            return ClaimAdmission::SameFlagSubmitting;
        }
        return ClaimAdmission::BusySubmitting;
    }
    ClaimAdmission::Submit
}

/// 提交结果落到候选池条目的确定性状态机（纯函数）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct ClaimEffect {
    solved: bool,
    returned: bool,
    /// 解出后需要停止的一端：`swarm` 与 `btfly` 同时停止该题。
    stop_targets: Vec<&'static str>,
}

fn apply_claim_result(
    entry: &mut PoolEntry,
    flag_sha256: &str,
    result: &str,
    now_ms: u64,
    resume_status: &str,
    max_attempts: u32,
) -> ClaimEffect {
    if !entry.tried_flags.iter().any(|f| f.sha256 == flag_sha256) {
        entry.tried_flags.push(TriedFlag {
            sha256: flag_sha256.to_string(),
            result: result.to_string(),
            at_ms: now_ms,
        });
    }
    entry.last_flag_result = Some(result.to_string());
    entry.submitting_ms = None;
    entry.pending_flag_sha256 = None;
    entry.resume_status = None;
    if matches!(result, "correct" | "already_solved") {
        entry.status = "solved".into();
        entry.finished_ms = Some(now_ms);
        entry.platform_solved = result == "already_solved" || entry.platform_solved;
        entry.collab_active = false;
        entry.was_active = false;
        return ClaimEffect {
            solved: true,
            returned: false,
            stop_targets: vec!["swarm", "btfly"],
        };
    }
    if result == "incorrect" {
        entry.attempts = entry.attempts.saturating_add(1);
    }
    let status = if result == "incorrect" && entry.attempts >= max_attempts {
        "returned".to_string()
    } else if resume_status == "submitting" {
        "queued".to_string()
    } else {
        resume_status.to_string()
    };
    entry.status = status.clone();
    if status == "returned" {
        entry.finished_ms = Some(now_ms);
        entry.collab_active = false;
        entry.was_active = false;
    }
    ClaimEffect {
        solved: false,
        returned: status == "returned",
        stop_targets: vec![],
    }
}

struct ClaimLock {
    path: PathBuf,
}

impl Drop for ClaimLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_claim_lock(base: &Path, task: &str) -> Result<ClaimLock> {
    let dir = base.join(COLLAB_DIR).join("locks");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("claim-{task}.lock"));
    for attempt in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                use std::io::Write as _;
                let _ = writeln!(f, "{} {}", std::process::id(), now());
                return Ok(ClaimLock { path });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|d| d.as_millis() as u64 > CLAIM_STALE_MS);
                if stale && attempt == 0 {
                    let _ = fs::remove_file(&path);
                    continue;
                }
                return Err("该题已有提交正在进行（首解仲裁锁），请等待结果后重试".into());
            }
            Err(e) => return Err(format!("无法建立首解仲裁锁：{e}").into()),
        }
    }
    Err("该题已有提交正在进行（首解仲裁锁），请等待结果后重试".into())
}

fn outcome_enum(result: &str) -> Outcome {
    match result {
        "correct" => Outcome::Correct,
        "already_solved" => Outcome::AlreadySolved,
        "incorrect" => Outcome::Incorrect,
        _ => Outcome::Unknown,
    }
}

#[allow(clippy::too_many_arguments)]
fn claim_value(
    c: &str,
    pool: &PoolFile,
    task_id: &str,
    result: &str,
    submitted: bool,
    deduplicated: bool,
    message: &str,
    receipt: Option<Value>,
    handoff_cancelled: bool,
) -> Value {
    let entry = pool
        .entries
        .iter()
        .find(|e| e.task_id == task_id)
        .map(entry_value)
        .unwrap_or(Value::Null);
    json!({
        "ok": true,
        "contest": c,
        "task_id": task_id,
        "result": result,
        "submitted": submitted,
        "deduplicated": deduplicated,
        "result_unknown": result == "unknown",
        "message": message,
        "receipt": receipt,
        "handoff_cancelled": handoff_cancelled,
        "entry": entry,
        "active_task": pool.active_task,
        "updated_ms": pool.updated_ms
    })
}

impl Archive {
    fn record_claim_receipt(
        &self,
        c: &str,
        t: &str,
        stage: &str,
        outcome: Outcome,
        body: &Value,
    ) -> Result<Record> {
        let bytes = serde_json::to_vec_pretty(body)?;
        let key = format!(
            "cr-{}",
            &digest(format!("{stage}|{t}|{}|{}", now(), digest(&bytes)).as_bytes())[..20]
        );
        let (_p, b) = self.prepare_commit(c, t)?;
        let expected = b.records.len() as u64;
        self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Receipt,
                Some(Annotation::Receipt {
                    stage: stage.to_string(),
                    outcome,
                    origin: Some(ReceiptOrigin::PlatformApi),
                    official_ms: Some(now()),
                    handoff: None,
                }),
            ),
            Material::Inline(format!("协作提交回执-{stage}.json"), bytes),
            &key,
            expected,
        )
    }

    fn cancel_handoff_if_active(&self, c: &str, t: &str) -> bool {
        let Ok(p) = self.find(c, t) else {
            return false;
        };
        let Ok(b) = verified_bundle(&p, false) else {
            return false;
        };
        let rows = crate::handoff::states(&b);
        let Some(last) = rows.last() else {
            return false;
        };
        if !matches!(last.state.as_str(), "queued" | "dispatched" | "returned") {
            return false;
        }
        let key = format!(
            "hc-{}",
            &digest(format!("collab-solved|{c}|{t}|{}", last.id).as_bytes())[..20]
        );
        self.handoff_cancel(c, t, "collab-solved", &key, b.records.len() as u64)
            .is_ok()
    }

    /// （5）`collab-claim [contest, task_id, flag, source]`：首解仲裁单题锁 + 相同 flag 去重 +
    /// 经现有平台网关提交一次；正确移出候选池并留档回执，错误留池，网络/超时记结果未知。
    pub fn collab_claim(&self, c: &str, t: &str, flag: &str, source: &str) -> Result<Value> {
        require(valid_id(t), "题号无效")?;
        let source = normalize_claim_source(source)?;
        require(
            flag_ok(flag),
            "flag 格式不合法（不能为空、不能含空白或控制字符）",
        )?;
        let base = self.collab_base(c)?;
        let flag_hash = digest(flag.as_bytes());
        let guard = pool_lock();
        let mut pool = load_pool(&base, c)?;
        let now_ms = now();
        let _stats = self.sync_pool_locked(c, &base, &mut pool, now_ms)?;
        normalize_pool(&mut pool, &base, now_ms);
        let idx = match pool.entries.iter().position(|e| e.task_id == t) {
            Some(i) => i,
            None => self.ensure_pool_entry(c, &base, &mut pool, t, "manual", now_ms)?,
        };
        let status = pool.entries[idx].status.clone();
        match claim_admission(&pool.entries[idx], &flag_hash) {
            ClaimAdmission::AlreadySolved => {
                save_pool(&base, &mut pool, now_ms)?;
                return Ok(claim_value(
                    c,
                    &pool,
                    t,
                    "already_solved",
                    false,
                    true,
                    "该题已解出或已移出候选池，无需再次提交",
                    None,
                    false,
                ));
            }
            ClaimAdmission::Dedup { result } => {
                save_pool(&base, &mut pool, now_ms)?;
                let message = match result.as_str() {
                    "correct" => "相同 flag 已提交并通过，未重复提交",
                    "already_solved" => "相同 flag 已提交且平台显示此前已解出，未重复提交",
                    "incorrect" => "flag 不通过（相同 flag 已提交过，未重复提交，请更换 flag）",
                    "unknown" => "该 flag 提交结果未知，未重复提交；请等待平台状态核实",
                    _ => "相同 flag 已提交过，未重复提交",
                };
                return Ok(claim_value(
                    c, &pool, t, &result, false, true, message, None, false,
                ));
            }
            ClaimAdmission::SameFlagSubmitting => {
                save_pool(&base, &mut pool, now_ms)?;
                return Ok(claim_value(
                    c,
                    &pool,
                    t,
                    "submitting",
                    false,
                    true,
                    "相同 flag 正在提交中，未重复提交",
                    None,
                    false,
                ));
            }
            ClaimAdmission::BusySubmitting => {
                return Err("该题已有提交正在进行（首解仲裁锁），请等待结果后重试".into());
            }
            ClaimAdmission::Submit => {}
        }
        let claim_lock = acquire_claim_lock(&base, t)?;
        let resume_status = status;
        let seq = pool.entries[idx].claim_seq.saturating_add(1);
        {
            let e = &mut pool.entries[idx];
            e.status = "submitting".into();
            e.resume_status = Some(resume_status.clone());
            e.submitting_ms = Some(now_ms);
            e.pending_flag_sha256 = Some(flag_hash.clone());
            e.claim_seq = seq;
        }
        save_pool(&base, &mut pool, now_ms)?;
        drop(guard);
        let key = claim_op_key(c, t, &flag_hash, seq);
        let submit = self.submit_raw_flag(c, t, flag, &key);
        let _guard = pool_lock();
        let mut pool = load_pool(&base, c)?;
        let Some(idx) = pool.entries.iter().position(|e| e.task_id == t) else {
            drop(claim_lock);
            return Err("候选池在提交期间发生变化，请重新查看".into());
        };
        match submit {
            Ok(val) => {
                let result = val["outcome"].as_str().unwrap_or("unknown").to_string();
                let platform_status = val["platform_status"].as_str().unwrap_or("").to_string();
                let platform_message = val["platform_message"].as_str().unwrap_or("").to_string();
                let outcome = outcome_enum(&result);
                let stage = format!("collab-{seq:02}");
                let body = json!({
                    "schema": "ccb-collab-claim-receipt/1",
                    "contest": c,
                    "task": t,
                    "source": source,
                    "outcome": result,
                    "result_unknown": result == "unknown",
                    "platform_status": platform_status,
                    "platform_message": platform_message,
                    "error": val["error"]
                });
                let receipt = match self.record_claim_receipt(c, t, &stage, outcome, &body) {
                    Ok(rec) => rec,
                    Err(e) => {
                        {
                            let e2 = &mut pool.entries[idx];
                            let resume = resume_status.clone();
                            e2.status = if resume == "submitting" {
                                "queued".into()
                            } else {
                                resume
                            };
                            e2.submitting_ms = None;
                            e2.pending_flag_sha256 = None;
                            e2.resume_status = None;
                        }
                        let _ = save_pool(&base, &mut pool, now());
                        drop(claim_lock);
                        return Err(format!("平台回执归档失败：{e}").into());
                    }
                };
                let receipt_summary = json!({
                    "revision": receipt.revision,
                    "sha256": receipt.sha256,
                    "size": receipt.size,
                    "filename": receipt.filename,
                    "saved_ms": receipt.saved_ms,
                    "stage": stage,
                    "outcome": outcome,
                    "origin": "platform-api",
                    "platform_status": platform_status,
                    "platform_message": platform_message
                });
                let effect = apply_claim_result(
                    &mut pool.entries[idx],
                    &flag_hash,
                    &result,
                    now(),
                    &resume_status,
                    MAX_BTFLY_ATTEMPTS,
                );
                if (effect.solved || effect.returned) && pool.active_task.as_deref() == Some(t) {
                    pool.active_task = None;
                }
                let handoff_cancelled = if effect.stop_targets.contains(&"btfly") {
                    self.cancel_handoff_if_active(c, t)
                } else {
                    false
                };
                normalize_pool(&mut pool, &base, now());
                save_pool(&base, &mut pool, now())?;
                let suffix = if platform_message.trim().is_empty() {
                    String::new()
                } else {
                    format!("（平台返回：{platform_message}）")
                };
                let message = match result.as_str() {
                    "correct" => format!("通过，已移出候选池{suffix}"),
                    "already_solved" => format!("通过（平台显示此前已解出），已移出候选池{suffix}"),
                    "incorrect" => {
                        if platform_message.trim().is_empty() {
                            "flag 不通过".to_string()
                        } else {
                            format!("flag 不通过：{platform_message}")
                        }
                    }
                    _ => "提交结果未知，未按 flag 错误处理，也不会重复提交；请等待平台状态核实"
                        .to_string(),
                };
                let out = claim_value(
                    c,
                    &pool,
                    t,
                    &result,
                    true,
                    false,
                    &message,
                    Some(receipt_summary),
                    handoff_cancelled,
                );
                drop(claim_lock);
                Ok(out)
            }
            Err(e) => {
                {
                    let entry = &mut pool.entries[idx];
                    let resume = entry.resume_status.take().unwrap_or(resume_status);
                    entry.status = if resume == "submitting" {
                        "queued".into()
                    } else {
                        resume
                    };
                    entry.submitting_ms = None;
                    entry.pending_flag_sha256 = None;
                }
                normalize_pool(&mut pool, &base, now());
                let _ = save_pool(&base, &mut pool, now());
                drop(claim_lock);
                Err(format!("提交失败：{e}").into())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 提示词、原理参考与解题包
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct AttachmentInfo {
    filename: String,
    size: u64,
    sha256: String,
    revision: u64,
    path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct PrincipleRef {
    node_id: String,
    title: String,
    summary: String,
}

fn query_terms(q: &str) -> Vec<String> {
    let lower = q.to_lowercase();
    let mut set = BTreeSet::new();
    for w in lower.split(|c: char| !c.is_alphanumeric()) {
        if w.len() >= 3 && w.chars().any(|c| c.is_ascii_alphabetic()) {
            set.insert(w.to_string());
        }
    }
    let chars: Vec<char> = lower.chars().filter(|c| !c.is_whitespace()).collect();
    for win in chars.windows(2) {
        let s: String = win.iter().collect();
        if !s.is_ascii() && s.chars().all(char::is_alphanumeric) {
            set.insert(s);
        }
    }
    set.into_iter().take(64).collect()
}

fn search_principles_at(root: &Path, query: &str, limit: usize) -> Vec<PrincipleRef> {
    let path = root.join("principles").join("CORE-NODES.jsonl");
    let Ok(file) = fs::File::open(&path) else {
        return vec![];
    };
    let terms = query_terms(query);
    if terms.is_empty() || limit == 0 {
        return vec![];
    }
    let reader = BufReader::new(file);
    let mut scored: Vec<(i64, PrincipleRef)> = vec![];
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        if line.len() > KNOWLEDGE_LINE_MAX || line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let node_id = v["node_id"].as_str().unwrap_or("").to_string();
        let title = v["title"].as_str().unwrap_or("").to_string();
        if node_id.is_empty() || title.is_empty() {
            continue;
        }
        let family = v["family"].as_str().unwrap_or("").to_lowercase();
        let scope = v["scope"].as_str().unwrap_or("");
        let explanation = v["explanation"].as_str().unwrap_or("");
        let conditions = v["conditions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("；")
            })
            .unwrap_or_default();
        let title_low = title.to_lowercase();
        let body_low = format!("{scope} {explanation} {conditions}").to_lowercase();
        let mut score = 0i64;
        for t in &terms {
            if title_low.contains(t.as_str()) {
                score += 5;
            } else if family.contains(t.as_str()) {
                score += 3;
            } else if body_low.contains(t.as_str()) {
                score += 1;
            }
        }
        if score <= 0 {
            continue;
        }
        let mut summary = if !scope.trim().is_empty() {
            scope.trim().to_string()
        } else {
            explanation.trim().to_string()
        };
        if !conditions.trim().is_empty() {
            if !summary.is_empty() {
                summary.push('；');
            }
            summary.push_str(conditions.trim());
        }
        scored.push((
            score,
            PrincipleRef {
                node_id,
                title: truncate_chars(&title, 80),
                summary: truncate_chars(&summary, 220),
            },
        ));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.node_id.cmp(&b.1.node_id)));
    scored.into_iter().take(limit).map(|(_, p)| p).collect()
}

fn resolve_knowledge_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = ccb_domain::layout::Layout::resolve(&exe);
    for base in [layout.install_root(), layout.data_root()] {
        for rel in [
            "04-Setup/knowledge/ctf/main-原理版",
            "03-Knowledge/CTF/main",
        ] {
            let candidate = base.join(rel);
            if candidate
                .join("principles")
                .join("CORE-NODES.jsonl")
                .is_file()
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn load_attachments(b: &Bundle, p: &Path) -> Vec<AttachmentInfo> {
    let mut out = vec![];
    for r in &b.records {
        if r.source != Source::Attachment || b.withdrawn(r.revision) {
            continue;
        }
        out.push(AttachmentInfo {
            filename: r.filename.clone(),
            size: r.size,
            sha256: r.sha256.clone(),
            revision: r.revision,
            path: p.join(r.path()),
        });
    }
    out
}

fn extract_description(b: &Bundle, _p: &Path, attachments: &[AttachmentInfo]) -> String {
    let is_statement = |name: &str| {
        let low = name.to_lowercase();
        ["题面", "题目", "statement", "description", "readme"]
            .iter()
            .any(|k| low.contains(k))
    };
    let mut ordered: Vec<&AttachmentInfo> = attachments
        .iter()
        .filter(|a| is_statement(&a.filename))
        .collect();
    ordered.extend(attachments.iter().filter(|a| !is_statement(&a.filename)));
    for a in ordered {
        if a.size > 64 * 1024 {
            continue;
        }
        let ext = Path::new(&a.filename)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let text_like = is_statement(&a.filename)
            || matches!(
                ext.as_str(),
                "txt"
                    | "md"
                    | "markdown"
                    | "json"
                    | "py"
                    | "sh"
                    | "c"
                    | "cpp"
                    | "js"
                    | "html"
                    | "htm"
            );
        if !text_like {
            continue;
        }
        if let Ok(bytes) = fs::read(&a.path)
            && let Ok(text) = String::from_utf8(bytes)
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return truncate_chars(trimmed, 4000);
            }
        }
    }
    format!(
        "{}（分类：{}）。详细题面请以题目附件与平台题目页面为准。",
        b.task.title, b.task.category
    )
}

#[allow(clippy::too_many_arguments)]
fn render_prompt(
    contest: &str,
    contest_name: &str,
    task_id: &str,
    title: &str,
    category: &str,
    difficulty: &str,
    score: Option<u64>,
    description: &str,
    attachments: &[AttachmentInfo],
    principles: &[PrincipleRef],
    archive_dir: &str,
    version: u64,
) -> String {
    let archive_with_slash = if archive_dir.ends_with('\\') || archive_dir.ends_with('/') {
        archive_dir.to_string()
    } else {
        format!("{archive_dir}\\")
    };
    let score_text = score.map_or_else(|| "未知".to_string(), |n| n.to_string());
    let mut out = String::new();
    out.push_str("# 写入边界（必读，最高优先级）\n\n");
    out.push_str("只允许写入两个位置：\n");
    out.push_str("1. 本题解题包的工作目录（解压后的本题文件夹）；\n");
    out.push_str(&format!(
        "2. 中枢指定留档目录：`{archive_with_slash}`（已自动创建）。\n"
    ));
    out.push_str("除以上两个位置外，禁止修改、删除、新建任何文件夹或文件——包括中枢程序、其他题目、其他队伍/选手资料、平台与凭据、系统设置。\n");
    out.push_str("禁止修改比赛平台、禁止超出赛题范围攻击、禁止窥探其他题目/其他队伍、禁止持久化/自启动/批量扫描。\n\n");
    out.push_str(&format!("# 解题任务（{contest_name} · {task_id}）\n\n"));
    out.push_str(&format!("- 赛事：{contest_name}（编号 `{contest}`）\n"));
    out.push_str(&format!("- 题号：`{task_id}`\n"));
    out.push_str(&format!("- 题名：{title}\n"));
    out.push_str(&format!("- 分类：{category}\n"));
    out.push_str(&format!("- 分值：{score_text}\n"));
    out.push_str(&format!(
        "- 难度：{}（{}）\n",
        difficulty_label(difficulty),
        difficulty
    ));
    out.push_str(&format!("- 提示词版本：v{version}\n\n"));
    out.push_str("## 题面描述\n\n");
    out.push_str(description.trim());
    out.push_str("\n\n## 附件（仅文件名与所在目录）\n\n");
    if attachments.is_empty() {
        out.push_str("- 无附件；题面以本题描述与平台页面为准。\n");
    } else {
        for a in attachments {
            out.push_str(&format!(
                "- `{}`（目录：解题包 `题目/附件/`；原档目录：`01-题面与附件`；{} 字节）\n",
                a.filename, a.size
            ));
        }
    }
    out.push_str("\n## 原理参考（可选，只读，按题面重新验证）\n\n");
    if principles.is_empty() {
        out.push_str("（本机未取到相关原理参考，可忽略；不影响解题。）\n");
    } else {
        for p in principles {
            out.push_str(&format!("- [{}] {}：{}\n", p.node_id, p.title, p.summary));
        }
        out.push_str("来源：Des-CTF知识库 main-原理版（MIT，仅原理层只读参考）。\n");
    }
    out.push_str("\n## flag 形态提示\n\n");
    out.push_str("flag 形态以题面与附件为准（例如 `flag{...}`、`ctf{...}` 或平台指定格式）；若题面未写明，请从题目材料中确认。只解出 flag 并回传，不要自己去平台提交，不要登录或修改比赛平台。\n\n");
    out.push_str("## 你的任务与留档要求\n\n");
    out.push_str("1. 只解出本题 flag 并回传，不要自己去平台提交。\n");
    out.push_str(&format!(
        "2. 完成后把以下材料保存到中枢指定留档目录 `{archive_with_slash}`：\n"
    ));
    out.push_str("   - `flag.txt`：最终 flag；\n");
    out.push_str("   - `writeup.md`：writeup / 解题步骤说明；\n");
    out.push_str("   - `scripts/`：解题脚本；\n");
    out.push_str("   - `evidence/`：关键截图或运行输出；\n");
    out.push_str("   - `README.md`：使用说明与材料清单。\n");
    out.push_str("3. 如果你在外部机器/外部 Agent 上解题：本包已带 `回传留档/` 文件夹。请把上述材料放入 `回传留档/` 后再整体打包回传，由中枢放回指定留档目录。\n");
    out.push_str("   回传清单：`回传留档/flag.txt`、`回传留档/writeup.md`、`回传留档/scripts/`、`回传留档/evidence/`、`回传留档/README.md`（使用说明）。\n");
    out.push_str(
        "4. 只允许写入本题解题包工作目录与中枢指定留档目录；其他任何位置禁止修改、删除、新建。\n\n",
    );
    out.push_str("## 写入边界（再次强调）\n\n");
    out.push_str(&format!(
        "- 仅允许写入：① 本题解题包工作目录；② 中枢指定留档目录 `{archive_with_slash}`。\n"
    ));
    out.push_str(
        "- 其余一律禁止修改/删除/新建：中枢程序、其他题目、其他队伍资料、平台与凭据、系统设置。\n",
    );
    out.push_str("- 禁止修改比赛平台、禁止超出赛题范围攻击、禁止窥探其他题目与队伍、禁止持久化/自启动/批量扫描。\n");
    out.push_str("- 只解出 flag 并回传，不要自己去平台提交。\n");
    out
}

struct PromptBuild {
    value: Value,
    prompt: String,
    prompt_version: u64,
    prompt_sha256: String,
    package_name: String,
    archive_dir_str: String,
    contest_name: String,
    description: String,
    difficulty: String,
    score: Option<u64>,
    attachments: Vec<AttachmentInfo>,
    principles: Vec<PrincipleRef>,
}

impl Archive {
    fn build_prompt_inner(&self, c: &str, t: &str) -> Result<PromptBuild> {
        require(valid_id(c) && valid_id(t), "赛事或题号无效")?;
        let base = self.collab_base(c)?;
        let cname = contest_name(&base);
        let p = self.find(c, t)?;
        let b = verified_bundle(&p, false)?;
        let guard = pool_lock();
        let now_ms = now();
        let (mut pool, stats, dirty, _) = self.load_synced_pool(c, &base)?;
        let mut changed = dirty;
        let idx = match pool.entries.iter().position(|e| e.task_id == t) {
            Some(i) => i,
            None => {
                let i = self.ensure_pool_entry(c, &base, &mut pool, t, "manual", now_ms)?;
                changed = true;
                i
            }
        };
        let difficulty = pool.entries[idx].difficulty.clone();
        let score = pool.entries[idx].score;
        let attachments = load_attachments(&b, &p);
        let description = extract_description(&b, &p, &attachments);
        let query = format!("{} {} {}", b.task.title, b.task.category, description);
        let principles = resolve_knowledge_root()
            .map(|root| search_principles_at(&root, &query, KNOWLEDGE_MAX_HITS))
            .unwrap_or_default();
        let fingerprint_value = json!({
            "template": PROMPT_TEMPLATE_ID,
            "contest": c,
            "contest_name": cname,
            "task_id": t,
            "title": b.task.title,
            "category": b.task.category,
            "difficulty": difficulty,
            "score": score,
            "description": description,
            "attachments": attachments.iter().map(|a| json!({"filename": a.filename, "sha256": a.sha256, "size": a.size})).collect::<Vec<_>>(),
            "knowledge": principles.iter().map(|k| json!({"node_id": k.node_id, "title": k.title, "summary": k.summary})).collect::<Vec<_>>()
        });
        let fingerprint = digest(&serde_json::to_vec(&fingerprint_value)?);
        let old_version = pool.entries[idx].prompt_version;
        let same = pool.entries[idx].prompt_fingerprint.as_deref() == Some(fingerprint.as_str())
            && old_version > 0;
        let version = if same { old_version } else { old_version + 1 };
        let archive_dir = archive_dir_for(&base, t);
        fs::create_dir_all(&archive_dir)?;
        let archive_dir_str = plain_path(&archive_dir);
        let clean_name = package_file_name(&cname, t, &b.task.title);
        let prompt = render_prompt(
            c,
            &cname,
            t,
            &b.task.title,
            &b.task.category,
            &difficulty,
            score,
            &description,
            &attachments,
            &principles,
            &archive_dir_str,
            version,
        );
        let prompt_sha256 = digest(prompt.as_bytes());
        {
            let e = &mut pool.entries[idx];
            if e.prompt_version != version
                || e.prompt_sha256.as_deref() != Some(prompt_sha256.as_str())
                || e.prompt_fingerprint.as_deref() != Some(fingerprint.as_str())
                || e.archive_dir != archive_dir_str
            {
                e.prompt_version = version;
                e.prompt_sha256 = Some(prompt_sha256.clone());
                e.prompt_fingerprint = Some(fingerprint);
                e.archive_dir = archive_dir_str.clone();
                changed = true;
            }
        }
        if changed {
            save_pool(&base, &mut pool, now_ms)?;
        }
        let value = json!({
            "ok": true,
            "contest": c,
            "contest_name": cname,
            "task_id": t,
            "prompt": prompt,
            "prompt_version": version,
            "prompt_sha256": prompt_sha256,
            "archive_dir": archive_dir_str,
            "package_name": clean_name,
            "task": {
                "task_id": t,
                "title": b.task.title,
                "category": b.task.category,
                "difficulty": difficulty,
                "difficulty_label": difficulty_label(&difficulty),
                "score": score,
                "archive_dir": archive_dir_str,
                "attachments": attachments.iter().map(|a| json!({"filename": a.filename, "size": a.size})).collect::<Vec<_>>()
            },
            "knowledge_refs": principles.iter().map(|p| json!({"node_id": p.node_id, "title": p.title})).collect::<Vec<_>>(),
            "sync": stats.value()
        });
        drop(guard);
        Ok(PromptBuild {
            value,
            prompt,
            prompt_version: version,
            prompt_sha256,
            package_name: clean_name,
            archive_dir_str,
            contest_name: cname,
            description,
            difficulty,
            score,
            attachments,
            principles,
        })
    }

    /// （6）`collab-prompt [contest, task_id]`：生成带写入边界/留档路径/附件与原理参考的提示词，
    /// 材料或难度变化时自动递增提示词版本；无模型时使用内置模板。
    pub fn collab_prompt(&self, c: &str, t: &str) -> Result<Value> {
        Ok(self.build_prompt_inner(c, t)?.value)
    }
}

// ---------------------------------------------------------------------------
// 解题包（标准 ZIP store，无外部依赖）
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn put16(out: &mut Vec<u8>, n: u16) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn dos_datetime(ms: u64) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let dt = chrono::DateTime::from_timestamp_millis(ms.min(i64::MAX as u64) as i64)
        .unwrap_or_else(|| {
            chrono::DateTime::from_timestamp_millis(0).expect("epoch timestamp valid")
        });
    let year = dt.year().clamp(1980, 2107) as u16;
    let date = ((year - 1980) << 9) | ((dt.month() as u16) << 5) | dt.day() as u16;
    let time =
        ((dt.hour() as u16) << 11) | ((dt.minute() as u16) << 5) | ((dt.second() as u16) / 2);
    (time, date)
}

struct ZipEntry {
    name: String,
    data: Vec<u8>,
    dir: bool,
}

fn build_zip(entries: &[ZipEntry], ms: u64) -> Vec<u8> {
    let (dos_time, dos_date) = dos_datetime(ms);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let name_bytes = e.name.as_bytes();
        let crc = if e.dir { 0 } else { crc32(&e.data) };
        let size = e.data.len() as u32;
        let offset = out.len() as u32;
        put32(&mut out, 0x0403_4b50);
        put16(&mut out, 20);
        put16(&mut out, 0x0800);
        put16(&mut out, 0);
        put16(&mut out, dos_time);
        put16(&mut out, dos_date);
        put32(&mut out, crc);
        put32(&mut out, size);
        put32(&mut out, size);
        put16(&mut out, name_bytes.len() as u16);
        put16(&mut out, 0);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&e.data);

        put32(&mut central, 0x0201_4b50);
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, 0x0800);
        put16(&mut central, 0);
        put16(&mut central, dos_time);
        put16(&mut central, dos_date);
        put32(&mut central, crc);
        put32(&mut central, size);
        put32(&mut central, size);
        put16(&mut central, name_bytes.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, if e.dir { 0x10 } else { 0 });
        put32(&mut central, offset);
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    put32(&mut out, 0x0605_4b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, cd_size);
    put32(&mut out, cd_offset);
    put16(&mut out, 0);
    out
}

fn clean_filename_part(s: &str, max_chars: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let truncated = truncate_chars(trimmed, max_chars);
    let end = truncated.trim_end_matches([' ', '.', '…']).trim();
    if end.is_empty() {
        "未命名".into()
    } else {
        end.to_string()
    }
}

fn package_file_name(contest_name: &str, task_id: &str, title: &str) -> String {
    format!(
        "{}_{}_{}_解题包.zip",
        clean_filename_part(contest_name, 48),
        clean_filename_part(task_id, 48),
        clean_filename_part(title, 60)
    )
}

fn safe_attachment_name(name: &str) -> String {
    let base = name.split(['/', '\\']).next_back().unwrap_or("attachment");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let out = truncate_chars(trimmed, 120);
    if out.trim().is_empty() {
        "attachment".into()
    } else {
        out
    }
}

fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("package");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    for n in 2..=9999u32 {
        let name = if ext.is_empty() {
            format!("{stem}_{n}")
        } else {
            format!("{stem}_{n}.{ext}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}

fn default_downloads_dir() -> Option<PathBuf> {
    for var in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var_os(var) {
            let dir = PathBuf::from(home).join("Downloads");
            if dir.is_dir() {
                return Some(dir);
            }
        }
    }
    None
}

fn package_target_with_downloads(
    root: &Path,
    dest: &str,
    file_name: &str,
    downloads: Option<&Path>,
) -> Result<PathBuf> {
    let d = dest.trim();
    if d.is_empty() || d == "-" {
        let base = match downloads {
            Some(p) => p.to_path_buf(),
            None => root.join("exports"),
        };
        fs::create_dir_all(&base)?;
        return Ok(unique_path(&base.join(file_name)));
    }
    let given = PathBuf::from(d);
    let is_zip = given
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if is_zip {
        if let Some(parent) = given.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        return Ok(unique_path(&given));
    }
    fs::create_dir_all(&given)?;
    Ok(unique_path(&given.join(file_name)))
}

fn add_zip_dir(entries: &mut Vec<ZipEntry>, dirs: &mut Vec<String>, name: &str) {
    let normalized = if name.ends_with('/') {
        name.to_string()
    } else {
        format!("{name}/")
    };
    if !dirs.iter().any(|d| d == &normalized) {
        dirs.push(normalized.clone());
        entries.push(ZipEntry {
            name: normalized,
            data: vec![],
            dir: true,
        });
    }
}

fn add_zip_file(
    entries: &mut Vec<ZipEntry>,
    files: &mut Vec<Value>,
    path: &str,
    role: &str,
    data: Vec<u8>,
    large: bool,
) {
    let bytes = data.len() as u64;
    let sha = digest(&data);
    let mut row = json!({
        "path": path,
        "bytes": bytes,
        "sha256": sha,
        "role": role
    });
    if large {
        row["large"] = json!(true);
    }
    files.push(row);
    entries.push(ZipEntry {
        name: path.to_string(),
        data,
        dir: false,
    });
}

impl Archive {
    fn archive_task_bundle(&self, c: &str, t: &str) -> Result<(PathBuf, Bundle)> {
        let p = self.find(c, t)?;
        let b = verified_bundle(&p, false)?;
        Ok((p, b))
    }

    /// （7）`collab-package [contest, task_id, dest]`：生成 zip 解题包到 dest（空/"-" 用系统
    /// 下载目录，否则工作区 exports）。只含本题提示词、题面与附件、可选原理参考、回传留档说明与
    /// 包清单；不含令牌/API Key/其他题/其他队伍资料/中枢配置/生成脚本。
    pub fn collab_package(&self, c: &str, t: &str, dest: &str) -> Result<Value> {
        let built = self.build_prompt_inner(c, t)?;
        let (_p, b) = self.archive_task_bundle(c, t)?;
        let now_ms = now();
        let mut entries: Vec<ZipEntry> = vec![];
        let mut manifest_files: Vec<Value> = vec![];
        let mut manifest_dirs: Vec<String> = vec![];
        let mut skipped: Vec<Value> = vec![];

        add_zip_dir(&mut entries, &mut manifest_dirs, "题目");
        if !built.attachments.is_empty() {
            add_zip_dir(&mut entries, &mut manifest_dirs, "题目/附件");
        }
        if !built.principles.is_empty() {
            add_zip_dir(&mut entries, &mut manifest_dirs, "知识参考");
        }
        add_zip_dir(&mut entries, &mut manifest_dirs, "回传留档");

        add_zip_file(
            &mut entries,
            &mut manifest_files,
            PROMPT_FILENAME,
            "prompt",
            built.prompt.as_bytes().to_vec(),
            false,
        );

        let score_text = built
            .score
            .map_or_else(|| "未知".to_string(), |n| n.to_string());
        let mut statement = format!(
            "# {}\n\n- 赛事：{}\n- 题号：{}\n- 分类：{}\n- 分值：{}\n- 难度：{}\n\n## 题面描述\n\n{}\n\n## 附件\n\n",
            b.task.title,
            built.contest_name,
            t,
            b.task.category,
            score_text,
            difficulty_label(&built.difficulty),
            built.description.trim()
        );
        if built.attachments.is_empty() {
            statement.push_str("- 无附件\n");
        } else {
            for a in &built.attachments {
                statement.push_str(&format!("- {}（{} 字节）\n", a.filename, a.size));
            }
        }
        add_zip_file(
            &mut entries,
            &mut manifest_files,
            "题目/题面.md",
            "statement",
            statement.into_bytes(),
            false,
        );

        let mut used_names: BTreeMap<String, usize> = BTreeMap::new();
        let mut total_payload = built.prompt.len() as u64;
        for a in &built.attachments {
            if a.size > MAX_ATTACHMENT_BYTES
                || total_payload.saturating_add(a.size) > MAX_PACKAGE_TOTAL_BYTES
            {
                skipped.push(json!({
                    "filename": a.filename,
                    "bytes": a.size,
                    "reason": "附件过大，未复制进 zip；请从原档目录 01-题面与附件 查看"
                }));
                continue;
            }
            let bytes = fs::read(&a.path)
                .map_err(|e| format!("读取归档附件失败（{}）：{e}", a.filename))?;
            require(
                bytes.len() as u64 == a.size && digest(&bytes) == a.sha256,
                "归档附件与其摘要不一致",
            )?;
            let mut name = safe_attachment_name(&a.filename);
            let count = used_names.entry(name.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                let stem = Path::new(&name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("attachment")
                    .to_string();
                let ext = Path::new(&name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| format!(".{s}"))
                    .unwrap_or_default();
                name = format!("{stem}_r{}{ext}", a.revision);
            }
            total_payload = total_payload.saturating_add(a.size);
            let path = format!("题目/附件/{name}");
            add_zip_file(
                &mut entries,
                &mut manifest_files,
                &path,
                "attachment",
                bytes,
                a.size > LARGE_ATTACHMENT_BYTES,
            );
        }

        if !built.principles.is_empty() {
            let mut text = String::from(
                "# 原理参考（只读）\n\n本参考由本机 CTF 原理库按题检索，仅作思路参考，必须按题面重新验证。\n\n",
            );
            for p in &built.principles {
                text.push_str(&format!(
                    "- [{}] {}\n  摘要：{}\n",
                    p.node_id, p.title, p.summary
                ));
            }
            text.push_str("\n来源：Des-CTF知识库 main-原理版（MIT）；仅原理层只读引用，不含脚本或危险样例。\n");
            add_zip_file(
                &mut entries,
                &mut manifest_files,
                "知识参考/原理参考.md",
                "knowledge",
                text.into_bytes(),
                false,
            );
        }

        let return_note = format!(
            "回传留档说明\n\n如果你在外部机器/外部 Agent 上解题，请把以下材料放到本目录后再整体打包回传：\n- flag.txt：最终 flag\n- writeup.md：解题步骤与 writeup\n- scripts/：解题脚本\n- evidence/：关键截图或运行输出\n- README.md：使用说明与回传清单\n\n本机指定留档目录：{}\\\n只允许写入本题解题包工作目录与上述留档目录；其他任何位置禁止修改、删除、新建。\n只解出 flag 并回传，不要自己去平台提交。\n",
            built.archive_dir_str
        );
        add_zip_file(
            &mut entries,
            &mut manifest_files,
            "回传留档/说明.txt",
            "return_guide",
            return_note.into_bytes(),
            false,
        );

        let manifest = json!({
            "schema": "ccb-collab-package/1",
            "contest": c,
            "contest_name": built.contest_name,
            "task_id": t,
            "title": b.task.title,
            "category": b.task.category,
            "difficulty": built.difficulty,
            "score": built.score,
            "prompt_version": built.prompt_version,
            "prompt_sha256": built.prompt_sha256,
            "package_name": built.package_name,
            "generated_ms": now_ms,
            "note": "包清单.json 记录本包除自身外全部文件的 SHA-256 与字节数；不含平台令牌、API Key、其他题目、其他队伍资料或中枢配置。",
            "directories": manifest_dirs,
            "files": manifest_files,
            "skipped": skipped
        });
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        entries.push(ZipEntry {
            name: MANIFEST_FILENAME.to_string(),
            data: manifest_bytes,
            dir: false,
        });

        let zip_bytes = build_zip(&entries, now_ms);
        let zip_sha = digest(&zip_bytes);
        let target = package_target_with_downloads(
            &self.root,
            dest,
            &built.package_name,
            default_downloads_dir().as_deref(),
        )?;
        let parent = target.parent().ok_or("输出路径缺少父目录")?;
        fs::create_dir_all(parent)?;
        let fname = target
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("输出文件名无效")?;
        let tmp = parent.join(format!(
            ".{fname}.partial-{}-{}",
            std::process::id(),
            now_ms
        ));
        if let Err(e) = write_new(&tmp, &zip_bytes) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &target) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        let bytes_len = zip_bytes.len() as u64;
        Ok(json!({
            "ok": true,
            "path": plain_path(&target),
            "bytes": bytes_len,
            "sha256": zip_sha,
            "manifest": manifest,
            "prompt_version": built.prompt_version,
            "package_name": built.package_name,
            "archive_dir": built.archive_dir_str,
            "generated_ms": now_ms
        }))
    }
}

// ---------------------------------------------------------------------------
// 单元测试（全部使用临时目录与假 token，不连接真实外网平台）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use ccb_domain::{HandoffStatus, ToolClaim};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-collab-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn root(&self) -> PathBuf {
            self.0.join("工作区")
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("ccb-collab-"))
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn write_bytes(path: &Path, data: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn write_platform_cache(a: &Archive, c: &str) {
        let base = a.collab_base(c).unwrap();
        write_bytes(
            &base.join(COLLAB_DIR).join("platform_tasks.json"),
            &serde_json::to_vec_pretty(&json!({
                "challenges": [
                    {"id": "easy1", "name": "签到题", "value": 100, "solves": 30},
                    {"id": "mid1", "name": "中等题", "value": 300, "solves": 5},
                    {"id": "hard1", "name": "困难题", "value": 600, "solves": 0},
                    {"id": "hard2", "name": "困难高分", "value": 900, "difficulty": "hard", "solves": 0},
                    {"id": "hard_low", "name": "困难低分", "value": 100, "difficulty": "hard", "solves": 0}
                ]
            }))
            .unwrap(),
        );
    }

    fn setup(t: &Temp) -> Result<Archive> {
        let a = Archive::init(&t.root())?;
        a.contest("c", "2026-长城杯-模拟赛")?;
        Ok(a)
    }

    #[allow(clippy::too_many_arguments)]
    fn import_file(
        a: &Archive,
        t: &Temp,
        c: &str,
        task: &str,
        src: Source,
        name: &str,
        data: &[u8],
        key: &str,
    ) -> Result<Record> {
        let file = t.path().join(format!("in-{key}-{name}"));
        write_bytes(&file, data);
        let expected = a.verify(c, task)?.records.len() as u64;
        a.import(c, task, src, &file, key, expected)
    }

    fn annotate(
        a: &Archive,
        t: &Temp,
        c: &str,
        task: &str,
        note: Annotation,
        key: &str,
    ) -> Result<Record> {
        let file = t.path().join(format!("note-{key}.txt"));
        write_bytes(&file, key.as_bytes());
        let expected = a.verify(c, task)?.records.len() as u64;
        a.annotate(c, task, note, &file, key, expected)
    }

    #[test]
    fn collab_pool_sync_classifies_and_persists() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "easy1", "Web", "签到题")?;
        a.task("c", "mid1", "Misc", "中等题")?;
        a.task("c", "hard1", "Pwn", "困难题")?;
        a.task("c", "hard2", "Pwn", "困难高分")?;
        a.task("c", "hard_low", "Pwn", "困难低分")?;
        write_platform_cache(&a, "c");
        let pool = a.collab_pool("c")?;
        assert_eq!(pool["ok"], json!(true));
        assert_eq!(pool["contest"], json!("c"));
        assert!(pool["updated_ms"].as_u64().unwrap() > 0);
        let entries = pool["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3, "只有困难题开局入池: {entries:?}");
        let hard1 = entries
            .iter()
            .find(|e| e["task_id"] == json!("hard1"))
            .unwrap();
        assert_eq!(hard1["difficulty"], json!("hard"));
        assert_eq!(hard1["source"], json!("hard_start"));
        assert_eq!(hard1["status"], json!("queued"));
        assert_eq!(hard1["priority"], json!(3_000_600i64));
        assert!(
            hard1["archive_dir"]
                .as_str()
                .unwrap()
                .ends_with("人工解题\\hard1\\留档")
        );
        assert!(hard1.get("prompt_version").is_some());
        let sync = a.collab_sync("c")?;
        assert_eq!(sync["sync"]["added"], json!(0));
        let enq = hard1["enqueued_ms"].as_u64().unwrap();
        drop(a);
        let a = Archive::open(&t.root())?;
        let again = a.collab_pool("c")?;
        let entries = again["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        let hard1b = entries
            .iter()
            .find(|e| e["task_id"] == json!("hard1"))
            .unwrap();
        assert_eq!(hard1b["enqueued_ms"], json!(enq));
        assert_eq!(hard1b["priority"], json!(3_000_600i64));
        Ok(())
    }

    #[test]
    fn collab_difficulty_rules_are_stable_and_default_medium() -> Result<()> {
        let (d, s) = classify_difficulty(None, Some(100), &[100, 300, 600], None, "Web", "t", "");
        assert_eq!((d.as_str(), s), ("easy", "rule"));
        let (d, s) = classify_difficulty(None, Some(300), &[100, 300, 600], None, "Web", "t", "");
        assert_eq!((d.as_str(), s), ("medium", "rule"));
        let (d, s) = classify_difficulty(None, Some(600), &[100, 300, 600], None, "Web", "t", "");
        assert_eq!((d.as_str(), s), ("hard", "rule"));
        let (d, s) = classify_difficulty(Some("hard"), Some(10), &[10], None, "Web", "t", "");
        assert_eq!((d.as_str(), s), ("hard", "platform"));
        let (d, s) = classify_difficulty(None, None, &[], None, "Web", "未知题", "");
        assert_eq!((d.as_str(), s), ("medium", "default"));
        let (d, s) = classify_difficulty(None, None, &[], Some(20), "Web", "t", "");
        assert_eq!((d.as_str(), s), ("easy", "rule"));
        let (d, s) = classify_difficulty(None, Some(600), &[], None, "Pwn", "t", "");
        assert_eq!((d.as_str(), s), ("hard", "rule"));

        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "m1", "Misc", "中等题")?;
        a.task("c", "h1", "Pwn", "困难题")?;
        let base = a.collab_base("c")?;
        write_bytes(
            &base.join(COLLAB_DIR).join("platform_tasks.json"),
            br#"{"challenges":[{"id":"m1","value":100},{"id":"h1","value":600}]}"#,
        );
        let p1 = a.collab_pool("c")?;
        let entries = p1["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["task_id"], json!("h1"));
        assert_eq!(entries[0]["difficulty"], json!("hard"));
        write_bytes(
            &base.join(COLLAB_DIR).join("platform_tasks.json"),
            br#"{"challenges":[{"id":"h1","value":100,"difficulty":"easy"}]}"#,
        );
        let p2 = a.collab_pool("c")?;
        let e2 = p2["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h1"))
            .unwrap();
        assert_eq!(e2["difficulty"], json!("hard"));
        Ok(())
    }

    #[test]
    fn collab_sync_swarm_unsolved_and_solved_removal() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "hard1", "Pwn", "困难题")?;
        a.task("c", "web1", "Web", "简单题")?;
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            br#"{"challenges":[{"id":"hard1","value":600},{"id":"web1","value":100}]}"#,
        );
        let p = a.collab_pool("c")?;
        assert_eq!(p["entries"].as_array().unwrap().len(), 1);
        annotate(
            &a,
            &t,
            "c",
            "web1",
            Annotation::ToolReport {
                origin: Source::Swarm,
                run: "r1".into(),
                stage: "s1".into(),
                claim: ToolClaim::Unresolved,
            },
            "tr1",
        )?;
        let s1 = a.collab_sync("c")?;
        let web = s1["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("web1"))
            .unwrap();
        assert_eq!(web["source"], json!("swarm_unsolved"));
        assert_eq!(web["status"], json!("queued"));
        let s2 = a.collab_sync("c")?;
        assert_eq!(
            s2["entries"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["task_id"] == json!("web1"))
                .count(),
            1
        );
        let sch = a.collab_schedule("c")?;
        assert_eq!(sch["dispatched"], json!(true));
        assert_eq!(sch["active"], json!("hard1"));
        assert_eq!(sch["active_tasks"], json!(["hard1", "web1"]));
        annotate(
            &a,
            &t,
            "c",
            "hard1",
            Annotation::Receipt {
                stage: "platform-1".into(),
                outcome: Outcome::Correct,
                origin: Some(ReceiptOrigin::PlatformApi),
                official_ms: Some(now()),
                handoff: None,
            },
            "rc1",
        )?;
        let s3 = a.collab_sync("c")?;
        assert!(
            s3["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["task_id"] != json!("hard1"))
        );
        assert_eq!(s3["active_task"], json!("web1"));
        assert_eq!(s3["active_tasks"], json!(["web1"]));
        let solved = s3["solved_recent"].as_array().unwrap();
        assert_eq!(solved.len(), 1);
        assert_eq!(solved[0]["task_id"], json!("hard1"));
        assert_eq!(solved[0]["status"], json!("solved"));
        assert_eq!(solved[0]["last_flag_result"], json!("correct"));
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            br#"{"challenges":[{"id":"web1","value":100,"solved_by_me":true}]}"#,
        );
        let s4 = a.collab_sync("c")?;
        assert!(
            s4["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["task_id"] != json!("web1"))
        );
        assert_eq!(s4["solved_recent"].as_array().unwrap().len(), 2);
        Ok(())
    }

    #[test]
    fn collab_schedule_capacity_priority_and_human_take_release() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "easy1", "Web", "签到题")?;
        a.task("c", "mid1", "Misc", "中等题")?;
        a.task("c", "hard1", "Pwn", "困难题")?;
        a.task("c", "hard2", "Pwn", "困难高分")?;
        a.task("c", "hard_low", "Pwn", "困难低分")?;
        write_platform_cache(&a, "c");
        let p = a.collab_pool("c")?;
        assert_eq!(p["capacity"], json!(BTFLY_CAPACITY));
        assert_eq!(p["entries"].as_array().unwrap().len(), 3);
        let first = a.collab_schedule("c")?;
        assert_eq!(first["capacity"], json!(BTFLY_CAPACITY));
        assert_eq!(first["dispatched"], json!(true));
        assert_eq!(
            first["selected"],
            json!(["hard2", "hard1", "hard_low"]),
            "{first}"
        );
        assert_eq!(first["dispatched_tasks"].as_array().unwrap().len(), 3);
        assert_eq!(first["active"], json!("hard2"));
        assert_eq!(first["active_tasks"], json!(["hard2", "hard1", "hard_low"]));
        assert_eq!(first["entry"]["status"], json!("active"));
        let second = a.collab_schedule("c")?;
        assert_eq!(second["dispatched"], json!(false));
        assert_eq!(second["active"], json!("hard2"));
        assert_eq!(second["entry"]["task_id"], json!("hard2"));
        assert!(second["selected"].as_array().unwrap().is_empty());
        let taken = a.collab_human("c", "hard2", "take")?;
        let e = taken["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("hard2"))
            .unwrap();
        assert_eq!(e["status"], json!("human_working"));
        assert_eq!(e["was_active"], json!(true));
        assert_eq!(e["collab_active"], json!(true));
        let sch = a.collab_schedule("c")?;
        assert_eq!(sch["dispatched"], json!(false));
        assert_eq!(sch["active"], json!("hard1"));
        assert_eq!(sch["active_tasks"], json!(["hard1", "hard_low"]));
        assert_eq!(sch["entry"]["status"], json!("active"));
        let before = e.clone();
        let released = a.collab_human("c", "hard2", "release")?;
        let e2 = released["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("hard2"))
            .unwrap();
        assert_eq!(e2["status"], json!("queued"));
        assert_eq!(e2["attempts"], before["attempts"]);
        assert_eq!(e2["enqueued_ms"], before["enqueued_ms"]);
        assert_eq!(released["active_task"], json!("hard1"));
        let _ = a.collab_human("c", "hard1", "take")?;
        let _ = a.collab_human("c", "hard2", "take")?;
        let _ = a.collab_human("c", "hard_low", "take")?;
        let empty = a.collab_schedule("c")?;
        assert_eq!(empty["dispatched"], json!(false));
        assert_eq!(empty["entry"]["status"], json!("human_working"));
        assert!(empty["reason"].as_str().unwrap().contains("不自动抢占"));
        let _ = a.collab_human("c", "hard2", "release")?;
        let again = a.collab_schedule("c")?;
        assert_eq!(again["dispatched"], json!(true));
        assert_eq!(again["active"], json!("hard2"));
        assert_eq!(again["selected"], json!(["hard2"]));
        a.task("c", "easy2", "Web", "签到题2")?;
        annotate(
            &a,
            &t,
            "c",
            "easy2",
            Annotation::ToolReport {
                origin: Source::Swarm,
                run: "r1".into(),
                stage: "s1".into(),
                claim: ToolClaim::Unresolved,
            },
            "tr-easy",
        )?;
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            br#"{"challenges":[{"id":"easy2","value":100,"solved_by_me":true},{"id":"hard2","value":900,"difficulty":"hard"}]}"#,
        );
        let pool = a.collab_pool("c")?;
        assert!(
            pool["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["task_id"] != json!("easy2"))
        );
        Ok(())
    }

    #[test]
    fn normalize_pool_caps_active_at_btfly_capacity() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        let ids = ["q1", "q2", "q3", "q4", "q5", "q6", "q7"];
        for id in ids {
            a.task("c", id, "Pwn", &format!("困难{id}"))?;
        }
        let challenges: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                json!({
                    "id": id,
                    "name": format!("困难{id}"),
                    "value": 500 + i as u64,
                    "difficulty": "hard"
                })
            })
            .collect();
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            &serde_json::to_vec_pretty(&json!({ "challenges": challenges }))?,
        );
        let base = a.collab_base("c")?;
        let _ = a.collab_pool("c")?;
        {
            let mut pf = load_pool(&base, "c")?;
            assert_eq!(pf.entries.len(), 7);
            for e in &mut pf.entries {
                e.status = "active".into();
                e.started_ms = Some(now());
            }
            save_pool(&base, &mut pf, now())?;
        }
        let p = a.collab_pool("c")?;
        assert_eq!(p["capacity"], json!(BTFLY_CAPACITY));
        assert_eq!(p["active_task"], json!("q7"));
        assert_eq!(p["active_tasks"], json!(["q7", "q6", "q5", "q4", "q3"]));
        let entries = p["entries"].as_array().unwrap();
        assert_eq!(
            entries
                .iter()
                .filter(|e| e["status"] == json!("active"))
                .count(),
            5
        );
        assert_eq!(
            entries
                .iter()
                .filter(|e| e["status"] == json!("queued"))
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn collab_schedule_capacity_five_refills_after_solve_or_remove() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        let ids = ["q1", "q2", "q3", "q4", "q5", "q6", "q7"];
        for id in ids {
            a.task("c", id, "Pwn", &format!("困难{id}"))?;
        }
        let challenges: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                json!({
                    "id": id,
                    "name": format!("困难{id}"),
                    "value": 500 + i as u64,
                    "difficulty": "hard"
                })
            })
            .collect();
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            &serde_json::to_vec_pretty(&json!({ "challenges": challenges }))?,
        );
        let pool = a.collab_pool("c")?;
        assert_eq!(pool["capacity"], json!(BTFLY_CAPACITY));
        assert_eq!(pool["entries"].as_array().unwrap().len(), 7);
        let first = a.collab_schedule("c")?;
        assert_eq!(first["dispatched"], json!(true));
        assert_eq!(first["selected"], json!(["q7", "q6", "q5", "q4", "q3"]));
        assert_eq!(first["active_tasks"].as_array().unwrap().len(), 5);
        let p1 = a.collab_pool("c")?;
        let count_status = |p: &Value, status: &str| {
            p["entries"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["status"] == json!(status))
                .count()
        };
        assert_eq!(count_status(&p1, "active"), 5);
        assert_eq!(count_status(&p1, "queued"), 2);
        assert_eq!(p1["active_tasks"].as_array().unwrap().len(), 5);
        // 已满 5：不再派发，reason 说明容量已满。
        let full = a.collab_schedule("c")?;
        assert_eq!(full["dispatched"], json!(false));
        assert!(full["selected"].as_array().unwrap().is_empty());
        assert!(
            full["reason"].as_str().unwrap().contains("容量已满"),
            "{full}"
        );
        // 完成其一（正确回执移出候选池）：active 4 / queued 2，下轮自动补 1 到 5。
        let solved_id = first["active_tasks"][0].as_str().unwrap().to_string();
        annotate(
            &a,
            &t,
            "c",
            &solved_id,
            Annotation::Receipt {
                stage: "platform-1".into(),
                outcome: Outcome::Correct,
                origin: Some(ReceiptOrigin::PlatformApi),
                official_ms: Some(now()),
                handoff: None,
            },
            "rc-cap-solve",
        )?;
        let after_solve = a.collab_pool("c")?;
        assert_eq!(count_status(&after_solve, "active"), 4);
        assert_eq!(count_status(&after_solve, "queued"), 2);
        let refill = a.collab_schedule("c")?;
        assert_eq!(refill["dispatched"], json!(true));
        assert_eq!(refill["selected"].as_array().unwrap().len(), 1);
        assert_eq!(refill["active_tasks"].as_array().unwrap().len(), 5);
        let p2 = a.collab_pool("c")?;
        assert_eq!(count_status(&p2, "active"), 5);
        assert_eq!(count_status(&p2, "queued"), 1);
        // 取消/移出其中一题：active 4 / queued 1，下轮补到 5。
        let removed_id = refill["active_tasks"][0].as_str().unwrap().to_string();
        let base = a.collab_base("c")?;
        {
            let mut pf = load_pool(&base, "c")?;
            let e = pf
                .entries
                .iter_mut()
                .find(|e| e.task_id == removed_id)
                .unwrap();
            e.status = "removed".into();
            normalize_pool(&mut pf, &base, now());
            save_pool(&base, &mut pf, now())?;
        }
        let p3 = a.collab_pool("c")?;
        assert_eq!(count_status(&p3, "active"), 4);
        let refill2 = a.collab_schedule("c")?;
        assert_eq!(refill2["dispatched"], json!(true));
        assert_eq!(refill2["active_tasks"].as_array().unwrap().len(), 5);
        let p4 = a.collab_pool("c")?;
        assert_eq!(count_status(&p4, "queued"), 0);
        assert_eq!(count_status(&p4, "active"), 5);
        // 提交中状态不被调度破坏。
        let submitting_id = p4["active_tasks"][0].as_str().unwrap().to_string();
        {
            let mut pf = load_pool(&base, "c")?;
            let e = pf
                .entries
                .iter_mut()
                .find(|e| e.task_id == submitting_id)
                .unwrap();
            e.status = "submitting".into();
            e.resume_status = Some("active".into());
            e.submitting_ms = Some(now());
            save_pool(&base, &mut pf, now())?;
        }
        let _ = a.collab_schedule("c")?;
        let p5 = a.collab_pool("c")?;
        let submitting = p5["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!(submitting_id))
            .unwrap();
        assert_eq!(submitting["status"], json!("submitting"));
        Ok(())
    }

    #[test]
    fn collab_claim_no_platform_and_dedupe_without_network() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "hard1", "Pwn", "困难题")?;
        write_platform_cache(&a, "c");
        let _ = a.collab_pool("c")?;
        let err = a
            .collab_claim("c", "hard1", "flag{nope}", "swarm")
            .unwrap_err();
        assert!(err.to_string().contains("平台"), "{err}");
        let pool = a.collab_pool("c")?;
        let e = &pool["entries"][0];
        assert_eq!(e["status"], json!("queued"));
        assert!(e["last_flag_result"].is_null());
        let base = a.collab_base("c")?;
        let flag_hash = digest(b"flag{dup}");
        let mut pf = load_pool(&base, "c")?;
        let e = pf
            .entries
            .iter_mut()
            .find(|e| e.task_id == "hard1")
            .unwrap();
        e.tried_flags.push(TriedFlag {
            sha256: flag_hash,
            result: "incorrect".into(),
            at_ms: now(),
        });
        e.last_flag_result = Some("incorrect".into());
        normalize_pool(&mut pf, &base, now());
        save_pool(&base, &mut pf, now())?;
        let dup = a.collab_claim("c", "hard1", "flag{dup}", "human")?;
        assert_eq!(dup["submitted"], json!(false));
        assert_eq!(dup["deduplicated"], json!(true));
        assert_eq!(dup["result"], json!("incorrect"));
        assert!(dup["message"].as_str().unwrap().contains("flag 不通过"));
        assert!(dup["receipt"].is_null());
        let mut pf = load_pool(&base, "c")?;
        let e = pf
            .entries
            .iter_mut()
            .find(|e| e.task_id == "hard1")
            .unwrap();
        e.tried_flags.push(TriedFlag {
            sha256: digest(b"flag{unknown}"),
            result: "unknown".into(),
            at_ms: now(),
        });
        save_pool(&base, &mut pf, now())?;
        let unk = a.collab_claim("c", "hard1", "flag{unknown}", "swarm")?;
        assert_eq!(unk["result_unknown"], json!(true));
        assert_eq!(unk["submitted"], json!(false));
        assert!(unk["message"].as_str().unwrap().contains("结果未知"));
        let mut pf = load_pool(&base, "c")?;
        let e = pf
            .entries
            .iter_mut()
            .find(|e| e.task_id == "hard1")
            .unwrap();
        e.status = "submitting".into();
        e.submitting_ms = Some(now());
        e.pending_flag_sha256 = Some(digest(b"flag{pending}"));
        save_pool(&base, &mut pf, now())?;
        let pending = a.collab_claim("c", "hard1", "flag{pending}", "btfly")?;
        assert_eq!(pending["result"], json!("submitting"));
        assert_eq!(pending["deduplicated"], json!(true));
        let busy = a
            .collab_claim("c", "hard1", "flag{other}", "btfly")
            .unwrap_err();
        assert!(busy.to_string().contains("提交"), "{busy}");
        let mut pf = load_pool(&base, "c")?;
        let e = pf
            .entries
            .iter_mut()
            .find(|e| e.task_id == "hard1")
            .unwrap();
        e.status = "solved".into();
        e.submitting_ms = None;
        e.pending_flag_sha256 = None;
        save_pool(&base, &mut pf, now())?;
        let solved = a.collab_claim("c", "hard1", "flag{new}", "human")?;
        assert_eq!(solved["submitted"], json!(false));
        assert_eq!(solved["result"], json!("already_solved"));
        Ok(())
    }

    #[test]
    fn collab_prompt_boundaries_versions_and_no_leak() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "t1", "Web", "注入入门")?;
        a.task("c", "t2", "Pwn", "其他题保密标题")?;
        import_file(
            &a,
            &t,
            "c",
            "t1",
            Source::Attachment,
            "题面.txt",
            "本题题面描述：请找出注入点并拿到 flag。".as_bytes(),
            "att1",
        )?;
        import_file(
            &a,
            &t,
            "c",
            "t1",
            Source::Attachment,
            "payload.txt",
            b"payload data",
            "att2",
        )?;
        import_file(
            &a,
            &t,
            "c",
            "t2",
            Source::Attachment,
            "secret.txt",
            b"OTHER_TEAM_SECRET",
            "att3",
        )?;
        let out = a.collab_prompt("c", "t1")?;
        let prompt = out["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("# 写入边界"), "{prompt}");
        assert!(prompt.contains("2026-长城杯-模拟赛"));
        assert!(prompt.contains("t1"));
        assert!(prompt.contains("注入入门"));
        assert!(prompt.contains("Web"));
        assert!(prompt.contains("简单"), "{prompt}");
        assert!(prompt.contains("本题题面描述：请找出注入点并拿到 flag。"));
        assert!(prompt.contains("题面.txt"));
        assert!(prompt.contains("payload.txt"));
        assert!(prompt.contains("题目/附件/"));
        assert!(prompt.contains("只解出 flag 并回传，不要自己去平台提交"));
        assert!(prompt.contains("回传留档/"));
        assert!(prompt.contains("禁止修改、删除、新建"));
        assert!(prompt.matches("写入边界").count() >= 2);
        let archive_dir = out["archive_dir"].as_str().unwrap();
        assert!(prompt.contains(archive_dir));
        assert!(Path::new(archive_dir).is_dir());
        assert!(archive_dir.ends_with("人工解题\\t1\\留档"));
        assert_eq!(out["prompt_sha256"], json!(digest(prompt.as_bytes())));
        assert!(out["package_name"].as_str().unwrap().ends_with(".zip"));
        assert_eq!(out["prompt_version"], json!(1));
        assert!(!prompt.contains("其他题保密标题"));
        assert!(!prompt.contains("OTHER_TEAM_SECRET"));
        assert!(!prompt.contains("secret.txt"));
        assert!(!out.to_string().contains("api_key"));
        let out2 = a.collab_prompt("c", "t1")?;
        assert_eq!(out2["prompt_version"], json!(1));
        assert_eq!(out2["prompt_sha256"], out["prompt_sha256"]);
        import_file(
            &a,
            &t,
            "c",
            "t1",
            Source::Attachment,
            "hint.txt",
            b"new hint",
            "att4",
        )?;
        let out3 = a.collab_prompt("c", "t1")?;
        assert_eq!(out3["prompt_version"], json!(2));
        assert_ne!(out3["prompt_sha256"], out["prompt_sha256"]);
        assert!(out3["prompt"].as_str().unwrap().contains("hint.txt"));
        Ok(())
    }

    #[test]
    fn collab_package_zip_manifest_and_exclusions() -> Result<()> {
        let t = Temp::new();
        let a = Archive::init(&t.root())?;
        a.contest("c", "2026:长城*杯?模拟赛")?;
        a.task("c", "t1", "Web", "注入/入门:题?")?;
        a.task("c", "t2", "Pwn", "其他题")?;
        import_file(
            &a,
            &t,
            "c",
            "t1",
            Source::Attachment,
            "题面.txt",
            "题面描述 body".as_bytes(),
            "att1",
        )?;
        import_file(
            &a,
            &t,
            "c",
            "t1",
            Source::Attachment,
            "payload.bin",
            &[0u8, 1, 2, 3, 255],
            "att2",
        )?;
        import_file(
            &a,
            &t,
            "c",
            "t2",
            Source::Attachment,
            "other-secret.txt",
            b"OTHER_SECRET",
            "att3",
        )?;
        write_bytes(&t.path().join("api-key.txt"), b"sk-FAKE-SECRET");
        let dest = t.path().join("下载 目录");
        let out = a.collab_package("c", "t1", dest.to_str().unwrap())?;
        let path = PathBuf::from(out["path"].as_str().unwrap());
        assert!(path.is_file());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with("_解题包.zip"), "{name}");
        assert!(name.starts_with("2026_长城_杯_模拟赛_t1_"), "{name}");
        for bad in ['\\', '/', ':', '*', '?', '"', '<', '>', '|'] {
            assert!(!name.contains(bad), "非法字符 {bad} 出现在 {name}");
        }
        let zip_bytes = fs::read(&path)?;
        assert_eq!(out["bytes"], json!(zip_bytes.len() as u64));
        assert_eq!(out["sha256"], json!(digest(&zip_bytes)));
        assert_eq!(out["prompt_version"], json!(1));
        let entries = read_zip_entries(&zip_bytes);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"提示词.md"));
        assert!(names.contains(&"题目/题面.md"));
        assert!(names.iter().any(|n| n.ends_with("题面.txt")), "{names:?}");
        assert!(
            names.iter().any(|n| n.ends_with("payload.bin")),
            "{names:?}"
        );
        assert!(names.contains(&"回传留档/说明.txt"));
        assert!(names.contains(&"回传留档/"));
        assert!(names.contains(&"包清单.json"));
        assert!(entries.iter().all(|(n, _)| !n.contains("other-secret")));
        let manifest: Value =
            serde_json::from_slice(&entries.iter().find(|(n, _)| n == "包清单.json").unwrap().1)?;
        assert_eq!(manifest["schema"], json!("ccb-collab-package/1"));
        assert_eq!(manifest["task_id"], json!("t1"));
        assert_eq!(manifest["prompt_version"], json!(1));
        assert_eq!(manifest["files"], out["manifest"]["files"]);
        for row in manifest["files"].as_array().unwrap() {
            let p = row["path"].as_str().unwrap();
            let data = &entries.iter().find(|(n, _)| n == p).unwrap().1;
            assert_eq!(row["bytes"], json!(data.len() as u64), "{p}");
            assert_eq!(row["sha256"], json!(digest(data)), "{p}");
        }
        let prompt_file = &entries.iter().find(|(n, _)| n == "提示词.md").unwrap().1;
        let prompt_text = String::from_utf8(prompt_file.clone()).unwrap();
        assert!(prompt_text.contains("只解出 flag 并回传"));
        assert!(!prompt_text.contains("OTHER_SECRET"));
        let statement_file = &entries.iter().find(|(n, _)| n == "题目/题面.md").unwrap().1;
        assert!(String::from_utf8_lossy(statement_file).contains("题面描述 body"));
        let all_text = String::from_utf8_lossy(&zip_bytes);
        assert!(!all_text.contains("sk-FAKE-SECRET"));
        assert!(!all_text.contains("OTHER_SECRET"));
        let out2 = a.collab_package("c", "t1", dest.to_str().unwrap())?;
        let path2 = PathBuf::from(out2["path"].as_str().unwrap());
        assert_ne!(path, path2);
        assert!(path2.is_file());
        let explicit = t.path().join("custom").join("pack.zip");
        let out3 = a.collab_package("c", "t1", explicit.to_str().unwrap())?;
        assert_eq!(PathBuf::from(out3["path"].as_str().unwrap()), explicit);
        let fallback = package_target_with_downloads(a.directory(), "-", "pkg.zip", None)?;
        assert_eq!(fallback, a.directory().join("exports").join("pkg.zip"));
        Ok(())
    }

    #[test]
    fn collab_zip_crc_and_roundtrip() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let entries = vec![
            ZipEntry {
                name: "目录/".into(),
                data: vec![],
                dir: true,
            },
            ZipEntry {
                name: "目录/中文.txt".into(),
                data: "内容".as_bytes().to_vec(),
                dir: false,
            },
        ];
        let bytes = build_zip(&entries, 1_700_000_000_000);
        let parsed = read_zip_entries(&bytes);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "目录/");
        assert_eq!(parsed[1].0, "目录/中文.txt");
        assert_eq!(parsed[1].1, "内容".as_bytes());
        assert_eq!(safe_attachment_name("a/b:c*?.txt"), "b_c__.txt");
        assert_eq!(clean_filename_part("a/b:c", 10), "a_b_c");
    }

    #[test]
    fn collab_knowledge_search_optional_and_bounded() -> Result<()> {
        let t = Temp::new();
        let kb = t.path().join("main-原理版");
        write_bytes(
            &kb.join("principles").join("CORE-NODES.jsonl"),
            concat!(
                r#"{"node_id":"principle-0001","title":"SQL 注入 报错 注入","family":"web.sqli","scope":"Web 注入","conditions":["拼接查询"],"explanation":"注入点由用户输入拼接进 SQL"}"#,
                "\n",
                r#"{"node_id":"principle-0002","title":"栈溢出 返回地址覆盖","family":"binary.pwn","scope":"栈溢出","conditions":["无保护"],"explanation":"覆盖返回地址控制执行流"}"#,
                "\n"
            )
            .as_bytes(),
        );
        let hits = search_principles_at(&kb, "Web 注入 题目", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].node_id, "principle-0001");
        let none = search_principles_at(&kb, "zzzzzz", 5);
        assert!(none.is_empty());
        let a = Archive::init(&t.root().join("ws"))?;
        a.contest("c", "赛事")?;
        a.task("c", "t1", "Web", "题名")?;
        let p = a.collab_prompt("c", "t1")?;
        assert!(p["prompt"].as_str().unwrap().contains("只解出 flag"));
        Ok(())
    }

    fn annotate_btfly(
        a: &Archive,
        t: &Temp,
        c: &str,
        task: &str,
        id: &str,
        status: HandoffStatus,
        key: &str,
    ) -> Result<Record> {
        let file = t.path().join(format!("bt-{key}.txt"));
        write_bytes(&file, key.as_bytes());
        let expected = a.verify(c, task)?.records.len() as u64;
        a.store(
            a.prepare_commit(c, task)?,
            (
                Source::Btfly,
                Some(Annotation::BtflyResult {
                    id: id.into(),
                    status,
                    flag: None,
                }),
            ),
            Material::File(file),
            key,
            expected,
        )
    }

    fn plan_task(task_id: &str, title: &str, difficulty: &str, score: u64) -> PlanTask {
        PlanTask {
            task_id: task_id.into(),
            title: title.into(),
            category: "Misc".into(),
            difficulty: difficulty.into(),
            score: Some(score),
            priority: compute_priority(difficulty, Some(score)),
            solves: Some(1),
            solved: false,
            failed: false,
            human: false,
        }
    }

    #[test]
    fn collab_plan_layered_six_tasks_phases_principle_caps_and_human_hold() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        for (id, cat, title) in [
            ("e1", "Web", "签到一"),
            ("e2", "Web", "签到二"),
            ("m1", "Misc", "中等一"),
            ("m2", "Misc", "中等二"),
            ("h1", "Pwn", "困难一"),
            ("h2", "Pwn", "困难二"),
        ] {
            a.task("c", id, cat, title)?;
        }
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            &serde_json::to_vec_pretty(&json!({
                "challenges": [
                    {"id": "e1", "name": "签到一", "value": 100, "solves": 30},
                    {"id": "e2", "name": "签到二", "value": 120, "solves": 25, "solved_by_me": true},
                    {"id": "m1", "name": "中等一", "value": 300, "solves": 8},
                    {"id": "m2", "name": "中等二", "value": 350, "solves": 5},
                    {"id": "h1", "name": "困难一", "value": 800, "solves": 1},
                    {"id": "h2", "name": "困难二", "value": 600, "solves": 0}
                ]
            }))?,
        );
        let pool = a.collab_pool("c")?;
        assert_eq!(pool["entries"].as_array().unwrap().len(), 2);
        // 人工占用 h2：不自动派发，且阶段 3 不能进蜂群同题队列。
        let taken = a.collab_human("c", "h2", "take")?;
        let h2 = taken["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h2"))
            .unwrap();
        assert_eq!(h2["status"], json!("human_working"));

        // ① 开局：蜂群只剩简单题 e1（e2 平台已解），BTFLy 待派 h1。
        let p1 = a.collab_plan("c")?;
        assert_eq!(p1["ok"], json!(true));
        assert_eq!(p1["phase"], json!("easy"));
        assert_eq!(p1["stage"], json!(1));
        let swarm1: Vec<&str> = p1["swarm_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["task_id"].as_str().unwrap())
            .collect();
        assert_eq!(swarm1, vec!["e1"], "{p1}");
        assert_eq!(p1["swarm_tasks"][0]["need_principles"], json!(true));
        assert!(p1["swarm_tasks"][0]["principles_count"].as_u64().unwrap() <= 5);
        assert!(p1["swarm_tasks"][0]["principles_text"].is_string());
        assert!(p1["btfly_active"].is_null());
        assert_eq!(p1["btfly_next"], json!("h1"));
        assert!(p1["human_tasks"].as_array().unwrap().contains(&json!("h2")));
        let q_h2 = p1["candidate_queue"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h2"))
            .unwrap();
        assert_eq!(q_h2["status"], json!("human_working"));
        assert_eq!(p1["idle"], json!(false));

        // BTFLy 单题串行：只拿 h1（人工占用的 h2 不被抢占）。
        let sch = a.collab_schedule("c")?;
        assert_eq!(sch["dispatched"], json!(true));
        assert_eq!(sch["active"], json!("h1"));
        let p1b = a.collab_plan("c")?;
        assert_eq!(p1b["btfly_active"], json!("h1"));
        assert!(p1b["btfly_next"].is_null());

        // 蜂群 e1 失败 → 自动入池（swarm_unsolved），进入阶段②.
        annotate(
            &a,
            &t,
            "c",
            "e1",
            Annotation::ToolReport {
                origin: Source::Swarm,
                run: "r1".into(),
                stage: "s1".into(),
                claim: ToolClaim::Unresolved,
            },
            "tr-e1",
        )?;
        let sync_e1 = a.collab_sync("c")?;
        let e1 = sync_e1["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("e1"))
            .unwrap();
        assert_eq!(e1["source"], json!("swarm_unsolved"));
        assert_eq!(e1["status"], json!("queued"));
        let p2 = a.collab_plan("c")?;
        assert_eq!(p2["phase"], json!("medium"));
        assert_eq!(p2["stage"], json!(2));
        let swarm2: Vec<&str> = p2["swarm_tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["task_id"].as_str().unwrap())
            .collect();
        assert_eq!(swarm2, vec!["m1", "m2"], "{p2}");
        for task in p2["swarm_tasks"].as_array().unwrap() {
            assert_eq!(task["need_principles"], json!(true));
        }
        assert_eq!(p2["btfly_active"], json!("h1"));

        // 蜂群 m1/m2 失败 → 入池；阶段③ 蜂群与 BTFLy 当前困难题 h1 同题攻坚.
        for (id, key) in [("m1", "tr-m1"), ("m2", "tr-m2")] {
            annotate(
                &a,
                &t,
                "c",
                id,
                Annotation::ToolReport {
                    origin: Source::Swarm,
                    run: "r1".into(),
                    stage: "s2".into(),
                    claim: ToolClaim::Unresolved,
                },
                key,
            )?;
        }
        let p3 = a.collab_plan("c")?;
        assert_eq!(p3["phase"], json!("hard"));
        assert_eq!(p3["stage"], json!(3));
        assert_eq!(p3["paired_with_btfly"], json!("h1"));
        assert_eq!(p3["swarm_tasks"].as_array().unwrap().len(), 1);
        assert_eq!(p3["swarm_tasks"][0]["task_id"], json!("h1"));
        assert_eq!(p3["swarm_tasks"][0]["paired_with_btfly"], json!(true));
        assert_eq!(p3["swarm_tasks"][0]["need_principles"], json!(false));
        assert!(
            p3["swarm_tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["task_id"] != json!("h2"))
        );
        assert!(p3["human_tasks"].as_array().unwrap().contains(&json!("h2")));
        let s3 = a.collab_sync("c")?;
        for id in ["e1", "m1", "m2"] {
            let e = s3["entries"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["task_id"] == json!(id))
                .unwrap_or_else(|| panic!("缺 {id}: {s3}"));
            assert_eq!(e["source"], json!("swarm_unsolved"));
            assert_eq!(e["status"], json!("queued"));
        }
        Ok(())
    }

    #[test]
    fn collab_plan_principles_capped_three_to_five_and_1200_chars() {
        let long = "原理说明段落".repeat(50);
        let refs: Vec<PrincipleRef> = (0..8)
            .map(|i| PrincipleRef {
                node_id: format!("p-{i}"),
                title: format!("原理{i}"),
                summary: long.clone(),
            })
            .collect();
        let tasks = vec![
            plan_task("e1", "签到题", "easy", 100),
            plan_task("m1", "中等题", "medium", 300),
        ];
        let empty_pool = PoolFile::new("c");
        let p1 = plan_layered_schedule(&tasks, &empty_pool, &|t| {
            if t.task_id == "e1" {
                refs.clone()
            } else {
                vec![]
            }
        });
        assert_eq!(p1["stage"], json!(1));
        let e1 = &p1["swarm_tasks"][0];
        assert_eq!(e1["principles_count"], json!(5));
        assert_eq!(e1["principles"].as_array().unwrap().len(), 5);
        let text = e1["principles_text"].as_str().unwrap();
        assert!(!text.is_empty());
        assert!(text.chars().count() <= PRINCIPLE_TEXT_MAX_CHARS, "{text}");
        assert_eq!(e1["need_principles"], json!(true));

        // 阶段② 中等题同样带原理参考（这里 3 条，处于 3–5 条范围）。
        let mid_only = vec![plan_task("m1", "中等题", "medium", 300)];
        let p2 = plan_layered_schedule(&mid_only, &empty_pool, &|_| refs[..3].to_vec());
        assert_eq!(p2["stage"], json!(2));
        let m1 = &p2["swarm_tasks"][0];
        assert_eq!(m1["task_id"], json!("m1"));
        assert_eq!(m1["principles_count"], json!(3));
        assert!(m1["principles_text"].as_str().unwrap().contains("p-0"));

        // 阶段③ 困难题与 BTFLy 配对，不要求随题原理参考。
        let mut pool = PoolFile::new("c");
        pool.entries.push(PoolEntry::new(
            "h1",
            "困难题",
            "Pwn",
            "hard",
            "rule",
            Some(800),
            "hard_start",
            3_000_800,
            "dir".into(),
            100,
        ));
        let hard_only = vec![PlanTask {
            failed: true,
            ..plan_task("h1", "困难题", "hard", 800)
        }];
        let p3 = plan_layered_schedule(&hard_only, &pool, &|_| refs.clone());
        assert_eq!(p3["stage"], json!(3));
        assert_eq!(p3["paired_with_btfly"], json!("h1"));
        assert_eq!(p3["btfly_next"], json!("h1"));
        let h1 = &p3["swarm_tasks"][0];
        assert_eq!(h1["paired_with_btfly"], json!(true));
        assert_eq!(h1["need_principles"], json!(false));
        assert_eq!(h1["principles_count"], json!(0));
        assert!(h1["principles_text"].as_str().unwrap().is_empty());

        let idle = plan_layered_schedule(&[], &PoolFile::new("c"), &|_| vec![]);
        assert_eq!(idle["idle"], json!(true));
        assert!(idle["swarm_tasks"].as_array().unwrap().is_empty());
    }

    #[test]
    fn collab_btfly_returned_advances_attempts_retry_cap_and_restart() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "h1", "Pwn", "困难A")?;
        a.task("c", "h2", "Pwn", "困难B")?;
        write_bytes(
            &a.collab_base("c")?
                .join(COLLAB_DIR)
                .join("platform_tasks.json"),
            &serde_json::to_vec_pretty(&json!({
                "challenges": [
                    {"id": "h1", "name": "困难A", "value": 800, "difficulty": "hard"},
                    {"id": "h2", "name": "困难B", "value": 600, "difficulty": "hard"}
                ]
            }))?,
        );
        let _ = a.collab_pool("c")?;
        let first = a.collab_schedule("c")?;
        assert_eq!(first["dispatched"], json!(true));
        assert_eq!(first["active"], json!("h1"));
        assert_eq!(first["active_tasks"], json!(["h1", "h2"]));
        // 第一次 BTFLy 回传未解：attempts=1，h1 回 queued 且释放其 active 槽位，h2 仍 active。
        annotate_btfly(&a, &t, "c", "h1", "h0001", HandoffStatus::Unsolved, "bt1")?;
        let s1 = a.collab_sync("c")?;
        let e1 = s1["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h1"))
            .unwrap();
        assert_eq!(e1["status"], json!("queued"));
        assert_eq!(e1["attempts"], json!(1));
        assert_eq!(e1["last_flag_result"], json!("btfly_unsolved"));
        assert_eq!(s1["active_task"], json!("h2"));
        assert_eq!(s1["active_tasks"], json!(["h2"]));
        // 重复同步不重复累加 attempts.
        let s2 = a.collab_sync("c")?;
        let e1b = s2["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h1"))
            .unwrap();
        assert_eq!(e1b["attempts"], json!(1));
        let again = a.collab_schedule("c")?;
        assert_eq!(again["dispatched"], json!(true));
        assert_eq!(again["selected"], json!(["h1"]));
        assert_eq!(again["active"], json!("h1"));
        // 第二次未解：达到上限 → returned，不再自动派发；h2 仍占 active 槽位.
        annotate_btfly(&a, &t, "c", "h1", "h0002", HandoffStatus::Unsolved, "bt2")?;
        let s3 = a.collab_sync("c")?;
        let e1c = s3["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["task_id"] == json!("h1"))
            .unwrap();
        assert_eq!(e1c["status"], json!("returned"));
        assert_eq!(e1c["attempts"], json!(2));
        assert!(e1c["finished_ms"].as_u64().is_some());
        assert_eq!(s3["active_task"], json!("h2"));
        assert_eq!(s3["active_tasks"], json!(["h2"]));
        let next = a.collab_schedule("c")?;
        assert_eq!(next["dispatched"], json!(false));
        assert_eq!(next["active"], json!("h2"));
        assert_eq!(next["active_tasks"], json!(["h2"]));
        // 重启后队列恢复、当前 active 不重复派发.
        drop(a);
        let a = Archive::open(&t.root())?;
        let restored = a.collab_plan("c")?;
        assert_eq!(restored["btfly_active"], json!("h2"));
        let restart = a.collab_schedule("c")?;
        assert_eq!(restart["dispatched"], json!(false));
        assert_eq!(restart["active"], json!("h2"));
        Ok(())
    }

    #[test]
    fn collab_claim_arbitration_pure_first_correct_stops_both_and_dedups() {
        let fa = digest(b"flag{first}");
        let fb = digest(b"flag{second}");
        let mut e = PoolEntry::new(
            "h1",
            "困难题",
            "Pwn",
            "hard",
            "rule",
            Some(800),
            "hard_start",
            3_000_800,
            "dir".into(),
            100,
        );
        e.status = "active".into();
        assert_eq!(claim_admission(&e, &fa), ClaimAdmission::Submit);
        // 第一份 claim 取得提交权（单题锁）.
        e.status = "submitting".into();
        e.resume_status = Some("active".into());
        e.pending_flag_sha256 = Some(fa.clone());
        e.submitting_ms = Some(1000);
        assert_eq!(claim_admission(&e, &fa), ClaimAdmission::SameFlagSubmitting);
        assert_eq!(claim_admission(&e, &fb), ClaimAdmission::BusySubmitting);
        // 第一个正确：移池 + 两端停止，attempts 不增加.
        let eff = apply_claim_result(&mut e, &fa, "correct", 2000, "active", MAX_BTFLY_ATTEMPTS);
        assert!(eff.solved);
        assert!(!eff.returned);
        assert_eq!(eff.stop_targets, vec!["swarm", "btfly"]);
        assert_eq!(e.status, "solved");
        assert_eq!(e.finished_ms, Some(2000));
        assert_eq!(e.attempts, 0);
        assert_eq!(e.tried_flags.len(), 1);
        assert_eq!(e.tried_flags[0].result, "correct");
        assert_eq!(e.pending_flag_sha256, None);
        // 已解后第二个不同 flag 不再提交（只提交一次）.
        assert_eq!(claim_admission(&e, &fb), ClaimAdmission::AlreadySolved);
        assert_eq!(claim_admission(&e, &fa), ClaimAdmission::AlreadySolved);

        // 平台显示此前已解出：同样收口并标记 platform_solved.
        let mut e2 = PoolEntry::new(
            "h2",
            "困难题2",
            "Pwn",
            "hard",
            "rule",
            Some(700),
            "hard_start",
            3_000_700,
            "dir".into(),
            100,
        );
        e2.status = "submitting".into();
        e2.resume_status = Some("active".into());
        e2.pending_flag_sha256 = Some(fa.clone());
        let eff2 = apply_claim_result(&mut e2, &fa, "already_solved", 3000, "active", 2);
        assert!(eff2.solved);
        assert_eq!(eff2.stop_targets, vec!["swarm", "btfly"]);
        assert_eq!(e2.status, "solved");
        assert!(e2.platform_solved);
        assert_eq!(claim_admission(&e2, &fb), ClaimAdmission::AlreadySolved);

        // 结果未知：不算 flag 不通过、不加 attempts，相同 flag 不再重复提交.
        let mut e3 = PoolEntry::new(
            "h3",
            "困难题3",
            "Pwn",
            "hard",
            "rule",
            Some(600),
            "hard_start",
            3_000_600,
            "dir".into(),
            100,
        );
        e3.status = "submitting".into();
        e3.resume_status = Some("active".into());
        e3.pending_flag_sha256 = Some(fa.clone());
        let eff3 = apply_claim_result(&mut e3, &fa, "unknown", 4000, "active", 2);
        assert!(!eff3.solved);
        assert!(!eff3.returned);
        assert_eq!(e3.status, "active");
        assert_eq!(e3.attempts, 0);
        assert_eq!(e3.last_flag_result.as_deref(), Some("unknown"));
        assert_eq!(
            claim_admission(&e3, &fa),
            ClaimAdmission::Dedup {
                result: "unknown".into()
            }
        );
        assert_eq!(claim_admission(&e3, &fb), ClaimAdmission::Submit);
    }

    #[test]
    fn collab_claim_arbitration_pure_wrong_flag_then_second_and_attempt_cap() {
        let fa = digest(b"flag{wrong1}");
        let fb = digest(b"flag{wrong2}");
        let fc = digest(b"flag{right}");
        let mut e = PoolEntry::new(
            "h1",
            "困难题",
            "Pwn",
            "hard",
            "rule",
            Some(800),
            "hard_start",
            3_000_800,
            "dir".into(),
            100,
        );
        e.status = "active".into();
        // 第一个 flag 不通过：返回不通过、题目仍在队列/active，attempts=1.
        e.status = "submitting".into();
        e.resume_status = Some("active".into());
        e.pending_flag_sha256 = Some(fa.clone());
        let eff1 = apply_claim_result(&mut e, &fa, "incorrect", 1100, "active", 2);
        assert!(!eff1.solved);
        assert!(!eff1.returned);
        assert!(eff1.stop_targets.is_empty());
        assert_eq!(e.status, "active");
        assert_eq!(e.attempts, 1);
        assert_eq!(e.last_flag_result.as_deref(), Some("incorrect"));
        assert_eq!(
            claim_admission(&e, &fa),
            ClaimAdmission::Dedup {
                result: "incorrect".into()
            }
        );
        // 第二个不同 flag 可继续提交.
        assert_eq!(claim_admission(&e, &fb), ClaimAdmission::Submit);
        e.status = "submitting".into();
        e.resume_status = Some("active".into());
        e.pending_flag_sha256 = Some(fb.clone());
        let eff2 = apply_claim_result(&mut e, &fb, "incorrect", 1200, "active", 2);
        assert!(eff2.returned);
        assert_eq!(e.status, "returned");
        assert_eq!(e.attempts, 2);
        assert_eq!(e.finished_ms, Some(1200));

        // 第一错第二对：只提交两次，成功后移出并停两端，attempts 保留 1.
        let mut e2 = PoolEntry::new(
            "h2",
            "困难题2",
            "Pwn",
            "hard",
            "rule",
            Some(700),
            "hard_start",
            3_000_700,
            "dir".into(),
            100,
        );
        e2.status = "submitting".into();
        e2.resume_status = Some("active".into());
        e2.pending_flag_sha256 = Some(fa.clone());
        let _ = apply_claim_result(&mut e2, &fa, "incorrect", 1300, "active", 2);
        assert_eq!(e2.status, "active");
        assert_eq!(e2.attempts, 1);
        e2.status = "submitting".into();
        e2.resume_status = Some("active".into());
        e2.pending_flag_sha256 = Some(fc.clone());
        let eff3 = apply_claim_result(&mut e2, &fc, "correct", 1400, "active", 2);
        assert!(eff3.solved);
        assert_eq!(eff3.stop_targets, vec!["swarm", "btfly"]);
        assert_eq!(e2.status, "solved");
        assert_eq!(e2.attempts, 1);
        assert_eq!(e2.tried_flags.len(), 2);
        assert_eq!(claim_admission(&e2, &fb), ClaimAdmission::AlreadySolved);
    }

    // 读取本模块写出的标准 ZIP store 条目（仅测试用，不依赖外部工具）。
    fn read_zip_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        fn u16_at(b: &[u8], i: usize) -> usize {
            u16::from_le_bytes([b[i], b[i + 1]]) as usize
        }
        fn u32_at(b: &[u8], i: usize) -> usize {
            u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
        }
        let mut out = vec![];
        let mut i = 0usize;
        while i + 30 <= bytes.len() && u32_at(bytes, i) == 0x0403_4b50 {
            let method = u16_at(bytes, i + 8);
            assert_eq!(method, 0, "测试仅支持 store");
            let comp = u32_at(bytes, i + 18);
            let name_len = u16_at(bytes, i + 26);
            let extra_len = u16_at(bytes, i + 28);
            let name = String::from_utf8(bytes[i + 30..i + 30 + name_len].to_vec()).unwrap();
            let data_start = i + 30 + name_len + extra_len;
            let data = bytes[data_start..data_start + comp].to_vec();
            out.push((name, data));
            i = data_start + comp;
        }
        assert!(i + 22 <= bytes.len(), "缺少 ZIP 中央目录/结尾");
        out
    }
}
