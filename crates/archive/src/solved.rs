//! 已解出 flag 账本：工作区级 `.solved-ledger.json`（原子写）。
//!
//! 只有平台明确确认成功（`is_pass=true`，或 CTFd 兼容协议的 `correct`/`already_solved`）
//! 才写入 `verified=true`；蜂群写入但尚未获得平台确认的 flag 以 `verified=false, pending=true`
//! 落账，不伪造成功。按 `(contest, task_id)` / `(contest, checkpoint_id)` 去重，最新覆盖；
//! 已验证记录不会被未验证记录覆盖。
//!
//! 同时提供与平台提交回复的统一判定（[`verdict_from_response`]）、提交页地址推导
//! （[`derive_submit_url`]）以及派题提示的内置知识库参考与联网检索指引构造。
use super::*;
use crate::files::atomic;
use ccb_domain::layout::Layout;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const LEDGER_SCHEMA: &str = "ccb-solved-ledger/1";
pub const LEDGER_FILE: &str = ".solved-ledger.json";
const RESPONSE_TEXT_MAX: usize = 200;
const KNOWLEDGE_SUMMARY_MAX: usize = 300;

static LEDGER_LOCK: Mutex<()> = Mutex::new(());

fn ledger_schema() -> String {
    LEDGER_SCHEMA.to_string()
}

/// 一条已解出（或待平台确认）记录。字段与前端 `SolvedEntry` 对齐，允许附加字段。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SolvedEntry {
    #[serde(default)]
    pub contest: String,
    #[serde(default)]
    pub task_id: String,
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub checkpoint_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u64>,
    #[serde(default)]
    pub flag: String,
    /// btfly | swarm | harness | manual
    #[serde(default)]
    pub solver: String,
    /// 与 solver 相同，兼容前端 `solver || source` 的取值方式。
    #[serde(default)]
    pub source: String,
    /// 仅当平台明确确认成功时为 true。
    #[serde(default)]
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_duplicate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solved_at: Option<u64>,
    #[serde(default)]
    pub updated_ms: u64,
    /// 尚未获得平台确认、等待校验。
    #[serde(default)]
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_url: Option<String>,
    /// 提交响应摘要（不含令牌等敏感信息）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_response: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blood: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub verify_attempts: u64,
    #[serde(default)]
    pub last_attempt_ms: u64,
    /// 蜂群 jsonl 原始行的摘要指纹（去重）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct LedgerDoc {
    #[serde(default = "ledger_schema")]
    schema: String,
    #[serde(default)]
    updated_ms: u64,
    #[serde(default)]
    entries: Vec<SolvedEntry>,
}

impl LedgerDoc {
    fn empty() -> Self {
        LedgerDoc {
            schema: LEDGER_SCHEMA.to_string(),
            updated_ms: 0,
            entries: Vec::new(),
        }
    }
}

fn ledger_path(workspace: &Path) -> PathBuf {
    workspace.join(LEDGER_FILE)
}

fn load_doc(workspace: &Path) -> Result<LedgerDoc> {
    let path = ledger_path(workspace);
    if !path.try_exists()? {
        return Ok(LedgerDoc::empty());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("已解出账本不可读：{e}"))?;
    if text.trim().is_empty() {
        return Ok(LedgerDoc::empty());
    }
    serde_json::from_str::<LedgerDoc>(&text).map_err(|e| format!("已解出账本格式错误：{e}").into())
}

fn save_doc(workspace: &Path, doc: &mut LedgerDoc) -> Result<()> {
    doc.schema = LEDGER_SCHEMA.to_string();
    if doc.updated_ms == 0 {
        doc.updated_ms = now();
    }
    let bytes = serde_json::to_vec_pretty(doc)?;
    atomic(&ledger_path(workspace), &bytes)?;
    Ok(())
}

fn load_or_quarantine(workspace: &Path) -> Result<LedgerDoc> {
    match load_doc(workspace) {
        Ok(doc) => Ok(doc),
        Err(_) => {
            // 账本损坏：保留损坏文件副本后重建空账本，避免平台已确认的成功永远无法落账。
            let path = ledger_path(workspace);
            if path.try_exists()? {
                let backup = workspace.join(format!(".solved-ledger.corrupt-{}.json", now()));
                let _ = fs::rename(&path, &backup);
            }
            Ok(LedgerDoc::empty())
        }
    }
}

/// 两条记录是否指向同一题：同赛事且 task_id 相同或 checkpoint_id 相同。
fn same_entry_key(a: &SolvedEntry, b: &SolvedEntry) -> bool {
    let same_contest = a.contest.trim().is_empty()
        || b.contest.trim().is_empty()
        || a.contest.eq_ignore_ascii_case(b.contest.trim());
    if !same_contest {
        return false;
    }
    let at = a.task_id.trim();
    let bt = b.task_id.trim();
    if !at.is_empty() && !bt.is_empty() && at.eq_ignore_ascii_case(bt) {
        return true;
    }
    let ac = a.checkpoint_id.trim();
    let bc = b.checkpoint_id.trim();
    !ac.is_empty() && !bc.is_empty() && ac.eq_ignore_ascii_case(bc)
}

fn normalize_solver(solver: &str) -> String {
    match solver.trim().to_ascii_lowercase().as_str() {
        "btfly" | "ctf-btfly" => "btfly".into(),
        "swarm" => "swarm".into(),
        "harness" => "harness".into(),
        "manual" => "manual".into(),
        "" => "harness".into(),
        other => other.chars().take(24).collect(),
    }
}

fn sort_key(e: &SolvedEntry) -> u64 {
    e.solved_at
        .or(e.verified_at)
        .unwrap_or(e.updated_ms)
        .max(e.solved_at.unwrap_or(0))
}

/// 写入一条已解出/待确认记录。
///
/// - 已验证记录不会被同一题的新未验证记录覆盖；
/// - 新验证记录覆盖旧记录（最新覆盖），同一 flag 重复确认时保留首次解出时间；
/// - 同一题的待确认记录按最新一次校验结果更新。
pub fn record_solved(workspace: &Path, mut entry: SolvedEntry) -> Result<SolvedEntry> {
    let _guard = LEDGER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = load_or_quarantine(workspace)?;
    let at = now();
    if entry.task.is_empty() {
        entry.task = entry.task_id.trim().to_string();
    }
    if entry.task_id.is_empty() && !entry.task.is_empty() {
        entry.task_id = entry.task.clone();
    }
    entry.contest = entry.contest.trim().to_string();
    entry.checkpoint_id = entry.checkpoint_id.trim().to_string();
    let solver = if entry.solver.trim().is_empty() {
        normalize_solver(&entry.source)
    } else {
        normalize_solver(&entry.solver)
    };
    entry.solver = solver.clone();
    entry.source = solver;
    entry.flag = entry.flag.trim().to_string();
    entry.updated_ms = at;
    if entry.verified {
        entry.pending = false;
        if entry.verified_at.is_none() {
            entry.verified_at = Some(at);
        }
        if entry.solved_at.is_none() {
            entry.solved_at = entry.verified_at;
        }
        entry.last_error = None;
    } else {
        entry.pending = true;
        entry.is_duplicate = None;
    }

    if let Some(pos) = doc.entries.iter().position(|e| same_entry_key(e, &entry)) {
        let prev = doc.entries[pos].clone();
        if prev.verified && !entry.verified {
            // 已验证记录不被未验证记录覆盖。
            return Ok(prev);
        }
        if entry.verified && prev.verified && prev.flag == entry.flag {
            // 同一 flag 重复确认：保留首次解出时间，只刷新确认证据。
            entry.solved_at = prev.solved_at.or(entry.solved_at);
        } else if entry.verified && !prev.verified && entry.solved_at.is_none() {
            entry.solved_at = prev.solved_at.or(prev.verified_at);
        }
        doc.entries.remove(pos);
    }
    doc.entries.push(entry.clone());
    doc.updated_ms = at;
    save_doc(workspace, &mut doc)?;
    Ok(entry)
}

/// 读取账本全部记录（不排序）。账本损坏时返回明确错误。
pub fn read_entries(workspace: &Path) -> Result<Vec<SolvedEntry>> {
    Ok(load_doc(workspace)?.entries)
}

fn list_filtered(workspace: &Path, contest: Option<&str>) -> Result<Value> {
    let doc = load_doc(workspace)?;
    let want = contest.map(str::trim).filter(|c| !c.is_empty());
    let mut rows: Vec<SolvedEntry> = doc
        .entries
        .into_iter()
        .filter(|e| want.is_none_or(|c| e.contest == c))
        .collect();
    rows.sort_by(|a, b| {
        sort_key(b)
            .cmp(&sort_key(a))
            .then_with(|| b.updated_ms.cmp(&a.updated_ms))
    });
    let count = rows.len();
    Ok(json!({ "entries": rows, "count": count }))
}

/// 全工作区已解出记录（最新在前）。
pub fn list(workspace: &Path) -> Result<Value> {
    list_filtered(workspace, None)
}

/// 某赛事的已解出记录（最新在前）。
pub fn list_for_contest(workspace: &Path, contest: &str) -> Result<Value> {
    list_filtered(workspace, Some(contest))
}

/// 查询某题对应的账本记录（verify 优先，其次更新时间最新）。
pub fn lookup(workspace: &Path, contest: &str, task_id: &str) -> Option<SolvedEntry> {
    let doc = load_doc(workspace).ok()?;
    let mut best: Option<SolvedEntry> = None;
    for entry in doc.entries {
        let same_task = !task_id.trim().is_empty()
            && (entry.task_id.eq_ignore_ascii_case(task_id.trim())
                || entry.task.eq_ignore_ascii_case(task_id.trim()));
        if !same_task {
            continue;
        }
        if !contest.trim().is_empty()
            && !entry.contest.is_empty()
            && !entry.contest.eq_ignore_ascii_case(contest.trim())
        {
            continue;
        }
        let better = match &best {
            None => true,
            Some(prev) => (entry.verified, entry.updated_ms) > (prev.verified, prev.updated_ms),
        };
        if better {
            best = Some(entry);
        }
    }
    best
}

// ---------------------------------------------------------------------------
// 平台提交响应统一判定
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitVerdict {
    Correct,
    AlreadySolved,
    Incorrect,
    Unknown,
}

impl SubmitVerdict {
    pub fn is_pass(self) -> bool {
        matches!(self, Self::Correct | Self::AlreadySolved)
    }
    pub fn is_duplicate(self) -> bool {
        matches!(self, Self::AlreadySolved)
    }
    pub fn outcome(self) -> &'static str {
        match self {
            Self::Correct => "correct",
            Self::AlreadySolved => "already_solved",
            Self::Incorrect => "incorrect",
            Self::Unknown => "unknown",
        }
    }
}

fn nested<'a>(body: &'a Value, key: &str) -> Option<&'a Value> {
    let data = body.get("data");
    let inner = data.and_then(|d| d.get("data"));
    [inner, data, Some(body)]
        .into_iter()
        .flatten()
        .find_map(|c| c.get(key))
}

/// 统一判定平台提交响应：
/// 1. `is_pass=true` 才算成功（`is_duplicate=true` 同时成立记为「此前已解」）；
/// 2. `is_pass=false` 为明确失败；
/// 3. 仅有 `is_duplicate=true` 而 `is_pass` 不明 → `Unknown`，绝不标成功；
/// 4. 兼容 CTFd 协议的 `data.status`：`correct`/`already_solved` 为平台确认成功
///    （本机桥只在上游 `is_pass=true` 时返回这两个状态）；
/// 5. 其余一律 `Unknown`。
pub fn verdict_from_response(body: &Value) -> SubmitVerdict {
    if body.get("success").and_then(Value::as_bool) == Some(false) {
        return SubmitVerdict::Unknown;
    }
    let is_pass = nested(body, "is_pass").and_then(Value::as_bool);
    let is_duplicate = nested(body, "is_duplicate").and_then(Value::as_bool);
    if let Some(pass) = is_pass {
        if pass {
            return if is_duplicate == Some(true) {
                SubmitVerdict::AlreadySolved
            } else {
                SubmitVerdict::Correct
            };
        }
        return SubmitVerdict::Incorrect;
    }
    if is_duplicate == Some(true) {
        return SubmitVerdict::Unknown;
    }
    let status = nested(body, "status")
        .and_then(Value::as_str)
        .or_else(|| nested(body, "result").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match status.as_str() {
        "correct" | "accepted" | "right" | "true" | "success" | "ok" => SubmitVerdict::Correct,
        "already_solved" | "solved" | "already" => SubmitVerdict::AlreadySolved,
        "incorrect" | "wrong" | "rejected" | "false" => SubmitVerdict::Incorrect,
        _ => match nested(body, "correct").and_then(Value::as_bool) {
            Some(true) => SubmitVerdict::Correct,
            Some(false) => SubmitVerdict::Incorrect,
            None => SubmitVerdict::Unknown,
        },
    }
}

fn text_or_empty(value: &Value) -> String {
    value.as_str().unwrap_or("").trim().to_string()
}

/// 提交响应摘要：只保留判定与截断后的消息，剥离 token 样式文本，不含请求头。
pub fn summarize_submit_response(body: &Value) -> Value {
    let verdict = verdict_from_response(body);
    let explicit_pass = nested(body, "is_pass").and_then(Value::as_bool);
    let explicit_dup = nested(body, "is_duplicate").and_then(Value::as_bool);
    let status = nested(body, "status")
        .and_then(Value::as_str)
        .or_else(|| nested(body, "result").and_then(Value::as_str))
        .map(|s| s.chars().take(40).collect::<String>())
        .unwrap_or_default();
    let message = nested(body, "message")
        .map(text_or_empty)
        .unwrap_or_default();
    let message = redact_text(&message);
    let score = body_score(body);
    json!({
        "verdict": verdict.outcome(),
        "is_pass": explicit_pass.unwrap_or(verdict.is_pass()),
        "is_duplicate": explicit_dup.unwrap_or(verdict.is_duplicate()),
        "status": status,
        "score": score,
        "message": store_text(&message, RESPONSE_TEXT_MAX),
        "result_unknown": verdict == SubmitVerdict::Unknown,
    })
}

fn body_score(body: &Value) -> Option<u64> {
    match nested(body, "score") {
        Some(Value::Number(n)) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| *f >= 0.0 && f.is_finite())
                .map(|f| f as u64)
        }),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn redact_text(text: &str) -> String {
    let mut out = text.to_string();
    for marker in ["token ", "Token ", "Bearer ", "JWT "] {
        while let Some(pos) = out.find(marker) {
            let tail = &out[pos + marker.len()..];
            let end = tail
                .find(|c: char| c.is_whitespace() || c == '"' || c == ',')
                .unwrap_or(tail.len());
            if end == 0 || &tail[..end] == "***" {
                break;
            }
            let secret = &tail[..end];
            out = out.replace(secret, "***");
        }
    }
    out
}

fn store_text(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// 提交上下文：由各提交路径填写，供 [`record_from_submit`] 落账。
#[derive(Clone, Debug, Default)]
pub struct SubmitMeta {
    pub contest: String,
    pub task_id: String,
    pub checkpoint_id: String,
    pub title: String,
    pub category: String,
    pub score_hint: Option<u64>,
    pub flag: String,
    pub solver: String,
    pub submit_url: Option<String>,
    pub blood: Option<Value>,
    pub evidence: Option<String>,
}

/// 任务号 `ctfd-<ext>` 对应的平台侧编号（去掉前缀）。
pub fn checkpoint_id_for(task_id: &str) -> String {
    task_id.strip_prefix("ctfd-").unwrap_or(task_id).to_string()
}

/// 仅当平台明确确认成功时写入已验证记录；失败/未知/网络错误返回 `Ok(None)` 且不改账本。
pub fn record_from_submit(
    workspace: &Path,
    meta: &SubmitMeta,
    body: &Value,
) -> Result<Option<SolvedEntry>> {
    let verdict = verdict_from_response(body);
    if !verdict.is_pass() {
        return Ok(None);
    }
    let summary = summarize_submit_response(body);
    let at = now();
    let score = summary
        .get("score")
        .and_then(Value::as_u64)
        .or(meta.score_hint);
    let solver = normalize_solver(&meta.solver);
    let entry = SolvedEntry {
        contest: meta.contest.clone(),
        task_id: meta.task_id.clone(),
        task: meta.task_id.clone(),
        checkpoint_id: meta.checkpoint_id.clone(),
        title: meta.title.clone(),
        category: meta.category.clone(),
        score,
        flag: meta.flag.clone(),
        solver: solver.clone(),
        source: solver,
        verified: true,
        is_duplicate: Some(verdict.is_duplicate()),
        verified_at: Some(at),
        solved_at: Some(at),
        updated_ms: at,
        pending: false,
        submit_url: meta.submit_url.clone(),
        submit_response: Some(summary),
        blood: meta.blood.clone(),
        last_error: None,
        verify_attempts: 0,
        last_attempt_ms: 0,
        line_hash: None,
        evidence: meta.evidence.clone(),
    };
    record_solved(workspace, entry).map(Some)
}

// ---------------------------------------------------------------------------
// 平台答题页地址与分值提示
// ---------------------------------------------------------------------------

fn split_origin(url: &str) -> Option<(&str, &str)> {
    let scheme_end = url.find("://")? + 3;
    let rest = &url[scheme_end..];
    let slash = rest.find('/').unwrap_or(rest.len());
    Some((&url[..scheme_end + slash], &rest[slash..]))
}

fn submit_url_from_race(raw: &str) -> Option<String> {
    let trimmed = raw.trim().split(['?', '#']).next()?.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("/contest/flag/") && trimmed.contains("://") {
        return Some(trimmed.to_string());
    }
    let (origin, rest) = split_origin(trimmed)?;
    let marker = "/race/";
    let idx = rest.find(marker)?;
    let rid = rest[idx + marker.len()..].split('/').next().unwrap_or("");
    if rid.is_empty() {
        return None;
    }
    Some(format!(
        "{origin}/saas/contest/web/contest/flag/{rid}/ContestPage"
    ))
}

/// 根据平台地址/上游比赛接口地址推导答题页 URL：
/// `https://ccb.xctf.org.cn/api/ct/web/jeopardy_race/race/{rid}` →
/// `https://ccb.xctf.org.cn/saas/contest/web/contest/flag/{rid}/ContestPage`。
pub fn derive_submit_url(base: &str, race_url: &str) -> Option<String> {
    for raw in [race_url, base] {
        if raw.trim().is_empty() {
            continue;
        }
        if let Some(url) = submit_url_from_race(raw) {
            return Some(url);
        }
    }
    None
}

fn platform_state_value(contest: &str, external_id: &str) -> Option<Value> {
    if !valid_id(contest) || external_id.trim().is_empty() {
        return None;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    let path = layout
        .settings_dir()
        .join("platform")
        .join(format!("state-{contest}.json"));
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("tasks")?
        .get(external_id.trim().to_ascii_lowercase())
        .cloned()
}

/// 从本机平台状态文件读取题目分值（找不到返回 None，不阻断提交）。
pub fn platform_score_hint(contest: &str, external_id: &str) -> Option<u64> {
    platform_state_value(contest, external_id)?
        .get("value")?
        .as_u64()
}

/// 从本机平台状态文件读取平台侧 checkpoint 编号（缺省回落 external_id）。
pub fn platform_checkpoint_hint(contest: &str, external_id: &str) -> String {
    platform_state_value(contest, external_id)
        .and_then(|v| {
            v.get("checkpoint_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| external_id.to_string())
}

// ---------------------------------------------------------------------------
// 派题提示的内置知识库参考与联网检索指引
// ---------------------------------------------------------------------------

fn compact(text: &str, max: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= max {
        joined
    } else {
        let mut out: String = joined.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn field_text(row: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = row.get(*key).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn knowledge_hits(data: &Value, limit: usize) -> Vec<(String, String)> {
    if data.get("available").and_then(Value::as_bool) == Some(false) {
        return vec![];
    }
    let rows = data
        .as_array()
        .or_else(|| data.get("results").and_then(Value::as_array))
        .or_else(|| data.get("hits").and_then(Value::as_array))
        .or_else(|| data.get("items").and_then(Value::as_array))
        .or_else(|| data.get("nodes").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    let mut out: Vec<(String, String)> = Vec::new();
    for row in rows {
        if out.len() >= limit {
            break;
        }
        let title = field_text(&row, &["title", "name", "node_id", "id"]);
        let summary = field_text(
            &row,
            &[
                "summary",
                "snippet",
                "excerpt",
                "scope",
                "explanation",
                "description",
                "content",
                "text",
            ],
        );
        let (title, summary) = match (title, summary) {
            (Some(t), Some(s)) => (t, s),
            (Some(t), None) => (t.clone(), t),
            (None, Some(s)) => {
                let short = compact(&s, 32);
                (short, s)
            }
            (None, None) => continue,
        };
        out.push((
            compact(&title, 60),
            compact(&summary, KNOWLEDGE_SUMMARY_MAX),
        ));
    }
    out
}

/// 构造「内置知识库参考」段（命中的 top N 标题+摘要，每段 ≤300 字）。
/// 知识库不可用、无命中或查询为空时返回 None，调用方应静默跳过、不阻断派题。
pub fn knowledge_reference(layout: &Layout, query: &str, limit: usize) -> Option<String> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return None;
    }
    let data = crate::knowledge::search(layout, query, "", limit).ok()?;
    let hits = knowledge_hits(&data, limit);
    if hits.is_empty() {
        return None;
    }
    let mut out = String::new();
    out.push_str("## 内置知识库参考\n\n");
    for (i, (title, summary)) in hits.iter().enumerate() {
        out.push_str(&format!("{}. {}：{}\n", i + 1, title, summary));
    }
    out.push_str(
        "\n（以上为内置知识库自动检索摘要，仅供参考，请以实际题面为准；如当前环境提供 knowledge_search / web_search 工具，可继续检索求证。）\n",
    );
    Some(out)
}

/// 联网检索指引：BTFLy 容器/Pi 可能没有内置搜索工具，但可用 curl 访问外网。
pub fn search_guidance() -> String {
    let mut out = String::new();
    out.push_str("## 联网检索指引\n\n");
    out.push_str("- 本机/容器已带 `curl` 且可联网：可用 `curl -sL 'https://www.bing.com/search?format=rss&q=<urlencode 关键词>'` 取回搜索结果（RSS），或直接 `curl -sL '<页面 URL>'` 读取官方文档、题解/WriteUp 与源码仓库。\n");
    out.push_str("- 优先查官方文档与公开 WriteUp；控制频率，不要用搜索或请求轰炸赛事平台，也不要直接向平台提交 flag（结果交回中控台统一提交）。\n");
    out.push_str("- 如当前环境提供 knowledge_search / web_search 工具，也可直接调用；内置知识库摘要见上（若有）。\n");
    out
}

/// 把「内置知识库参考」（若有命中）+「联网检索指引」附到已有题面/描述之后（去重，不重复追加）。
pub fn with_prompt_reference(base: &str, layout: &Layout, query: &str) -> String {
    let mut out = base.trim_end().to_string();
    if let Some(kb) =
        knowledge_reference(layout, query, 3).filter(|_| !out.contains("内置知识库参考"))
    {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&kb);
    }
    if !out.contains("联网检索指引") {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&search_guidance());
    }
    out
}

/// 派题提示参考段（知识库命中 + 联网检索指引），KB 不可用时仍返回联网检索指引。
pub fn prompt_reference(layout: &Layout, query: &str) -> String {
    with_prompt_reference("", layout, query)
}

// ---------------------------------------------------------------------------
// local-request: solved-list
// ---------------------------------------------------------------------------

fn last_contest_of(layout: &Layout) -> Option<String> {
    let path = layout.data_root().join("settings").join("preferences.json");
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    if value.get("schema").and_then(Value::as_str) != Some("ccb-preferences/1") {
        return None;
    }
    let contest = value
        .get("last_contest")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if contest.is_empty() || !valid_id(&contest) {
        None
    } else {
        Some(contest)
    }
}

fn workspace_of(layout: &Layout) -> Option<PathBuf> {
    crate::storage::configured_workspace(layout)
        .filter(|p| p.join(".ccb").try_exists().unwrap_or(false))
}

/// 本机 `local-request` 入口（`solved-list`，无参数）。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    match op {
        "solved-list" => {
            if !args.is_empty() {
                return Err("solved-list 不接受参数".into());
            }
            let exe = std::env::current_exe().unwrap_or_default();
            let layout = Layout::resolve(&exe);
            let Some(workspace) = workspace_of(&layout) else {
                return Ok(json!({"entries": [], "count": 0, "workspace": null}));
            };
            let contest = last_contest_of(&layout);
            let value = match contest.as_deref() {
                Some(c) => list_for_contest(&workspace, c)?,
                None => list(&workspace)?,
            };
            Ok(value)
        }
        other => Err(format!("未知的已解出账本操作：{other}").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-solved-{tag}-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entry(contest: &str, task: &str, flag: &str, verified: bool) -> SolvedEntry {
        SolvedEntry {
            contest: contest.into(),
            task_id: task.into(),
            task: task.into(),
            checkpoint_id: checkpoint_id_for(task),
            title: format!("题 {task}"),
            category: "Web".into(),
            score: Some(100),
            flag: flag.into(),
            solver: "btfly".into(),
            source: "btfly".into(),
            verified,
            pending: !verified,
            submit_response: Some(json!({"verdict": if verified {"correct"} else {"unknown"}})),
            ..Default::default()
        }
    }

    #[test]
    fn verdict_prefers_is_pass_and_never_treats_duplicate_alone_as_success() {
        let pass = json!({"success": true, "data": {"data": {"is_pass": true, "is_duplicate": false, "score": 100}}});
        assert_eq!(verdict_from_response(&pass), SubmitVerdict::Correct);
        assert!(verdict_from_response(&pass).is_pass());

        let dup =
            json!({"success": true, "data": {"data": {"is_pass": true, "is_duplicate": true}}});
        assert_eq!(verdict_from_response(&dup), SubmitVerdict::AlreadySolved);
        assert!(verdict_from_response(&dup).is_pass());
        assert!(verdict_from_response(&dup).is_duplicate());

        let dup_only = json!({"success": true, "data": {"data": {"is_duplicate": true}}});
        assert_eq!(verdict_from_response(&dup_only), SubmitVerdict::Unknown);
        assert!(!verdict_from_response(&dup_only).is_pass());

        let fail = json!({"success": true, "data": {"data": {"is_pass": false}}});
        assert_eq!(verdict_from_response(&fail), SubmitVerdict::Incorrect);

        assert_eq!(
            verdict_from_response(&json!({"success": true, "data": {"status": "correct"}})),
            SubmitVerdict::Correct
        );
        assert_eq!(
            verdict_from_response(&json!({"success": true, "data": {"status": "already_solved"}})),
            SubmitVerdict::AlreadySolved
        );
        assert_eq!(
            verdict_from_response(&json!({"success": true, "data": {"status": "incorrect"}})),
            SubmitVerdict::Incorrect
        );
        assert_eq!(
            verdict_from_response(&json!({"success": true, "data": {"status": "weird"}})),
            SubmitVerdict::Unknown
        );
        assert_eq!(
            verdict_from_response(&json!({"success": false, "data": {"status": "correct"}})),
            SubmitVerdict::Unknown
        );
    }

    #[test]
    fn summarize_strips_tokens_and_truncates_message() {
        let body = json!({
            "success": true,
            "data": {
                "data": {"is_pass": true, "is_duplicate": false, "score": 250},
                "message": format!("Token secret-abc rejected {}", "x".repeat(400))
            }
        });
        let summary = summarize_submit_response(&body);
        assert_eq!(summary["verdict"], "correct");
        assert_eq!(summary["is_pass"], true);
        assert_eq!(summary["is_duplicate"], false);
        assert_eq!(summary["score"], 250);
        let text = summary["message"].as_str().unwrap();
        assert!(!text.contains("secret-abc"), "{text}");
        assert!(text.chars().count() <= RESPONSE_TEXT_MAX + 1, "{text}");
        assert!(summary.get("token").is_none());
    }

    #[test]
    fn record_dedupes_newest_wins_and_pending_cannot_override_verified() {
        let t = TempDir::new("dedupe");
        let mut first = entry("c", "ctfd-1", "flag{one}", true);
        first.verified_at = Some(100);
        first.solved_at = Some(100);
        record_solved(&t.0, first).unwrap();

        let mut second = entry("c", "ctfd-1", "flag{two}", true);
        second.verified_at = Some(200);
        second.solved_at = Some(200);
        record_solved(&t.0, second).unwrap();

        let pending = entry("c", "ctfd-1", "flag{three}", false);
        let kept = record_solved(&t.0, pending).unwrap();
        assert!(kept.verified);
        assert_eq!(kept.flag, "flag{two}");

        let mut other_pending = entry("c", "ctfd-2", "flag{p2}", false);
        other_pending.verified_at = None;
        other_pending.solved_at = None;
        record_solved(&t.0, other_pending).unwrap();
        let mut other_ok = entry("c", "ctfd-2", "flag{ok2}", true);
        other_ok.verified_at = Some(300);
        other_ok.solved_at = Some(300);
        record_solved(&t.0, other_ok).unwrap();

        let listed = list(&t.0).unwrap();
        assert_eq!(listed["count"], 2, "{listed}");
        let rows = listed["entries"].as_array().unwrap();
        assert_eq!(rows[0]["task_id"], "ctfd-2");
        assert_eq!(rows[0]["flag"], "flag{ok2}");
        assert_eq!(rows[1]["task_id"], "ctfd-1");
        assert_eq!(rows[1]["flag"], "flag{two}");
        assert_eq!(rows[1]["checkpoint_id"], "1");
        assert_eq!(rows[0]["solver"], "btfly");
        assert_eq!(rows[0]["source"], "btfly");

        let mut by_ckpt = entry("c", "ctfd-1", "flag{four}", true);
        by_ckpt.checkpoint_id = "1".into();
        record_solved(&t.0, by_ckpt).unwrap();
        assert_eq!(list(&t.0).unwrap()["count"], 2);
        assert_eq!(lookup(&t.0, "c", "ctfd-1").unwrap().flag, "flag{four}");
    }

    #[test]
    fn list_filters_contest_and_orders_latest_first() {
        let t = TempDir::new("order");
        let mut a = entry("c1", "ctfd-1", "flag{a}", true);
        a.verified_at = Some(10);
        a.solved_at = Some(10);
        record_solved(&t.0, a).unwrap();
        let mut b = entry("c2", "ctfd-2", "flag{b}", true);
        b.verified_at = Some(30);
        b.solved_at = Some(30);
        record_solved(&t.0, b).unwrap();
        let mut c = entry("c1", "ctfd-3", "flag{c}", true);
        c.verified_at = Some(20);
        c.solved_at = Some(20);
        record_solved(&t.0, c).unwrap();

        let all = list(&t.0).unwrap();
        assert_eq!(all["count"], 3);
        let ids: Vec<&str> = all["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["task_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["ctfd-2", "ctfd-3", "ctfd-1"]);

        let only = list_for_contest(&t.0, "c1").unwrap();
        assert_eq!(only["count"], 2);
        let ids: Vec<&str> = only["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["task_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["ctfd-3", "ctfd-1"]);
    }

    #[test]
    fn record_from_submit_requires_explicit_platform_pass() {
        let t = TempDir::new("submit");
        let meta = SubmitMeta {
            contest: "c".into(),
            task_id: "ctfd-9".into(),
            checkpoint_id: "9".into(),
            title: "题九".into(),
            category: "Pwn".into(),
            score_hint: Some(150),
            flag: "flag{ok}".into(),
            solver: "btfly".into(),
            submit_url: Some(
                "https://ccb.xctf.org.cn/saas/contest/web/contest/flag/r/ContestPage".into(),
            ),
            blood: None,
            evidence: Some("platform-submit".into()),
        };
        for body in [
            json!({"success": true, "data": {"data": {"is_pass": false}}}),
            json!({"success": true, "data": {"data": {"is_duplicate": true}}}),
            json!({"success": true, "data": {"status": "unknown"}}),
            json!({"success": false}),
        ] {
            assert!(record_from_submit(&t.0, &meta, &body).unwrap().is_none());
            assert!(!t.0.join(LEDGER_FILE).exists());
        }
        let ok = record_from_submit(
            &t.0,
            &meta,
            &json!({"success": true, "data": {"data": {"is_pass": true, "is_duplicate": false, "score": 200}}}),
        )
        .unwrap()
        .unwrap();
        assert!(ok.verified);
        assert_eq!(ok.flag, "flag{ok}");
        assert_eq!(ok.solver, "btfly");
        assert_eq!(ok.score, Some(200));
        assert_eq!(ok.is_duplicate, Some(false));
        assert_eq!(ok.submit_url.as_deref(), meta.submit_url.as_deref());
        assert_eq!(ok.submit_response.as_ref().unwrap()["verdict"], "correct");
        let listed = list(&t.0).unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["entries"][0]["verified"], true);
    }

    #[test]
    fn derive_submit_url_from_race_and_page_urls() {
        assert_eq!(
            derive_submit_url(
                "http://127.0.0.1:17890",
                "https://ccb.xctf.org.cn/api/ct/web/jeopardy_race/race/abc123"
            )
            .as_deref(),
            Some("https://ccb.xctf.org.cn/saas/contest/web/contest/flag/abc123/ContestPage")
        );
        assert_eq!(
            derive_submit_url(
                "https://ccb.xctf.org.cn/saas/contest/web/contest/flag/abc123/ContestPage",
                ""
            )
            .as_deref(),
            Some("https://ccb.xctf.org.cn/saas/contest/web/contest/flag/abc123/ContestPage")
        );
        assert!(derive_submit_url("http://127.0.0.1:17890", "").is_none());
        assert!(derive_submit_url("", "").is_none());
    }

    #[test]
    fn knowledge_reference_is_silent_when_kb_missing_and_guidance_always_available() {
        let t = TempDir::new("kb");
        let layout = Layout::from_base(&t.0);
        assert!(knowledge_reference(&layout, "任意题面 web sql", 3).is_none());
        assert!(knowledge_reference(&layout, "   ", 3).is_none());

        // 即使知识库不可用，联网检索指引仍然注入；重复调用不重复追加。
        let prompt = with_prompt_reference("# 题目\n\n描述", &layout, "web sql");
        assert!(prompt.contains("## 联网检索指引"), "{prompt}");
        assert!(prompt.contains("curl -sL 'https://www.bing.com/search?format=rss&q="));
        assert!(prompt.contains("不要用搜索或请求轰炸赛事平台"));
        let again = with_prompt_reference(&prompt, &layout, "web sql");
        assert_eq!(again.matches("联网检索指引").count(), 1);
        assert!(!again.contains("内置知识库参考"));

        let data = json!({"available": true, "results": [
            {"id": "p1", "title": "标题一", "summary": "摘".repeat(400)},
            {"id": "p2", "name": "标题二", "snippet": "摘要二"}
        ]});
        let hits = knowledge_hits(&data, 3);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].0, "标题一");
        assert!(hits[0].1.chars().count() <= KNOWLEDGE_SUMMARY_MAX + 1);
        assert_eq!(hits[1].0, "标题二");
        assert!(
            knowledge_hits(&json!({"available": false, "results": [{"title": "x"}]}), 3).is_empty()
        );
    }

    #[test]
    fn corrupt_ledger_is_quarantined_not_silently_lost() {
        let t = TempDir::new("corrupt");
        fs::write(t.0.join(LEDGER_FILE), b"{not json").unwrap();
        assert!(list(&t.0).unwrap_err().to_string().contains("已解出账本"));
        record_solved(&t.0, entry("c", "ctfd-1", "flag{x}", true)).unwrap();
        assert_eq!(list(&t.0).unwrap()["count"], 1);
        let backups = fs::read_dir(&t.0)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".solved-ledger.corrupt-")
            })
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn request_rejects_unknown_ops_and_args() {
        assert!(request("solved-list", &["x".into()]).is_err());
        assert!(request("solved-other", &[]).is_err());
    }
}
