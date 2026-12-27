//! 困难题交接：蜂群自报未解的高难题 → 中控台生成提示词与交接包 → CTF-BTFLy 一类的单题解题方
//! → 回传 flag 与数据 → 中控台统一提交。
//!
//! 交接状态只由任务修订链上的标注推导，不新增并行账本：
//! `Handoff`（提示词已归档）→ `HandoffDispatch`（交接包已写入交接目录）→ `BtflyResult`（已收取回传）
//! → `Receipt{origin: platform-api, handoff}`（平台回执）。其中任一步之前可 `HandoffCancel`。
use super::*;
use ccb_domain::{HandoffStatus, Outcome, ReceiptOrigin, ToolClaim, flag_ok};
use serde_json::Value;
use std::collections::BTreeMap;

const PROMPT_MAX: usize = 64 * 1024;
const RESULT_MAX: u64 = 256 * 1024;
const DATA_MAX: usize = 64 * 1024;
const COPY_ONE: u64 = 2 * 1024 * 1024;
const COPY_ALL: u64 = 16 * 1024 * 1024;
const COPY_COUNT: usize = 32;
const GET_TIMEOUT_MS: u32 = 8_000;
const POST_TIMEOUT_MS: u32 = 15_000;

/// 提交前检查本赛事平台连通性门禁：仅当本机存在该赛事的平台绑定记录时才生效。
/// 旧版未建立绑定的工作区保持原行为；棋/春秋与门禁未通过的绑定暂停提交，避免连接异常时盲投。
fn platform_gate_block(contest: &str) -> Option<String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = ccb_domain::layout::Layout::resolve(&exe);
    let path = layout.settings_dir().join("platform/bindings.json");
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    gate_block_from_json(&value, contest)
}

fn gate_block_from_json(value: &Value, contest: &str) -> Option<String> {
    if value.get("schema").and_then(Value::as_str) != Some("ccb-platform-bindings/1") {
        return None;
    }
    let binding = value.get("bindings")?.get(contest)?;
    let kind = binding.get("kind").and_then(Value::as_str).unwrap_or("");
    let paused = binding
        .get("paused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let gate = binding
        .get("gate")
        .and_then(Value::as_object)
        .and_then(|g| g.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("unchecked");
    if kind == "chunqiu" {
        return Some(
            "春秋平台适配尚未实机验证，已暂停平台提交；请等待验证完成或切换 CTFd。".into(),
        );
    }
    if paused || gate != "ok" {
        let reason = binding
            .get("pause_reason")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("平台连通性自检未通过");
        return Some(format!(
            "平台连通性门禁未通过（{reason}），已暂停提交；请先在「平台与派发」完成自检。"
        ));
    }
    None
}

fn token_source_of(handoff_exists: bool, platform_exists: bool) -> &'static str {
    if handoff_exists {
        "handoff"
    } else if platform_exists {
        "platform"
    } else {
        "none"
    }
}

fn ready_missing(
    cfg: Option<&Config>,
    bridge_ok: bool,
    platform_ok: bool,
    token_source: &str,
) -> Vec<String> {
    let mut missing = vec![];
    match cfg {
        Some(_) => {
            if !bridge_ok {
                missing.push("交接目录不可用（需工作区外本机目录）".to_string());
            }
            if !platform_ok {
                missing.push("平台地址不合法（需 http(s) 地址）".to_string());
            }
        }
        None => {
            missing.push("未配置交接目录".to_string());
            missing.push("未配置平台地址".to_string());
        }
    }
    if token_source == "none" {
        missing.push("未保存平台令牌（可复用平台配置令牌）".to_string());
    }
    missing
}

fn timeout_due_at(cfg: Option<&Config>, started_ms: Option<u64>, now_ms: u64) -> bool {
    cfg.is_some_and(|cfg| {
        cfg.timeout_minutes > 0
            && started_ms.is_some_and(|start| {
                now_ms >= start.saturating_add(cfg.timeout_minutes.saturating_mul(60_000))
            })
    })
}

fn retry_allowed(
    last: Option<&HandoffRow>,
    cfg: &Config,
    now_ms: u64,
    failed_returns: u32,
) -> bool {
    last.is_some_and(|r| {
        r.state == "returned"
            && r.status != Some(HandoffStatus::Solved)
            && (cfg.retry_backoff_seconds == 0
                || now_ms
                    >= r.updated_ms
                        .saturating_add(cfg.retry_backoff_seconds.saturating_mul(1000)))
    }) && failed_returns > 0
        && failed_returns <= cfg.retry_max
}

/// 当前赛事占用 BTFLy 槽位的活跃交接统计。
/// 最近交接单为 queued（待投递）或 dispatched（已投递待回传）时占用一个槽位；
/// returned / submitted / cancelled 不占用，槽位可被下一题补齐。
#[derive(Default, Clone, Copy, Debug)]
struct SlotStats {
    occupied: usize,
    queued: usize,
    dispatched: usize,
    returned: usize,
}

impl SlotStats {
    fn record(&mut self, state: &str) {
        match state {
            "queued" => self.queued += 1,
            "dispatched" => self.dispatched += 1,
            "returned" => self.returned += 1,
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.occupied = self.queued + self.dispatched;
    }
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub bridge: String,
    pub platform: String,
    #[serde(default = "default_true")]
    pub auto: bool,
    #[serde(default = "default_true")]
    pub auto_start_btfly: bool,
    #[serde(default)]
    pub timeout_minutes: u64,
    #[serde(default)]
    pub retry_max: u32,
    #[serde(default)]
    pub retry_backoff_seconds: u64,
    #[serde(default)]
    pub event_revision: u64,
    /// 缺省 0 视为旧版配置（第 9 条一次性迁移为默认开启）；新保存写 2。
    #[serde(default)]
    pub defaults_version: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub(crate) struct HandoffRow {
    pub id: String,
    pub reason: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<HandoffStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    pub prompt_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_revision: Option<u64>,
    pub updated_ms: u64,
}

#[derive(Deserialize)]
struct SolverResult {
    handoff: String,
    #[serde(default)]
    contest: Option<String>,
    #[serde(default)]
    task: Option<String>,
    status: HandoffStatus,
    #[serde(default)]
    flag: Option<String>,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    solver: Option<String>,
}

/// 按 id 归并任务修订链上的交接标注；同一 id 后出现的标注覆盖前一步。
pub(crate) fn states(b: &Bundle) -> Vec<HandoffRow> {
    let mut map: BTreeMap<String, HandoffRow> = BTreeMap::new();
    for r in &b.records {
        match &r.annotation {
            Some(Annotation::Handoff { id, reason }) => {
                map.insert(
                    id.clone(),
                    HandoffRow {
                        id: id.clone(),
                        reason: reason.clone(),
                        state: "queued".into(),
                        prompt_revision: r.revision,
                        updated_ms: r.saved_ms,
                        ..Default::default()
                    },
                );
            }
            Some(Annotation::HandoffDispatch { id, dir }) => {
                if let Some(row) = map.get_mut(id) {
                    row.state = "dispatched".into();
                    row.dir = Some(dir.clone());
                    row.dispatch_revision = Some(r.revision);
                    row.updated_ms = r.saved_ms;
                }
            }
            Some(Annotation::BtflyResult { id, status, flag }) => {
                if let Some(row) = map.get_mut(id) {
                    row.state = "returned".into();
                    row.status = Some(*status);
                    row.flag = flag.clone();
                    row.result_revision = Some(r.revision);
                    row.updated_ms = r.saved_ms;
                }
            }
            Some(Annotation::Receipt {
                handoff: Some(id),
                outcome,
                origin: Some(ReceiptOrigin::PlatformApi),
                ..
            }) => {
                if let Some(row) = map.get_mut(id) {
                    row.state = "submitted".into();
                    row.outcome = Some(*outcome);
                    row.submit_revision = Some(r.revision);
                    row.updated_ms = r.saved_ms;
                }
            }
            Some(Annotation::HandoffCancel { id, .. }) => {
                if let Some(row) = map.get_mut(id) {
                    row.state = "cancelled".into();
                    row.updated_ms = r.saved_ms;
                }
            }
            _ => {}
        }
    }
    map.into_values().collect()
}

/// 供快照使用的最小交接摘要：取编号最大（最近一次）的交接单。
pub(crate) fn latest(b: &Bundle) -> Option<serde_json::Value> {
    let rows = states(b);
    let last = rows.last()?;
    serde_json::to_value(last).ok()
}

fn next_id(rows: &[HandoffRow]) -> String {
    let max = rows
        .iter()
        .filter_map(|r| r.id.strip_prefix('h').and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    format!("h{:04}", max + 1)
}

fn op_key(parts: &[&str]) -> String {
    format!("ha-{}", &digest(parts.join("|").as_bytes())[..20])
}

fn reason_label(reason: &str) -> &str {
    match reason {
        "swarm-unresolved" => "蜂群自报未解决（高难题）",
        "timeout-unresolved" => "开赛超时仍未解出",
        "manual" => "人工发起",
        other => other,
    }
}

fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(72)
        .collect();
    if cleaned.trim_matches('.').is_empty() {
        "attachment".into()
    } else {
        cleaned
    }
}

/// 平台未解信号：题内最后一条蜂群工具自报为「自报未解决」。
pub(crate) fn swarm_unresolved(b: &Bundle) -> bool {
    b.records
        .iter()
        .rev()
        .find_map(|r| match &r.annotation {
            Some(Annotation::ToolReport {
                origin: Source::Swarm,
                claim,
                ..
            }) => Some(*claim == ToolClaim::Unresolved),
            _ => None,
        })
        .unwrap_or(false)
}

fn answered(b: &Bundle) -> bool {
    b.records.iter().any(|r| {
        matches!(
            r.annotation,
            Some(Annotation::Receipt { outcome, .. })
                if matches!(outcome, Outcome::Correct | Outcome::AlreadySolved)
        )
    })
}

fn review_label(b: &Bundle) -> &'static str {
    b.records
        .iter()
        .rev()
        .find_map(|r| match &r.annotation {
            Some(Annotation::Review { state }) => Some(state.label()),
            _ => None,
        })
        .unwrap_or("未登记")
}

fn knowledge_query(b: &Bundle) -> String {
    format!("{} {}", b.task.title, b.task.category)
}

/// 取本题已归档题面/说明记录的前段文字，用作知识库检索词的一部分（读不到则空）。
fn prompt_snippet(b: &Bundle, base: &std::path::Path) -> String {
    let mut out = String::new();
    for r in &b.records {
        if b.withdrawn(r.revision) {
            continue;
        }
        if !matches!(r.source, Source::Attachment | Source::Note) {
            continue;
        }
        let name = r.filename.to_lowercase();
        let looks_prompt = name.contains("prompt")
            || name.contains("readme")
            || name.contains("题面")
            || name.contains("description")
            || name.contains("challenge");
        if !looks_prompt {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(base.join(r.path())) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let snippet: String = trimmed.chars().take(500).collect();
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(snippet.trim());
        if out.chars().count() >= 800 {
            break;
        }
    }
    out
}

/// 派题提示参考：内置知识库命中摘要（若有）+ 联网检索指引（始终附加）。
/// 检索词 = 标题 + 分类（+ 已归档题面片段，若可读）。
fn prompt_reference_for(b: &Bundle, base: &std::path::Path) -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = ccb_domain::layout::Layout::resolve(&exe);
    let mut query = knowledge_query(b);
    let snippet = prompt_snippet(b, base);
    if !snippet.is_empty() {
        query.push(' ');
        query.push_str(&snippet);
    }
    crate::solved::prompt_reference(&layout, &query)
}

fn prompt_text(
    b: &Bundle,
    id: &str,
    reason: &str,
    at: u64,
    outbox: &str,
    copied: &[serde_json::Value],
    reference: &str,
) -> String {
    let mut text = String::new();
    let contest = &b.task.contest;
    let task = &b.task.id;
    text.push_str(&format!("# 困难题交接单 {id}\n\n"));
    text.push_str(&format!("- 赛事：{contest}\n"));
    text.push_str(&format!("- 题号：{task}\n"));
    text.push_str(&format!("- 题名：{}\n", b.task.title));
    text.push_str(&format!("- 分类：{}\n", b.task.category));
    text.push_str(&format!(
        "- 交接原因：{}（{reason}）\n",
        reason_label(reason)
    ));
    text.push_str(&format!("- 交接单生成时间（Unix 毫秒）：{at}\n\n"));

    text.push_str("## 一、蜂群尝试情况\n\n");
    text.push_str(&format!("- 当前复核状态：{}\n", review_label(b)));
    let reports: Vec<_> = b
        .records
        .iter()
        .filter_map(|r| match &r.annotation {
            Some(Annotation::ToolReport {
                origin,
                run,
                stage,
                claim,
            }) => Some((r.revision, origin, run, stage, claim)),
            _ => None,
        })
        .collect();
    if reports.is_empty() {
        text.push_str("- 尚无工具自报记录。\n");
    } else {
        text.push_str(&format!("- 工具自报共 {} 条：\n", reports.len()));
        for (rev, origin, run, stage, claim) in reports {
            let who = match origin {
                Source::Swarm => "蜂群",
                Source::Btfly => "BTFly",
                _ => "工具",
            };
            text.push_str(&format!(
                "  - {who} · 运行 {run} · 阶段 {stage} · {} · 归档 r{rev}\n",
                claim.label()
            ));
        }
    }
    text.push('\n');

    text.push_str("## 二、归档材料\n\n");
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &b.records {
        if r.source == Source::Attachment {
            *counts.entry(Source::Attachment.folder()).or_default() += 1;
        } else if matches!(r.annotation, Some(Annotation::Log { .. })) {
            *counts.entry("日志区块").or_default() += 1;
        } else if r.source != Source::Usage && r.source != Source::Video {
            *counts.entry(r.source.folder()).or_default() += 1;
        }
    }
    let summary: Vec<String> = counts.iter().map(|(k, n)| format!("{k} {n} 份")).collect();
    text.push_str(&format!(
        "- {}\n",
        if summary.is_empty() {
            "暂无归档材料".into()
        } else {
            summary.join("，")
        }
    ));
    if copied.is_empty() {
        text.push_str("- 本次没有可复制进交接包的题面与附件。\n");
    } else {
        text.push_str(&format!(
            "- 已复制 {} 份题面与附件到交接包 files/：\n",
            copied.len()
        ));
        for f in copied {
            text.push_str(&format!(
                "  - `files/{}` ← {}（归档 r{}，{} 字节，SHA-256 {}）\n",
                f["name"].as_str().unwrap_or_default(),
                f["filename"].as_str().unwrap_or_default(),
                f["revision"].as_u64().unwrap_or_default(),
                f["size"].as_u64().unwrap_or_default(),
                f["sha256"].as_str().unwrap_or_default()
            ));
        }
    }
    text.push_str("\n## 三、你的任务\n\n");
    text.push_str("1. 只处理本题，在本机隔离环境中完成解题；不要访问赛事平台、不要提交 flag、不要改动其它题目档案。\n");
    text.push_str(&format!(
        "2. 解题完成后把结果写入这个文件（UTF-8 JSON，不要加 BOM）：\n\n   {outbox}\n\n"
    ));
    text.push_str("3. 结果文件格式：\n\n```json\n{\n");
    text.push_str(&format!("  \"handoff\": \"{id}\",\n"));
    text.push_str(&format!("  \"contest\": \"{contest}\",\n"));
    text.push_str(&format!("  \"task\": \"{task}\",\n"));
    text.push_str("  \"status\": \"solved\",\n  \"flag\": \"flag{...}\",\n  \"data\": \"解题要点、关键步骤与产物说明（可选，不超过 64 KiB）\",\n  \"solver\": \"CTF-BTFLy\"\n}\n```\n\n");
    text.push_str("   status 只能是 solved / unsolved / error；solved 必须带 flag；flag 原样填写、不要加空白或换行。\n");
    text.push_str("4. 只写入一次。中控台会校验回传、归档为 BTFly 记录，并统一向平台提交；请不要重复写或改动已交付的结果文件。\n\n");
    text.push_str("## 四、边界\n\n- 交接单不包含赛事账号、令牌或平台密码。\n- 需要原题文件的补充说明时，以本交接单列出的归档路径为准。\n");
    // 内置知识库参考 + 联网检索指引附在末尾：不挤占题面与任务说明的 4000 字窗口；
    // 派发时若被截断，read_package 会在描述末尾重新补齐。
    if !reference.trim().is_empty() {
        text.push('\n');
        text.push_str(reference.trim());
        text.push('\n');
    }
    text
}

fn plain(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s)
}

fn outbox_path(bridge: &Path, c: &str, t: &str, id: &str) -> PathBuf {
    bridge.join("outbox").join(format!("{c}-{t}-{id}.json"))
}

/// 交接包只带题面与附件的小文件副本；其它来源与超限附件只列在提示词里。
fn select_attachments(b: &Bundle) -> Vec<&Record> {
    let mut picked = vec![];
    let mut total = 0u64;
    for r in &b.records {
        if r.source != Source::Attachment || b.withdrawn(r.revision) {
            continue;
        }
        if picked.len() >= COPY_COUNT || r.size > COPY_ONE || total + r.size > COPY_ALL {
            continue;
        }
        total += r.size;
        picked.push(r);
    }
    picked
}

fn copied_meta(p: &Path, picked: &[&Record]) -> Vec<serde_json::Value> {
    picked
        .iter()
        .map(|r| {
            serde_json::json!({
                "name": format!("r{:08}-{}", r.revision, safe_name(&r.filename)),
                "filename": r.filename,
                "revision": r.revision,
                "sha256": r.sha256,
                "size": r.size,
                "archive_path": p.join(r.path()).to_string_lossy(),
            })
        })
        .collect()
}

impl Archive {
    pub(crate) fn handoff_conf(&self, c: &str) -> Result<Option<Config>> {
        let meta = ledger::summary(&self.base(c))?;
        let Some(v) = meta.get("handoff_config").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let mut cfg: Config = serde_json::from_value(v.clone())?;
        // 旧版配置（无 defaults_version）一次性按「交接默认开启」生效；用户之后显式关闭会写入 v2 配置。
        if cfg.defaults_version < 2 {
            cfg.auto = true;
            cfg.auto_start_btfly = true;
            cfg.defaults_version = 2;
        }
        Ok(Some(cfg))
    }

    fn bridge_dir(&self, bridge: &str) -> Result<PathBuf> {
        require(ledger::bridge_path_ok(bridge), "交接目录必须是本机绝对路径")?;
        fs::create_dir_all(bridge)?;
        let dir = fs::canonicalize(bridge)?;
        local(&dir)?;
        let root = fs::canonicalize(&self.root)?;
        require(!dir.starts_with(&root), "交接目录必须在工作区之外")?;
        Ok(dir)
    }

    /// 配置交接目录、平台地址与是否自动值守。三者写入赛事事件账，可随时改。
    pub fn handoff_config(
        &self,
        c: &str,
        bridge: &str,
        platform: &str,
        auto: &str,
        key: &str,
        expected: u64,
    ) -> Result<Value> {
        self.handoff_config_opts(c, bridge, platform, auto, "{}", key, expected)
    }

    /// 7 参扩展配置：extra 为 JSON（auto_start_btfly / timeout_minutes / retry_max / retry_backoff_seconds）。
    #[allow(clippy::too_many_arguments)]
    pub fn handoff_config_opts(
        &self,
        c: &str,
        bridge: &str,
        platform: &str,
        auto: &str,
        extra: &str,
        key: &str,
        expected: u64,
    ) -> Result<Value> {
        let auto = match auto {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return Err("自动值守只能是 true 或 false".into()),
        };
        let options: ledger::HandoffOptions = if extra.trim().is_empty() {
            // 新选项默认开启自动启动 BTFLy，保证交接可以自动跑。
            ledger::HandoffOptions {
                auto_start_btfly: true,
                ..Default::default()
            }
        } else {
            let raw: Value = serde_json::from_str(extra)
                .map_err(|_| "交接高级选项格式错误（仅支持 auto_start_btfly/timeout_minutes/retry_max/retry_backoff_seconds）")?;
            let mut parsed: ledger::HandoffOptions = serde_json::from_value(raw.clone())
                .map_err(|_| "交接高级选项格式错误（仅支持 auto_start_btfly/timeout_minutes/retry_max/retry_backoff_seconds）")?;
            if raw.get("auto_start_btfly").is_none() {
                parsed.auto_start_btfly = true;
            }
            parsed
        };
        options.validate()?;
        require(
            ledger::platform_url(platform),
            "平台地址需为 http(s) 地址，且不含凭据或查询串",
        )?;
        self.bridge_dir(bridge)?;
        self.handoff_config_event(
            c,
            bridge.to_owned(),
            platform.trim_end_matches('/').to_owned(),
            auto,
            options,
            key,
            expected,
        )
    }

    fn prompt_record<'a>(&self, b: &'a Bundle, id: &str) -> Option<&'a Record> {
        b.records
            .iter()
            .find(|r| matches!(&r.annotation, Some(Annotation::Handoff { id: x, .. }) if x == id))
    }

    /// 生成一份交接提示词并归档，返回修订记录。此时交接状态为 queued，尚未写入交接目录。
    pub fn handoff_create(
        &self,
        c: &str,
        t: &str,
        reason: &str,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        require(valid_id(reason), "交接原因无效")?;
        let (p, b) = self.prepare_commit(c, t)?;
        if let Some(r) = b.records.iter().find(|r| r.key == key) {
            require(
                matches!(&r.annotation, Some(Annotation::Handoff { .. })),
                "CONFLICT 同键不同请求",
            )?;
            require(expected + 1 == r.revision, "CONFLICT 同键不同请求")?;
            return Ok(r.clone());
        }
        let rows = states(&b);
        if let Some(last) = rows.last() {
            let retryable = last.state == "returned" && last.status != Some(HandoffStatus::Solved);
            require(
                matches!(last.state.as_str(), "submitted" | "cancelled") || retryable,
                &format!("该题已有进行中的交接单 {}", last.id),
            )?;
        }
        let id = next_id(&rows);
        let cfg = self.handoff_conf(c)?;
        let outbox = match &cfg {
            Some(cfg) => outbox_path(&self.bridge_dir(&cfg.bridge)?, c, t, &id)
                .to_string_lossy()
                .into_owned(),
            None => format!("<交接目录>/outbox/{c}-{t}-{id}.json"),
        };
        let at = now();
        let picked = select_attachments(&b);
        let copied = copied_meta(&p, &picked);
        let reference = prompt_reference_for(&b, &p);
        let text = prompt_text(&b, &id, reason, at, &outbox, &copied, &reference);
        require(text.len() <= PROMPT_MAX, "交接提示词超出长度上限")?;
        self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Note,
                Some(Annotation::Handoff {
                    id: id.clone(),
                    reason: reason.to_owned(),
                }),
            ),
            Material::Inline(format!("交接提示词-{id}.md"), text.into_bytes()),
            key,
            expected,
        )
    }

    /// 把提示词、附件副本与交接说明写进交接目录的 inbox，并归档投递记录。
    pub fn handoff_dispatch(&self, c: &str, t: &str, key: &str, expected: u64) -> Result<Record> {
        let (p, b) = self.prepare_commit(c, t)?;
        if let Some(r) = b.records.iter().find(|r| r.key == key) {
            require(
                matches!(&r.annotation, Some(Annotation::HandoffDispatch { .. })),
                "CONFLICT 同键不同请求",
            )?;
            require(expected + 1 == r.revision, "CONFLICT 同键不同请求")?;
            return Ok(r.clone());
        }
        let cfg = self.handoff_conf(c)?.ok_or("尚未配置交接目录与平台地址")?;
        let bridge = self.bridge_dir(&cfg.bridge)?;
        let rows = states(&b);
        let last = rows.last().ok_or("该题还没有交接单")?;
        require(last.state == "queued", "只有待投递的交接单可以投递")?;
        let id = last.id.as_str();
        let prompt = self.prompt_record(&b, id).ok_or("交接提示词记录缺失")?;
        let prompt_bytes = fs::read(p.join(prompt.path()))?;
        require(prompt_bytes.len() <= PROMPT_MAX, "交接提示词超出长度上限")?;
        let inbox = bridge.join("inbox").join(c).join(t).join(id);
        require(!inbox.try_exists()?, "交接包已存在，不覆盖")?;
        fs::create_dir_all(bridge.join("outbox"))?;
        let staging = bridge
            .join("inbox")
            .join(format!(".{c}-{t}-{id}.partial-{}", std::process::id()));
        if staging.try_exists()? {
            fs::remove_dir_all(&staging)?;
        }
        fs::create_dir_all(staging.join("files"))?;

        let picked = select_attachments(&b);
        let copied = copied_meta(&p, &picked);
        for r in &picked {
            let name = format!("r{:08}-{}", r.revision, safe_name(&r.filename));
            let bytes = fs::read(p.join(r.path()))?;
            require(
                digest(&bytes) == r.sha256 && bytes.len() as u64 == r.size,
                "归档附件与其摘要不一致",
            )?;
            write_new(&staging.join("files").join(&name), &bytes)?;
        }
        let outbox = outbox_path(&bridge, c, t, id);
        let manifest = serde_json::json!({
            "format": 1,
            "handoff": id,
            "contest": c,
            "task": t,
            "title": b.task.title,
            "category": b.task.category,
            "created_ms": now(),
            "prompt": "prompt.md",
            "prompt_sha256": digest(&prompt_bytes),
            "prompt_revision": prompt.revision,
            "files": copied,
            "outbox": plain(&outbox),
            "archive": plain(&p),
            "reply": {"format": "json", "fields": ["handoff", "contest", "task", "status", "flag", "data", "solver"]},
        });
        write_new(&staging.join("prompt.md"), &prompt_bytes)?;
        store_json(&staging.join("handoff.json"), &manifest)?;
        write_new(
            &staging.join("READY"),
            digest(&serde_json::to_vec(&manifest)?).as_bytes(),
        )?;
        if let Some(parent) = inbox.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&staging, &inbox)?;

        let body = serde_json::json!({
            "handoff": id,
            "dir": plain(&inbox),
            "outbox": plain(&outbox),
            "prompt_sha256": digest(&prompt_bytes),
            "files": copied.iter().map(|f| serde_json::json!({"name": f["name"], "sha256": f["sha256"], "size": f["size"]})).collect::<Vec<_>>(),
        });
        self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Note,
                Some(Annotation::HandoffDispatch {
                    id: id.to_owned(),
                    dir: plain(&inbox),
                }),
            ),
            Material::Inline(
                format!("交接投递-{id}.json"),
                serde_json::to_vec_pretty(&body)?,
            ),
            key,
            expected,
        )
    }

    /// 读取交接目录 outbox 的回传结果并归档为 BTFly 记录；状态由 dispatched 变为 returned。
    pub fn handoff_collect(&self, c: &str, t: &str, key: &str, expected: u64) -> Result<Record> {
        let (p, b) = self.prepare_commit(c, t)?;
        if let Some(r) = b.records.iter().find(|r| r.key == key) {
            require(
                matches!(&r.annotation, Some(Annotation::BtflyResult { .. })),
                "CONFLICT 同键不同请求",
            )?;
            require(expected + 1 == r.revision, "CONFLICT 同键不同请求")?;
            return Ok(r.clone());
        }
        let cfg = self.handoff_conf(c)?.ok_or("尚未配置交接目录与平台地址")?;
        let bridge = self.bridge_dir(&cfg.bridge)?;
        let rows = states(&b);
        let last = rows.last().ok_or("该题还没有交接单")?;
        require(last.state == "dispatched", "只有已投递的交接单可以收取回传")?;
        let id = last.id.clone();
        let path = outbox_path(&bridge, c, t, &id);
        require(path.try_exists()?, "交接目录里还没有回传文件")?;
        local(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        require(
            meta.is_file() && meta.len() <= RESULT_MAX,
            "回传文件过大或不是常规文件",
        )?;
        let bytes = fs::read(&path)?;
        let result: SolverResult =
            serde_json::from_slice(&bytes).map_err(|_| "回传文件不是约定的 JSON")?;
        require(
            result.handoff == id,
            "回传文件的交接单编号与当前交接单不一致",
        )?;
        if let Some(v) = &result.contest {
            require(v == c, "回传文件的赛事编号不一致")?;
        }
        if let Some(v) = &result.task {
            require(v == t, "回传文件的题号不一致")?;
        }
        if let Some(v) = &result.data {
            require(v.len() <= DATA_MAX, "回传 data 超出 64 KiB 上限")?;
        }
        if let Some(v) = &result.solver {
            require(
                v.len() <= 64 && !v.chars().any(char::is_control),
                "回传 solver 字段不合法",
            )?;
        }
        if let Some(v) = &result.flag {
            require(flag_ok(v), "回传 flag 含有空白或控制字符")?;
        }
        require(
            matches!(result.status, HandoffStatus::Solved) == result.flag.is_some(),
            "solved 必须带 flag，其它状态不能带 flag",
        )?;
        let _ = p;
        self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Btfly,
                Some(Annotation::BtflyResult {
                    id: id.clone(),
                    status: result.status,
                    flag: result.flag.clone(),
                }),
            ),
            Material::Inline(format!("交接回传-{id}.json"), bytes),
            key,
            expected,
        )
    }

    /// 用回传的 flag 向平台提交一次，并把平台原始响应归档为回执。
    pub fn handoff_submit(
        &self,
        c: &str,
        t: &str,
        token: &str,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        let (p, b) = self.prepare_commit(c, t)?;
        if let Some(r) = b.records.iter().find(|r| r.key == key) {
            require(
                matches!(
                    &r.annotation,
                    Some(Annotation::Receipt {
                        origin: Some(ReceiptOrigin::PlatformApi),
                        ..
                    })
                ),
                "CONFLICT 同键不同请求",
            )?;
            require(expected + 1 == r.revision, "CONFLICT 同键不同请求")?;
            return Ok(r.clone());
        }
        let cfg = self.handoff_conf(c)?.ok_or("尚未配置平台地址")?;
        let rows = states(&b);
        let last = rows.last().ok_or("该题还没有交接单")?;
        require(last.state == "returned", "只有已收到回传的交接单可以提交")?;
        require(
            last.status == Some(HandoffStatus::Solved),
            "回传不是「已解出」，不向平台提交",
        )?;
        let flag = last.flag.clone().ok_or("回传缺少 flag")?;
        let id = last.id.clone();
        if let Some(why) = platform_gate_block(c) {
            return Err(why.into());
        }
        let token = if token == "-" {
            self.load_token(c)?
        } else {
            check_token(token)?;
            token.to_owned()
        };
        let base = cfg.platform.trim_end_matches('/').to_owned();
        let auth = format!("Token {token}");
        let headers = [
            ("Authorization", auth.as_str()),
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ];
        let cid = locate_challenge(&base, &headers, &b.task.title)?;
        let payload =
            serde_json::json!({"challenge_id": cid, "submission": flag.clone()}).to_string();
        let reply = match ccb_win_platform::http(
            "POST",
            &format!("{base}/api/v1/challenges/attempt"),
            &headers,
            Some(payload.as_bytes()),
            POST_TIMEOUT_MS,
        ) {
            Ok(reply) => reply,
            Err(e) => {
                // 网络错误/超时：平台可能已收到请求，不得当成「flag 错误」让用户盲目重投；
                // 记为结果未知回执，等待下一轮平台我方解出状态核实。
                let _ = p;
                let body = serde_json::json!({
                    "success": false,
                    "result_unknown": true,
                    "error": format!("提交结果未知：无法连接平台提交：{e}")
                })
                .to_string()
                .into_bytes();
                return self.store(
                    self.prepare_commit(c, t)?,
                    (
                        Source::Receipt,
                        Some(Annotation::Receipt {
                            stage: format!("platform-{id}"),
                            outcome: Outcome::Unknown,
                            origin: Some(ReceiptOrigin::PlatformApi),
                            official_ms: Some(now()),
                            handoff: Some(id.clone()),
                        }),
                    ),
                    Material::Inline(format!("平台回执-{id}-结果未知.json"), body),
                    key,
                    expected,
                );
            }
        };
        require(
            reply.status == 200,
            &format!("平台拒绝提交：HTTP {}", reply.status),
        )?;
        let body: serde_json::Value =
            serde_json::from_slice(&reply.body).map_err(|_| "平台提交响应不是 JSON")?;
        // 统一判定：只有平台明确确认成功（is_pass=true，或桥接的 correct/already_solved）
        // 才回执为成功并写入已解出账本；is_duplicate 单独出现、未知状态一律 Unknown。
        let verdict = crate::solved::verdict_from_response(&body);
        let outcome = match verdict {
            crate::solved::SubmitVerdict::Correct => Outcome::Correct,
            crate::solved::SubmitVerdict::AlreadySolved => Outcome::AlreadySolved,
            crate::solved::SubmitVerdict::Incorrect => Outcome::Incorrect,
            crate::solved::SubmitVerdict::Unknown => Outcome::Unknown,
        };
        let _ = p;
        let saved = self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Receipt,
                Some(Annotation::Receipt {
                    stage: format!("platform-{id}"),
                    outcome,
                    origin: Some(ReceiptOrigin::PlatformApi),
                    official_ms: Some(now()),
                    handoff: Some(id.clone()),
                }),
            ),
            Material::Inline(format!("平台回执-{id}.json"), reply.body.clone()),
            key,
            expected,
        )?;
        if verdict.is_pass() {
            let meta = submit_meta(&b, &flag, "btfly", &base, &headers);
            let _ = crate::solved::record_from_submit(&self.root, &meta, &body);
        }
        Ok(saved)
    }

    /// 取消当前进行中的交接单（已提交的不能取消）。
    pub fn handoff_cancel(
        &self,
        c: &str,
        t: &str,
        reason: &str,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        require(
            ccb_domain::note_ok(reason, 200),
            "取消原因需为 1–200 个字符",
        )?;
        let (p, b) = self.prepare_commit(c, t)?;
        if let Some(r) = b.records.iter().find(|r| r.key == key) {
            require(
                matches!(&r.annotation, Some(Annotation::HandoffCancel { .. })),
                "CONFLICT 同键不同请求",
            )?;
            require(expected + 1 == r.revision, "CONFLICT 同键不同请求")?;
            return Ok(r.clone());
        }
        let rows = states(&b);
        let last = rows.last().ok_or("该题还没有交接单")?;
        require(
            matches!(last.state.as_str(), "queued" | "dispatched" | "returned"),
            "只有进行中的交接单可以取消",
        )?;
        let id = last.id.clone();
        let _ = p;
        self.store(
            self.prepare_commit(c, t)?,
            (
                Source::Note,
                Some(Annotation::HandoffCancel {
                    id: id.clone(),
                    reason: reason.to_owned(),
                }),
            ),
            Material::Inline(format!("交接取消-{id}.txt"), reason.as_bytes().to_vec()),
            key,
            expected,
        )
    }

    fn token_path(&self, c: &str) -> Result<PathBuf> {
        let base = match std::env::var_os("CCB_CREDENTIAL_DIR") {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("缺少本机凭据目录")?)
                .join("CCB-ZC")
                .join("platform"),
        };
        fs::create_dir_all(&base)?;
        Ok(base.join(format!(
            "{}-{c}.dpapi",
            self.workspace_id().unwrap_or("legacy")
        )))
    }

    /// 平台令牌只以 DPAPI 密文保存在本机用户目录，不进工作区、不进事件账。
    pub fn platform_token(&self, c: &str, token: &str) -> Result<Value> {
        require(
            valid_id(c) && self.base(c).join("contest.json").try_exists()?,
            "未找到赛事",
        )?;
        check_token(token)?;
        let path = self.token_path(c)?;
        let blob = ccb_win_platform::protect(token.as_bytes())?;
        atomic(&path, &blob)?;
        Ok(serde_json::json!({"saved": true, "contest": c}))
    }

    pub fn platform_forget(&self, c: &str) -> Result<Value> {
        require(valid_id(c), "赛事编号无效")?;
        let path = self.token_path(c)?;
        let removed = if path.try_exists()? {
            fs::remove_file(&path)?;
            true
        } else {
            false
        };
        Ok(serde_json::json!({"removed": removed}))
    }

    /// 平台配置保存的 DPAPI 令牌（无单独交接令牌时复用，避免重复录入）。
    fn shared_platform_token_path() -> Result<PathBuf> {
        Ok(models::default_secret_dir()?.join("platform-token.bin"))
    }

    fn token_source(&self, c: &str) -> &'static str {
        let handoff = self
            .token_path(c)
            .is_ok_and(|p| p.try_exists().unwrap_or(false));
        let platform =
            Self::shared_platform_token_path().is_ok_and(|p| p.try_exists().unwrap_or(false));
        token_source_of(handoff, platform)
    }

    fn load_token(&self, c: &str) -> Result<String> {
        let (path, label) = if self
            .token_path(c)
            .is_ok_and(|p| p.try_exists().unwrap_or(false))
        {
            (self.token_path(c)?, "平台令牌")
        } else if let Ok(shared) = Self::shared_platform_token_path()
            && shared.try_exists().unwrap_or(false)
        {
            (shared, "平台配置令牌")
        } else {
            return Err("尚未保存平台令牌，请先配置（可复用平台配置令牌）".into());
        };
        let blob = fs::read(&path)?;
        let plain =
            ccb_win_platform::unprotect(&blob).map_err(|e| format!("{label}无法解密：{e}"))?;
        let token = String::from_utf8(plain).map_err(|_| "平台令牌编码无效")?;
        check_token(&token)?;
        Ok(token)
    }

    /// 交接详情：交接单列表、最近一次的提示词与回传、当前配置。
    pub fn handoff_view(&self, c: &str, t: &str) -> Result<Value> {
        let (p, b) = self.prepare_commit(c, t)?;
        let rows = states(&b);
        let mut out = serde_json::json!({"handoffs": rows, "has_token": false});
        if let Some(last) = rows.last() {
            if let Some(r) = b
                .records
                .iter()
                .find(|r| r.revision == last.prompt_revision)
            {
                out["prompt"] = serde_json::json!(
                    String::from_utf8_lossy(&fs::read(p.join(r.path()))?).into_owned()
                );
            }
            if let Some(rev) = last.result_revision
                && let Some(r) = b.records.iter().find(|r| r.revision == rev)
            {
                out["result"] = serde_json::from_slice(&fs::read(p.join(r.path()))?)
                    .unwrap_or(serde_json::Value::Null);
            }
        }
        if let Some(cfg) = self.handoff_conf(c)? {
            out["config"] = serde_json::to_value(&cfg)?;
        }
        let source = self.token_source(c);
        out["has_token"] = serde_json::json!(source != "none");
        out["token_source"] = serde_json::json!(source);
        Ok(out)
    }

    /// 统计当前赛事占用 BTFLy 槽位的活跃交接（最近交接单 queued/dispatched）。
    fn btfly_slot_stats(&self, c: &str) -> Result<SlotStats> {
        let mut stats = SlotStats::default();
        for p in self.contest_paths(c)? {
            let Ok(b) = verified_bundle(&p, false) else {
                continue;
            };
            let rows = states(&b);
            if let Some(last) = rows.last() {
                stats.record(&last.state);
            }
        }
        stats.finish();
        Ok(stats)
    }

    /// D1 候选池联动：遍历候选池当前全部 active 且未 platform_solved 的题目（最多 5 个），
    /// 仅对尚无交接单的题按容量门禁建单并投递；已有 queued 交接单只补齐投递，
    /// 已有 dispatched 交接单不重复建单/投递。仅在赛事交接配置 auto=true 时执行。
    pub fn collab_dispatch_active(&self, c: &str) -> Result<Value> {
        let Some(cfg) = self.handoff_conf(c)? else {
            return Ok(
                serde_json::json!({"ok": true, "skipped": "尚未配置交接", "tasks": [], "actions": []}),
            );
        };
        if !cfg.auto {
            return Ok(
                serde_json::json!({"ok": true, "skipped": "赛事自动值守未开启", "tasks": [], "actions": []}),
            );
        }
        let capacity = crate::collab::BTFLY_CAPACITY;
        let pool = self.collab_pool(c)?;
        let tasks: Vec<String> = pool["entries"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter(|e| {
                        e["status"].as_str() == Some("active")
                            && e["platform_solved"].as_bool() != Some(true)
                    })
                    .filter_map(|e| e["task_id"].as_str().map(str::to_owned))
                    .take(capacity)
                    .collect()
            })
            .unwrap_or_default();
        if tasks.is_empty() {
            return Ok(
                serde_json::json!({"ok": true, "skipped": "候选池无 active 题", "tasks": [], "actions": []}),
            );
        }
        let mut occupied = self.btfly_slot_stats(c)?.occupied;
        let mut actions: Vec<Value> = vec![];
        let mut ok = true;
        for task in &tasks {
            let (_, b) = match self.prepare_commit(c, task) {
                Ok(v) => v,
                Err(e) => {
                    ok = false;
                    actions.push(serde_json::json!({"task": task, "step": "prepare", "ok": false, "error": e.to_string()}));
                    continue;
                }
            };
            let rows = states(&b);
            let Some(last) = rows.last() else {
                if occupied >= capacity {
                    actions.push(serde_json::json!({
                        "task": task,
                        "step": "capacity",
                        "ok": true,
                        "skipped": "capacity",
                        "capacity": capacity,
                        "occupied": occupied
                    }));
                    continue;
                }
                let key = op_key(&["create", c, task, "collab-hard"]);
                match self.handoff_create(c, task, "collab-hard", &key, b.records.len() as u64) {
                    Ok(_) => {
                        occupied += 1;
                        actions
                            .push(serde_json::json!({"task": task, "step": "create", "ok": true}));
                    }
                    Err(e) => {
                        ok = false;
                        actions.push(serde_json::json!({"task": task, "step": "create", "ok": false, "error": e.to_string()}));
                        continue;
                    }
                }
                let (_, b2) = self.prepare_commit(c, task)?;
                if let Some(row) = states(&b2).last().cloned()
                    && row.state == "queued"
                {
                    let key = op_key(&["dispatch", c, task, &row.id]);
                    match self.handoff_dispatch(c, task, &key, b2.records.len() as u64) {
                        Ok(_) => actions.push(serde_json::json!({"task": task, "step": "dispatch", "ok": true, "handoff_id": row.id})),
                        Err(e) => {
                            ok = false;
                            actions.push(serde_json::json!({"task": task, "step": "dispatch", "ok": false, "handoff_id": row.id, "error": e.to_string()}));
                        }
                    }
                }
                continue;
            };
            // 已有活跃交接单不重复建单；queued 只补齐投递，dispatched 等收取回传。
            if last.state == "queued" {
                let key = op_key(&["dispatch", c, task, &last.id]);
                match self.handoff_dispatch(c, task, &key, b.records.len() as u64) {
                    Ok(_) => actions.push(serde_json::json!({"task": task, "step": "dispatch", "ok": true, "handoff_id": last.id})),
                    Err(e) => {
                        ok = false;
                        actions.push(serde_json::json!({"task": task, "step": "dispatch", "ok": false, "handoff_id": last.id, "error": e.to_string()}));
                    }
                }
            }
        }
        Ok(serde_json::json!({
            "ok": ok,
            "task": tasks[0],
            "tasks": tasks,
            "actions": actions,
            "capacity": capacity,
            "occupied": occupied
        }))
    }

    /// 自动值守的一步：为蜂群自报未解/超时未解的题建单并投递，收回到期回传，提交已解出的答案；
    /// 返回未解时按 retry_max/retry_backoff_seconds 有限重试。
    pub fn handoff_tick(&self, c: &str) -> Result<Value> {
        let Some(cfg) = self.handoff_conf(c)? else {
            return Ok(serde_json::json!({"actions": [], "note": "尚未配置交接"}));
        };
        if !cfg.auto {
            return Ok(serde_json::json!({"actions": [], "note": "自动值守未开启"}));
        }
        let meta = ledger::summary(&self.base(c))?;
        let bridge_root = self.bridge_dir(&cfg.bridge)?;
        let started_ms = meta["started_ms"].as_u64();
        let now_ms = now();
        let capacity = crate::collab::BTFLY_CAPACITY;
        // 动态槽位门禁：当前赛事占用 BTFLy 槽位的活跃交接数（最近交接单 queued/dispatched）。
        let mut occupied = self.btfly_slot_stats(c)?.occupied;
        let timeout_due = timeout_due_at(Some(&cfg), started_ms, now_ms);
        let mut actions: Vec<serde_json::Value> = vec![];
        for p in self.contest_paths(c)? {
            for _ in 0..4 {
                let b = match verified_bundle(&p, false) {
                    Ok(b) => b,
                    Err(e) => {
                        actions.push(serde_json::json!({"path": p.to_string_lossy(), "step": "verify", "ok": false, "error": e.to_string()}));
                        break;
                    }
                };
                let t = b.task.id.clone();
                let rows = states(&b);
                let last = rows.last();
                let solved_now = answered(&b);
                let failed_returns = rows
                    .iter()
                    .filter(|r| r.state == "returned" && r.status != Some(HandoffStatus::Solved))
                    .count() as u32;
                let retry_ready = retry_allowed(last, &cfg, now_ms, failed_returns);
                let create_reason = if last.is_none() && swarm_unresolved(&b) && !solved_now {
                    Some("swarm-unresolved")
                } else if last.is_none() && timeout_due && !solved_now {
                    Some("timeout-unresolved")
                } else if retry_ready && !solved_now {
                    Some(if last.is_some_and(|r| r.reason == "timeout-unresolved") {
                        "timeout-unresolved"
                    } else {
                        "swarm-unresolved"
                    })
                } else {
                    None
                };
                let step = if create_reason.is_some() {
                    "create"
                } else {
                    match last {
                        Some(row) if row.state == "queued" => "dispatch",
                        Some(row) if row.state == "dispatched" => {
                            if outbox_path(&bridge_root, c, &t, &row.id)
                                .try_exists()
                                .unwrap_or(false)
                            {
                                "collect"
                            } else {
                                ""
                            }
                        }
                        Some(row)
                            if row.state == "returned"
                                && row.status == Some(HandoffStatus::Solved) =>
                        {
                            "submit"
                        }
                        _ => "",
                    }
                };
                if step.is_empty() {
                    break;
                }
                if step == "create" && occupied >= capacity {
                    actions.push(serde_json::json!({
                        "task": t,
                        "step": "capacity",
                        "ok": true,
                        "skipped": "capacity",
                        "capacity": capacity,
                        "occupied": occupied,
                        "reason": format!("BTFLy 槽位已满（{occupied}/{capacity}），暂不新建交接单")
                    }));
                    break;
                }
                let expected = b.records.len() as u64;
                let handoff_id = if step == "create" {
                    next_id(&rows)
                } else {
                    last.map(|r| r.id.clone()).unwrap_or_default()
                };
                let result = match step {
                    "create" => {
                        let reason = create_reason.unwrap_or("swarm-unresolved");
                        let key = op_key(&["create", c, &t, &handoff_id, reason]);
                        self.handoff_create(c, &t, reason, &key, expected)
                            .map(|_| "")
                    }
                    "dispatch" => {
                        let key = op_key(&[
                            "dispatch",
                            c,
                            &t,
                            last.map(|r| r.id.as_str()).unwrap_or_default(),
                        ]);
                        self.handoff_dispatch(c, &t, &key, expected).map(|_| "")
                    }
                    "collect" => {
                        let key = op_key(&[
                            "collect",
                            c,
                            &t,
                            last.map(|r| r.id.as_str()).unwrap_or_default(),
                        ]);
                        self.handoff_collect(c, &t, &key, expected).map(|_| "")
                    }
                    _ => {
                        let key = op_key(&[
                            "submit",
                            c,
                            &t,
                            last.map(|r| r.id.as_str()).unwrap_or_default(),
                        ]);
                        self.handoff_submit(c, &t, "-", &key, expected).map(|_| "")
                    }
                };
                match result {
                    Ok(_) => {
                        match step {
                            "create" => occupied += 1,
                            "collect" => occupied = occupied.saturating_sub(1),
                            _ => {}
                        }
                        let mut act = serde_json::json!({"task": t, "step": step, "ok": true, "handoff_id": handoff_id});
                        if let Some(reason) = create_reason {
                            act["reason"] = serde_json::json!(reason);
                        }
                        actions.push(act);
                        if step == "create" {
                            let b2 = verified_bundle(&p, false)?;
                            let rows2 = states(&b2);
                            if let Some(row) = rows2.last()
                                && row.state == "queued"
                            {
                                let key = op_key(&["dispatch", c, &t, &row.id]);
                                match self.handoff_dispatch(c, &t, &key, b2.records.len() as u64) {
                                    Ok(_) => actions.push(serde_json::json!({"task": t, "step": "dispatch", "ok": true, "handoff_id": row.id})),
                                    Err(e) => {
                                        actions.push(serde_json::json!({"task": t, "step": "dispatch", "ok": false, "error": e.to_string()}));
                                        break;
                                    }
                                }
                            }
                            continue;
                        }
                    }
                    Err(e) => {
                        actions.push(serde_json::json!({"task": t, "step": step, "ok": false, "error": e.to_string()}));
                        break;
                    }
                }
            }
        }
        Ok(serde_json::json!({"actions": actions, "at_ms": now()}))
    }

    /// 只读判断交接目录是否可用（不创建目录，不写入）。
    fn bridge_ready(&self, bridge: &str) -> bool {
        if !ledger::bridge_path_ok(bridge) {
            return false;
        }
        let path = Path::new(bridge);
        let root = fs::canonicalize(&self.root).ok();
        let checked = if path.exists() {
            fs::canonicalize(path).ok()
        } else {
            path.parent()
                .and_then(|parent| fs::canonicalize(parent).ok())
                .and_then(|parent| path.file_name().map(|name| parent.join(name)))
        };
        match checked {
            Some(p) => !root.is_some_and(|root| p.starts_with(root)),
            None => false,
        }
    }

    /// 单赛事交接就绪检查（只读）：缺项、令牌来源、重试与计数。
    pub fn handoff_ready(&self, c: &str) -> Result<Value> {
        if c.is_empty() || c == "*" || c == "-" {
            return self.handoff_ready_any();
        }
        self.handoff_ready_one(c)
    }

    fn handoff_ready_one(&self, c: &str) -> Result<Value> {
        let cfg = self.handoff_conf(c)?;
        let meta = ledger::summary(&self.base(c))?;
        let started_ms = meta["started_ms"].as_u64();
        let now_ms = now();
        let configured = cfg.is_some();
        let timeout_due = timeout_due_at(cfg.as_ref(), started_ms, now_ms);
        let token_source = self.token_source(c);
        let missing = ready_missing(
            cfg.as_ref(),
            cfg.as_ref()
                .is_some_and(|cfg| self.bridge_ready(&cfg.bridge)),
            cfg.as_ref()
                .is_some_and(|cfg| ledger::platform_url(&cfg.platform)),
            token_source,
        );
        let mut total = 0usize;
        let mut unresolved = 0usize;
        let mut active = 0usize;
        let mut returned_unsolved = 0usize;
        let mut timeout_candidates = 0usize;
        let mut total_handoffs = 0usize;
        let mut unreadable = 0usize;
        let mut slots = SlotStats::default();
        for path in self.contest_paths(c)? {
            let Ok(b) = verified_bundle(&path, false) else {
                unreadable += 1;
                continue;
            };
            total += 1;
            let rows = states(&b);
            let last = rows.last();
            let solved = answered(&b);
            if swarm_unresolved(&b) && !solved {
                unresolved += 1;
            }
            if let Some(r) = last {
                slots.record(&r.state);
            }
            if last
                .is_some_and(|r| matches!(r.state.as_str(), "queued" | "dispatched" | "returned"))
            {
                active += 1;
            }
            if last
                .is_some_and(|r| r.state == "returned" && r.status != Some(HandoffStatus::Solved))
            {
                returned_unsolved += 1;
            }
            if timeout_due && !solved && last.is_none() && !swarm_unresolved(&b) {
                timeout_candidates += 1;
            }
            total_handoffs += rows.len();
        }
        slots.finish();
        let capacity = crate::collab::BTFLY_CAPACITY;
        let btfly_active = slots.occupied;
        let btfly_queued = slots.queued;
        let btfly_dispatched = slots.dispatched;
        let enabled = cfg.as_ref().is_some_and(|cfg| cfg.auto);
        let ready = configured && missing.is_empty();
        let config_value = match &cfg {
            Some(cfg) => serde_json::to_value(cfg)?,
            None => Value::Null,
        };
        Ok(serde_json::json!({
            "ok": true,
            "contest": c,
            "configured": configured,
            "enabled": enabled,
            "ready": ready,
            "state": if ready { "ready" } else { "blocked" },
            "missing": missing,
            "has_token": token_source != "none",
            "token_source": token_source,
            "config": config_value,
            "counts": {
                "total": total,
                "unresolved": unresolved,
                "active": active,
                "returned_unsolved": returned_unsolved,
                "timeout_candidates": timeout_candidates,
                "unreadable": unreadable,
                "btfly_capacity": capacity,
                "btfly_active": btfly_active,
                "btfly_queued": btfly_queued,
                "btfly_dispatched": btfly_dispatched,
                "btfly_in_flight": btfly_active,
                "btfly_slots": capacity
            },
            "btfly": {
                "capacity": capacity,
                "active": btfly_active,
                "queued": btfly_queued,
                "dispatched": btfly_dispatched,
                "free": capacity.saturating_sub(btfly_active)
            },
            "retries": {
                "returned_unsolved": returned_unsolved,
                "retry_max": cfg.as_ref().map(|x| x.retry_max).unwrap_or(0),
                "retry_backoff_seconds": cfg.as_ref().map(|x| x.retry_backoff_seconds).unwrap_or(0),
                "total_handoffs": total_handoffs
            },
            "started_ms": started_ms,
            "timeout_due": timeout_due
        }))
    }

    fn handoff_ready_any(&self) -> Result<Value> {
        let mut items: Vec<(String, Option<Config>, Value)> = vec![];
        for p in dirs(&self.root.join("contests"))? {
            let meta: Value = json(&p.join("contest.json"))?;
            let Some(c) = meta["id"].as_str() else {
                continue;
            };
            let cfg = self.handoff_conf(c)?;
            let ready = self.handoff_ready_one(c)?;
            items.push((c.to_string(), cfg, ready));
        }
        let chosen = items
            .iter()
            .find(|(_, cfg, _)| cfg.as_ref().is_some_and(|x| x.auto))
            .or_else(|| items.iter().find(|(_, cfg, _)| cfg.is_some()))
            .or_else(|| items.first());
        if let Some((_, _, ready)) = chosen {
            return Ok(ready.clone());
        }
        Ok(serde_json::json!({
            "ok": true,
            "contest": "",
            "configured": false,
            "enabled": false,
            "ready": false,
            "state": "blocked",
            "missing": ["尚未创建赛事"],
            "has_token": false,
            "token_source": "none",
            "config": Value::Null,
            "counts": {
                "total": 0, "unresolved": 0, "active": 0, "returned_unsolved": 0, "timeout_candidates": 0, "unreadable": 0,
                "btfly_capacity": crate::collab::BTFLY_CAPACITY, "btfly_active": 0, "btfly_queued": 0,
                "btfly_dispatched": 0, "btfly_in_flight": 0, "btfly_slots": crate::collab::BTFLY_CAPACITY
            },
            "btfly": {"capacity": crate::collab::BTFLY_CAPACITY, "active": 0, "queued": 0, "dispatched": 0, "free": crate::collab::BTFLY_CAPACITY},
            "retries": {"returned_unsolved": 0, "retry_max": 0, "retry_backoff_seconds": 0, "total_handoffs": 0},
            "started_ms": null,
            "timeout_due": false
        }))
    }

    /// 最小包装：按当前赛事的平台门禁/地址/DPAPI 令牌向 CTFd 提交一次原始 flag，
    /// 不写任务修订链（供 collab 首解仲裁复用）。网络错误/超时返回 `outcome=unknown`，
    /// 不当作 flag 错误，也不重试；门禁未过、无绑定、无令牌或平台异常直接返回明确错误。
    pub(crate) fn submit_raw_flag(
        &self,
        c: &str,
        t: &str,
        flag: &str,
        _key: &str,
    ) -> Result<Value> {
        require(valid_id(c) && valid_id(t), "赛事或题号无效")?;
        require(flag_ok(flag), "flag 格式不合法")?;
        let (p, b) = self.prepare_commit(c, t)?;
        let cfg = self
            .handoff_conf(c)?
            .ok_or("尚未配置平台地址，请先在「平台与派发」完成绑定")?;
        if let Some(why) = platform_gate_block(c) {
            return Err(why.into());
        }
        let token = self.load_token(c)?;
        let base = cfg.platform.trim_end_matches('/').to_owned();
        let auth = format!("Token {token}");
        let headers = [
            ("Authorization", auth.as_str()),
            ("Accept", "application/json"),
            ("Content-Type", "application/json"),
        ];
        let cid = locate_challenge(&base, &headers, &b.task.title)?;
        let payload = serde_json::json!({"challenge_id": cid, "submission": flag}).to_string();
        let _ = p;
        let reply = match ccb_win_platform::http(
            "POST",
            &format!("{base}/api/v1/challenges/attempt"),
            &headers,
            Some(payload.as_bytes()),
            POST_TIMEOUT_MS,
        ) {
            Ok(reply) => reply,
            Err(e) => {
                return Ok(serde_json::json!({
                    "success": false,
                    "outcome": "unknown",
                    "result_unknown": true,
                    "platform_status": "",
                    "platform_message": "",
                    "error": format!("提交结果未知：无法连接平台提交：{e}")
                }));
            }
        };
        if reply.status != 200 {
            return Err(format!("平台拒绝提交：HTTP {}", reply.status).into());
        }
        let body: Value =
            serde_json::from_slice(&reply.body).map_err(|_| "平台提交响应不是 JSON")?;
        if body["success"] != true {
            let msg = body["message"]
                .as_str()
                .or_else(|| body["errors"].as_str())
                .unwrap_or("");
            return Err(if msg.trim().is_empty() {
                "平台提交响应 success 不为 true".into()
            } else {
                format!(
                    "平台提交失败：{}",
                    msg.chars().take(300).collect::<String>()
                )
                .into()
            });
        }
        let verdict = crate::solved::verdict_from_response(&body);
        let outcome = verdict.outcome();
        let summary = crate::solved::summarize_submit_response(&body);
        let platform_status = summary["status"].as_str().unwrap_or_default().to_string();
        let platform_message = summary["message"].as_str().unwrap_or_default().to_string();
        let mut submit_url: Option<String> = None;
        if verdict.is_pass() {
            let meta = submit_meta(&b, flag, solver_hint(&b), &base, &headers);
            submit_url = meta.submit_url.clone();
            let _ = crate::solved::record_from_submit(&self.root, &meta, &body);
        }
        Ok(serde_json::json!({
            "success": true,
            "outcome": outcome,
            "result_unknown": outcome == "unknown",
            "is_duplicate": verdict.is_duplicate(),
            "platform_status": platform_status,
            "platform_message": platform_message.chars().take(300).collect::<String>(),
            "submit_url": submit_url,
            "error": null
        }))
    }

    /// 本机档案后台的空闲时钟：对所有赛事执行一次自动交接（只有开启自动的赛事会行动）。
    pub fn handoff_tick_all(&self) -> Result<Value> {
        let mut results = vec![];
        for p in dirs(&self.root.join("contests"))? {
            let meta: Value = json(&p.join("contest.json"))?;
            let Some(c) = meta["id"].as_str() else {
                continue;
            };
            match self.handoff_tick(c) {
                Ok(v) => {
                    if v["actions"].as_array().is_some_and(|a| !a.is_empty()) {
                        results.push(serde_json::json!({"contest": c, "actions": v["actions"]}));
                    }
                }
                Err(e) => results.push(serde_json::json!({"contest": c, "error": e.to_string()})),
            }
        }
        Ok(serde_json::json!({"at_ms": now(), "results": results}))
    }
}

fn check_token(token: &str) -> Result<()> {
    require(
        token.len() >= 8
            && token.len() <= 512
            && token.trim() == token
            && !token.chars().any(|c| c.is_control() || c.is_whitespace()),
        "平台令牌需为 8–512 个非空白字符",
    )
}

fn resolve_submit_url(base: &str, headers: &[(&str, &str)]) -> Option<String> {
    if let Some(url) = crate::solved::derive_submit_url(base, "") {
        return Some(url);
    }
    let url = format!("{base}/api/bridge/status");
    let reply = ccb_win_platform::http("GET", &url, headers, None, GET_TIMEOUT_MS).ok()?;
    if reply.status != 200 {
        return None;
    }
    let body: Value = serde_json::from_slice(&reply.body).ok()?;
    let race = body["config"]["race_url"].as_str().unwrap_or("");
    crate::solved::derive_submit_url("", race)
}

fn submit_meta(
    b: &Bundle,
    flag: &str,
    solver: &str,
    base: &str,
    headers: &[(&str, &str)],
) -> crate::solved::SubmitMeta {
    let task_id = b.task.id.clone();
    let ext = crate::solved::checkpoint_id_for(&task_id);
    let checkpoint_id = crate::solved::platform_checkpoint_hint(&b.task.contest, &ext);
    crate::solved::SubmitMeta {
        contest: b.task.contest.clone(),
        task_id,
        checkpoint_id,
        title: b.task.title.clone(),
        category: b.task.category.clone(),
        score_hint: crate::solved::platform_score_hint(&b.task.contest, &ext),
        flag: flag.to_string(),
        solver: solver.to_string(),
        submit_url: resolve_submit_url(base, headers),
        blood: None,
        evidence: Some("platform-submit".to_string()),
    }
}

/// 推断当前题目的解题来源（用于共享受理路径的账本 solver 字段）：
/// 有 BtflyResult 回传记录 → btfly；否则看最近一条工具自报来源；默认 harness。
fn solver_hint(b: &Bundle) -> &'static str {
    if b.records
        .iter()
        .any(|r| matches!(r.annotation, Some(Annotation::BtflyResult { .. })))
    {
        return "btfly";
    }
    let last_report = b.records.iter().rev().find_map(|r| match &r.annotation {
        Some(Annotation::ToolReport { origin, .. }) => Some(*origin),
        _ => None,
    });
    match last_report {
        Some(Source::Swarm) => "swarm",
        Some(Source::Btfly) => "btfly",
        _ => "harness",
    }
}

fn locate_challenge(base: &str, headers: &[(&str, &str)], title: &str) -> Result<u64> {
    let mut seen = 0usize;
    for page in 1..=8 {
        let url = format!("{base}/api/v1/challenges?page={page}&per_page=500");
        let reply = ccb_win_platform::http("GET", &url, headers, None, GET_TIMEOUT_MS)
            .map_err(|e| format!("无法连接平台题目列表：{e}"))?;
        require(
            reply.status == 200,
            &format!("平台题目列表返回 HTTP {}", reply.status),
        )?;
        let body: serde_json::Value =
            serde_json::from_slice(&reply.body).map_err(|_| "平台题目列表不是 JSON")?;
        require(body["success"] == true, "平台题目列表返回失败")?;
        let items = body["data"]
            .as_array()
            .or_else(|| body["data"]["challenges"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        for it in items {
            if it["name"].as_str() == Some(title)
                && let Some(id) = it["id"].as_u64()
            {
                return Ok(id);
            }
        }
        seen += items.len();
        if items.len() < 500 || seen == 0 {
            break;
        }
    }
    Err(format!("平台上没有与题名相同的题目：{title}").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, state: &str) -> HandoffRow {
        HandoffRow {
            id: id.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    #[test]
    fn ids_and_names() {
        assert_eq!(next_id(&[]), "h0001");
        assert_eq!(
            next_id(&[row("h0001", "submitted"), row("h0009", "queued")]),
            "h0010"
        );
        assert_eq!(safe_name("a/b:c*?.txt"), "a_b_c__.txt");
        assert_eq!(safe_name("..."), "attachment");
        assert_eq!(safe_name(&"x".repeat(200)).len(), 72);
        assert_eq!(reason_label("swarm-unresolved"), "蜂群自报未解决（高难题）");
        assert_eq!(reason_label("manual"), "人工发起");
    }

    #[test]
    fn flags_and_tokens() {
        assert!(flag_ok("flag{ok}"));
        assert!(!flag_ok(""));
        assert!(!flag_ok("flag{not ok}"));
        assert!(!flag_ok("flag{换行}\n"));
        assert!(check_token("short").is_err());
        assert!(check_token(" leading-space-token").is_err());
        assert!(check_token("ctfd-token-local-123456").is_ok());
    }

    #[test]
    fn keys_and_placement() {
        let k = op_key(&["create", "c1", "t1", "h0001"]);
        assert!(valid_id(&k) && k.starts_with("ha-"));
        assert_ne!(k, op_key(&["create", "c1", "t2", "h0001"]));
        assert!(ledger::platform_url("https://ctf.example.com"));
        assert!(ledger::platform_url("http://127.0.0.1:8080/sub"));
        assert!(!ledger::platform_url("ftp://example.com"));
        assert!(!ledger::platform_url("https://user@example.com"));
        assert!(!ledger::platform_url("https://example.com/?a=1"));
        assert!(ledger::bridge_path_ok(r"D:\CCB-BTFLy"));
        assert!(!ledger::bridge_path_ok("relative/dir"));
    }

    fn config(opts: Option<ledger::HandoffOptions>) -> Config {
        let o = opts.unwrap_or_default();
        Config {
            bridge: r"D:\CCB-BTFLy".into(),
            platform: "https://ctf.example.com".into(),
            auto: true,
            auto_start_btfly: o.auto_start_btfly,
            timeout_minutes: o.timeout_minutes,
            retry_max: o.retry_max,
            retry_backoff_seconds: o.retry_backoff_seconds,
            event_revision: 3,
            defaults_version: 2,
        }
    }

    #[test]
    fn handoff_options_defaults_validate_and_legacy_config() {
        let opts: ledger::HandoffOptions = serde_json::from_str("{}").unwrap();
        assert!(opts.is_default());
        assert!(!opts.auto_start_btfly);
        assert_eq!(
            (
                opts.timeout_minutes,
                opts.retry_max,
                opts.retry_backoff_seconds
            ),
            (0, 0, 0)
        );
        assert!(opts.validate().is_ok());
        let max = ledger::HandoffOptions {
            auto_start_btfly: true,
            timeout_minutes: 1440,
            retry_max: 5,
            retry_backoff_seconds: 3600,
        };
        assert!(max.validate().is_ok());
        for bad in [
            ledger::HandoffOptions {
                timeout_minutes: 1441,
                ..Default::default()
            },
            ledger::HandoffOptions {
                retry_max: 6,
                ..Default::default()
            },
            ledger::HandoffOptions {
                retry_backoff_seconds: 3601,
                ..Default::default()
            },
        ] {
            assert!(bad.validate().unwrap_err().to_string().contains("超出范围"));
        }
        let legacy: Config = serde_json::from_str(
            r#"{"bridge":"D:\\b","platform":"https://ctf.example.com","auto":false}"#,
        )
        .unwrap();
        // 显式 auto=false 保留；缺省 auto_start_btfly 默认开启。
        assert!(!legacy.auto && legacy.auto_start_btfly);
        let defaults: Config =
            serde_json::from_str(r#"{"bridge":"D:\\b","platform":"https://ctf.example.com"}"#)
                .unwrap();
        // 缺省 auto / auto_start_btfly 均按开启处理（第 9 条：交接默认开启）。
        assert!(defaults.auto && defaults.auto_start_btfly);
        assert_eq!(
            (
                legacy.timeout_minutes,
                legacy.retry_max,
                legacy.retry_backoff_seconds,
                legacy.event_revision
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn token_source_prefers_handoff_then_platform() {
        assert_eq!(token_source_of(true, true), "handoff");
        assert_eq!(token_source_of(false, true), "platform");
        assert_eq!(token_source_of(false, false), "none");
    }

    #[test]
    fn ready_missing_lists_blockers_and_clears_when_ready() {
        let unconfigured = ready_missing(None, false, false, "none");
        assert_eq!(
            unconfigured,
            vec![
                "未配置交接目录",
                "未配置平台地址",
                "未保存平台令牌（可复用平台配置令牌）"
            ]
        );
        let cfg = config(None);
        let blocked = ready_missing(Some(&cfg), false, false, "platform");
        assert_eq!(blocked.len(), 2);
        assert!(blocked[0].contains("交接目录不可用"));
        assert!(blocked[1].contains("平台地址不合法"));
        assert!(ready_missing(Some(&cfg), true, true, "platform").is_empty());
        assert_eq!(ready_missing(Some(&cfg), true, true, "none").len(), 1);
    }

    #[test]
    fn timeout_rule_defaults_off_and_triggers_when_due() {
        let started = Some(10_000u64);
        assert!(!timeout_due_at(None, started, 9_999_999));
        let default_cfg = config(None);
        assert_eq!(default_cfg.timeout_minutes, 0);
        assert!(!timeout_due_at(Some(&default_cfg), started, 9_999_999));
        let on = config(Some(ledger::HandoffOptions {
            timeout_minutes: 1,
            ..Default::default()
        }));
        assert!(!timeout_due_at(Some(&on), started, 69_999));
        assert!(timeout_due_at(Some(&on), started, 70_000));
        assert!(!timeout_due_at(Some(&on), None, 70_000));
    }

    #[test]
    fn retry_policy_is_bounded_and_respects_backoff() {
        let cfg = config(Some(ledger::HandoffOptions {
            retry_max: 1,
            ..Default::default()
        }));
        let mut unsolved = row("h0001", "returned");
        unsolved.status = Some(HandoffStatus::Unsolved);
        unsolved.updated_ms = 1_000;
        assert!(retry_allowed(Some(&unsolved), &cfg, 2_000, 1));
        assert!(!retry_allowed(Some(&unsolved), &cfg, 2_000, 2));
        assert!(!retry_allowed(Some(&unsolved), &config(None), 2_000, 1));
        let solved = HandoffRow {
            status: Some(HandoffStatus::Solved),
            ..unsolved.clone()
        };
        assert!(!retry_allowed(Some(&solved), &cfg, 2_000, 1));
        let backoff = config(Some(ledger::HandoffOptions {
            retry_max: 2,
            retry_backoff_seconds: 60,
            ..Default::default()
        }));
        assert!(!retry_allowed(Some(&unsolved), &backoff, 60_999, 1));
        assert!(retry_allowed(Some(&unsolved), &backoff, 61_000, 1));
        assert!(!retry_allowed(None, &cfg, 2_000, 1));
    }
    #[test]
    fn platform_gate_blocks_only_when_binding_requires_verification() {
        let ok = serde_json::json!({
            "schema": "ccb-platform-bindings/1",
            "bindings": {"c1": {"kind": "ctfd", "paused": false, "gate": {"status": "ok"}}}
        });
        assert!(gate_block_from_json(&ok, "c1").is_none());
        assert!(gate_block_from_json(&ok, "c2").is_none());
        let unchecked = serde_json::json!({
            "schema": "ccb-platform-bindings/1",
            "bindings": {"c1": {"kind": "ctfd", "paused": false, "gate": {"status": "unchecked"}}}
        });
        assert!(
            gate_block_from_json(&unchecked, "c1")
                .unwrap()
                .contains("门禁未通过")
        );
        let paused = serde_json::json!({
            "schema": "ccb-platform-bindings/1",
            "bindings": {"c1": {"kind": "ctfd", "paused": true, "pause_reason": "HTTP 429 限流"}}
        });
        assert!(
            gate_block_from_json(&paused, "c1")
                .unwrap()
                .contains("HTTP 429")
        );
        let chunqiu = serde_json::json!({
            "schema": "ccb-platform-bindings/1",
            "bindings": {"c1": {"kind": "chunqiu", "paused": false, "gate": {"status": "unverified"}}}
        });
        assert!(
            gate_block_from_json(&chunqiu, "c1")
                .unwrap()
                .contains("春秋")
        );
        let other_schema =
            serde_json::json!({"schema": "x", "bindings": {"c1": {"kind": "chunqiu"}}});
        assert!(gate_block_from_json(&other_schema, "c1").is_none());
    }

    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-handoff-{}-{}-{}",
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
                    .is_some_and(|n| n.to_string_lossy().starts_with("ccb-handoff-"))
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn setup(t: &Temp) -> Result<Archive> {
        let a = Archive::init(&t.root())?;
        a.contest("c", "2026-模拟赛")?;
        Ok(a)
    }

    fn annotate_swarm_unresolved(a: &Archive, t: &Temp, task: &str, key: &str) -> Result<Record> {
        let file = t.path().join(format!("note-{key}.txt"));
        fs::write(&file, key.as_bytes())?;
        let expected = a.verify("c", task)?.records.len() as u64;
        a.annotate(
            "c",
            task,
            Annotation::ToolReport {
                origin: Source::Swarm,
                run: "r1".into(),
                stage: "s1".into(),
                claim: ToolClaim::Unresolved,
            },
            &file,
            key,
            expected,
        )
    }

    fn configure_auto(a: &Archive, t: &Temp, platform: &str) -> Result<String> {
        let bridge = t.path().join("bridge");
        fs::create_dir_all(&bridge)?;
        let bridge_str = bridge.to_string_lossy().into_owned();
        a.handoff_config("c", &bridge_str, platform, "true", "cfg-auto", 0)?;
        Ok(bridge_str)
    }

    fn last_handoff(a: &Archive, task: &str) -> Option<Value> {
        let view = a.handoff_view("c", task).ok()?;
        view["handoffs"].as_array()?.last().cloned()
    }

    struct TokenGuard(PathBuf);
    impl Drop for TokenGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn install_token(a: &Archive) -> Result<TokenGuard> {
        let path = a.token_path("c")?;
        fs::write(
            &path,
            ccb_win_platform::protect(b"ctfd-token-local-123456")?,
        )?;
        Ok(TokenGuard(path))
    }

    /// 极简本机假平台：题目列表 + 提交 attempt，供 handoff_tick 的提交路径测试。
    struct MockPlatform {
        port: u16,
        stop: std::sync::Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockPlatform {
        fn start(titles: Vec<String>) -> Self {
            use std::io::{Read, Write};
            use std::net::TcpListener;
            use std::sync::Arc;
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut buf = [0u8; 4096];
                            let mut raw: Vec<u8> = Vec::new();
                            let mut head_end =
                                raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                            while head_end.is_none() {
                                match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        head_end = raw
                                            .windows(4)
                                            .position(|w| w == b"\r\n\r\n")
                                            .map(|i| i + 4);
                                    }
                                }
                            }
                            if let Some(end) = head_end {
                                let head =
                                    String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                                let content_len = head
                                    .lines()
                                    .find_map(|l| l.strip_prefix("content-length:"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                while raw.len() < end + content_len {
                                    match stream.read(&mut buf) {
                                        Ok(0) | Err(_) => break,
                                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                                    }
                                }
                                let first = head.lines().next().unwrap_or_default().to_string();
                                let body = if first.contains("/api/v1/challenges/attempt") {
                                    serde_json::json!({
                                        "success": true,
                                        "data": {"status": "correct", "message": "ok"}
                                    })
                                    .to_string()
                                } else {
                                    let data: Vec<Value> = titles
                                        .iter()
                                        .enumerate()
                                        .map(|(i, name)| {
                                            serde_json::json!({"id": i + 1, "name": name})
                                        })
                                        .collect();
                                    serde_json::json!({"success": true, "data": data}).to_string()
                                };
                                let reply = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                let _ = stream.write_all(reply.as_bytes());
                                let _ = stream.flush();
                                let _ = stream.shutdown(std::net::Shutdown::Write);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                stop,
                handle: Some(handle),
            }
        }
        fn url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
    }

    impl Drop for MockPlatform {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    #[test]
    fn handoff_tick_capacity_gate_collect_submit_and_refill() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        let ids = ["t1", "t2", "t3", "t4", "t5", "t6", "t7"];
        for id in ids {
            a.task("c", id, "Pwn", &format!("困难{id}"))?;
            annotate_swarm_unresolved(&a, &t, id, &format!("tr-{id}"))?;
        }
        let titles: Vec<String> = ids.iter().map(|id| format!("困难{id}")).collect();
        let server = MockPlatform::start(titles);
        let bridge = PathBuf::from(configure_auto(&a, &t, &server.url())?);
        let _token = install_token(&a)?;

        // 第一轮：7 题候选，容量 5 → 5 建单+投递，2 题记录容量跳过。
        let tick1 = a.handoff_tick("c")?;
        let actions1 = tick1["actions"].as_array().unwrap();
        let count_step = |step: &str| {
            actions1
                .iter()
                .filter(|x| x["step"] == serde_json::json!(step))
                .count()
        };
        assert_eq!(count_step("create"), 5, "{tick1}");
        assert_eq!(count_step("dispatch"), 5, "{tick1}");
        assert_eq!(count_step("capacity"), 2, "{tick1}");
        for id in &ids[..5] {
            let last = last_handoff(&a, id).unwrap();
            assert_eq!(
                last["state"],
                serde_json::json!("dispatched"),
                "{id} {last}"
            );
            assert!(
                bridge
                    .join("inbox")
                    .join("c")
                    .join(id)
                    .join("h0001")
                    .join("READY")
                    .is_file(),
                "{id} 缺交接包"
            );
        }
        for id in &ids[5..] {
            assert!(last_handoff(&a, id).is_none(), "{id} 不应建单");
            assert!(!bridge.join("inbox").join("c").join(id).exists());
        }

        // 第二轮：槽位已满，不重复建单/投递，只记录容量跳过。
        let tick2 = a.handoff_tick("c")?;
        let actions2 = tick2["actions"].as_array().unwrap();
        assert_eq!(actions2.len(), 2, "{tick2}");
        assert!(
            actions2
                .iter()
                .all(|x| x["step"] == serde_json::json!("capacity")),
            "{tick2}"
        );
        for id in &ids[..5] {
            let view = a.handoff_view("c", id)?;
            assert_eq!(
                view["handoffs"].as_array().unwrap().len(),
                1,
                "{id} 重复建单"
            );
        }

        // t1 回传 solved：同一轮收取 + 提交，释放槽位给 t6。
        let outbox = bridge.join("outbox").join("c-t1-h0001.json");
        fs::create_dir_all(outbox.parent().unwrap())?;
        fs::write(
            &outbox,
            serde_json::to_vec(&serde_json::json!({
                "handoff": "h0001",
                "contest": "c",
                "task": "t1",
                "status": "solved",
                "flag": "flag{cap5}"
            }))?,
        )?;
        let tick3 = a.handoff_tick("c")?;
        let actions3 = tick3["actions"].as_array().unwrap();
        assert!(
            actions3.iter().any(|x| x["task"] == serde_json::json!("t1")
                && x["step"] == serde_json::json!("collect")
                && x["ok"] == serde_json::json!(true)),
            "{tick3}"
        );
        assert!(
            actions3.iter().any(|x| x["task"] == serde_json::json!("t1")
                && x["step"] == serde_json::json!("submit")
                && x["ok"] == serde_json::json!(true)),
            "{tick3}"
        );
        assert!(
            actions3.iter().any(|x| x["task"] == serde_json::json!("t6")
                && x["step"] == serde_json::json!("create")
                && x["ok"] == serde_json::json!(true)),
            "{tick3}"
        );
        assert!(
            actions3.iter().any(|x| x["task"] == serde_json::json!("t6")
                && x["step"] == serde_json::json!("dispatch")
                && x["ok"] == serde_json::json!(true)),
            "{tick3}"
        );
        let t1_last = last_handoff(&a, "t1").unwrap();
        assert_eq!(
            t1_last["state"],
            serde_json::json!("submitted"),
            "{t1_last}"
        );
        assert_eq!(
            t1_last["outcome"],
            serde_json::json!("correct"),
            "{t1_last}"
        );
        assert_eq!(
            last_handoff(&a, "t6").unwrap()["state"],
            serde_json::json!("dispatched")
        );
        assert!(last_handoff(&a, "t7").is_none());

        // handoff_ready 容量统计：5 槽占满（submitted 不占）。
        let ready = a.handoff_ready("c")?;
        assert_eq!(ready["counts"]["btfly_capacity"], serde_json::json!(5));
        assert_eq!(ready["counts"]["btfly_active"], serde_json::json!(5));
        assert_eq!(ready["counts"]["btfly_queued"], serde_json::json!(0));
        assert_eq!(ready["counts"]["btfly_dispatched"], serde_json::json!(5));
        assert_eq!(ready["btfly"]["free"], serde_json::json!(0));

        // 取消 t2 交接单释放槽位：下一轮自动补 t7。
        let expected = a.verify("c", "t2")?.records.len() as u64;
        a.handoff_cancel("c", "t2", "释放槽位", "cancel-t2", expected)?;
        assert_eq!(
            last_handoff(&a, "t2").unwrap()["state"],
            serde_json::json!("cancelled")
        );
        let ready2 = a.handoff_ready("c")?;
        assert_eq!(ready2["counts"]["btfly_active"], serde_json::json!(4));
        let tick4 = a.handoff_tick("c")?;
        assert!(
            tick4["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["task"] == serde_json::json!("t7")
                    && x["step"] == serde_json::json!("create")
                    && x["ok"] == serde_json::json!(true)),
            "{tick4}"
        );
        assert_eq!(
            last_handoff(&a, "t7").unwrap()["state"],
            serde_json::json!("dispatched")
        );

        // 之后不再重复投递。
        let tick5 = a.handoff_tick("c")?;
        assert!(tick5["actions"].as_array().unwrap().is_empty(), "{tick5}");
        Ok(())
    }

    #[test]
    fn collab_dispatch_active_dispatches_all_active_without_duplicates() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        let ids = ["h1", "h2", "h3", "h4", "h5", "h6"];
        for id in ids {
            a.task("c", id, "Pwn", &format!("困难{id}"))?;
        }
        let challenges: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                serde_json::json!({
                    "id": id,
                    "name": format!("困难{id}"),
                    "value": 600 + i as u64,
                    "difficulty": "hard"
                })
            })
            .collect();
        let cache = a.base("c").join("人工解题").join("platform_tasks.json");
        fs::create_dir_all(cache.parent().unwrap())?;
        fs::write(
            &cache,
            serde_json::to_vec_pretty(&serde_json::json!({ "challenges": challenges }))?,
        )?;
        let _ = a.collab_pool("c")?;
        let sch = a.collab_schedule("c")?;
        assert_eq!(sch["active_tasks"].as_array().unwrap().len(), 5);
        let server = MockPlatform::start(Vec::new());
        let bridge = PathBuf::from(configure_auto(&a, &t, &server.url())?);
        let out = a.collab_dispatch_active("c")?;
        assert_eq!(out["ok"], serde_json::json!(true), "{out}");
        assert_eq!(out["task"], sch["active_tasks"][0]);
        assert_eq!(out["tasks"].as_array().unwrap().len(), 5);
        assert_eq!(out["occupied"], serde_json::json!(5));
        let actions = out["actions"].as_array().unwrap();
        assert_eq!(
            actions
                .iter()
                .filter(|x| x["step"] == serde_json::json!("create")
                    && x["ok"] == serde_json::json!(true))
                .count(),
            5,
            "{out}"
        );
        assert_eq!(
            actions
                .iter()
                .filter(|x| x["step"] == serde_json::json!("dispatch")
                    && x["ok"] == serde_json::json!(true))
                .count(),
            5,
            "{out}"
        );
        for task in out["tasks"].as_array().unwrap() {
            let id = task.as_str().unwrap();
            assert_eq!(
                last_handoff(&a, id).unwrap()["state"],
                serde_json::json!("dispatched")
            );
            assert!(
                bridge
                    .join("inbox")
                    .join("c")
                    .join(id)
                    .join("h0001")
                    .join("READY")
                    .is_file()
            );
        }
        // 已有活跃交接单：再次调用不重复建单/投递。
        let again = a.collab_dispatch_active("c")?;
        assert_eq!(again["ok"], serde_json::json!(true), "{again}");
        assert!(again["actions"].as_array().unwrap().is_empty(), "{again}");
        for task in out["tasks"].as_array().unwrap() {
            let id = task.as_str().unwrap();
            let view = a.handoff_view("c", id)?;
            assert_eq!(view["handoffs"].as_array().unwrap().len(), 1);
        }
        Ok(())
    }

    #[test]
    fn handoff_config_opts_defaults_auto_start_on_and_respects_explicit_false() -> Result<()> {
        let t = Temp::new();
        let a = setup(&t)?;
        let bridge = t.path().join("bridge-defaults");
        fs::create_dir_all(&bridge)?;
        let bridge_str = bridge.to_string_lossy().into_owned();
        let platform = "https://ctf.example.com";
        // 新选项缺省 auto_start_btfly：默认开启，保证交接可自动跑
        a.handoff_config_opts("c", &bridge_str, platform, "true", "{}", "cfg-default", 0)?;
        let cfg = a.handoff_conf("c")?.expect("配置已写入");
        assert!(cfg.auto, "auto 为 true 时保留");
        assert!(cfg.auto_start_btfly, "缺省 auto_start_btfly 默认 true");
        // 显式 false 必须保留
        a.handoff_config_opts(
            "c",
            &bridge_str,
            platform,
            "true",
            r#"{"auto_start_btfly":false}"#,
            "cfg-off",
            1,
        )?;
        let cfg = a.handoff_conf("c")?.expect("配置已写入");
        assert!(!cfg.auto_start_btfly, "显式 false 不得被默认值覆盖");
        // 旧配置缺少 auto / auto_start_btfly 字段：均按开启处理
        let legacy: Config =
            serde_json::from_str(r#"{"bridge":"D:\\b","platform":"https://ctf.example.com"}"#)
                .unwrap();
        assert!(legacy.auto && legacy.auto_start_btfly);
        let explicit_off: Config = serde_json::from_str(
            r#"{"bridge":"D:\\b","platform":"https://ctf.example.com","auto":false}"#,
        )
        .unwrap();
        assert!(!explicit_off.auto && explicit_off.auto_start_btfly);
        Ok(())
    }

    /// 可切换 attempt 响应的假平台：验证成功/失败/重复/未知/断连下的账本与回执。
    struct MockAttempt {
        port: u16,
        stop: std::sync::Arc<AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockAttempt {
        fn start(titles: Vec<String>, mode: &'static str) -> Self {
            use std::io::Read;
            use std::net::TcpListener;
            use std::sync::Arc;
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let handle = std::thread::spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut buf = [0u8; 4096];
                            let mut raw: Vec<u8> = Vec::new();
                            let mut head_end: Option<usize> = None;
                            while head_end.is_none() {
                                match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        head_end = raw
                                            .windows(4)
                                            .position(|w| w == b"\r\n\r\n")
                                            .map(|i| i + 4);
                                    }
                                }
                            }
                            let Some(end) = head_end else { continue };
                            let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                            let content_len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            while raw.len() < end + content_len {
                                match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                                }
                            }
                            let first = head.lines().next().unwrap_or_default().to_string();
                            if first.contains("/api/v1/challenges/attempt") {
                                if mode == "close" {
                                    drop(stream);
                                    continue;
                                }
                                let body = match mode {
                                    "pass" => serde_json::json!({
                                        "success": true,
                                        "data": {"status": "correct", "message": "ok", "data": {"is_pass": true, "is_duplicate": false, "score": 300}}
                                    }),
                                    "fail" => serde_json::json!({
                                        "success": true,
                                        "data": {"status": "incorrect", "message": "no", "data": {"is_pass": false, "is_duplicate": false}}
                                    }),
                                    "dup" => serde_json::json!({
                                        "success": true,
                                        "data": {"status": "already_solved", "data": {"is_pass": true, "is_duplicate": true}}
                                    }),
                                    _ => serde_json::json!({
                                        "success": true,
                                        "data": {"status": "weird", "data": {"is_duplicate": true}}
                                    }),
                                };
                                Self::reply(&mut stream, &body.to_string());
                            } else if first.contains("/api/bridge/status") {
                                let body = serde_json::json!({
                                    "ok": true,
                                    "config": {"race_url": "https://ccb.xctf.org.cn/api/ct/web/jeopardy_race/race/rid9"}
                                });
                                Self::reply(&mut stream, &body.to_string());
                            } else {
                                let data: Vec<Value> = titles
                                    .iter()
                                    .enumerate()
                                    .map(|(i, name)| serde_json::json!({"id": i + 1, "name": name}))
                                    .collect();
                                let body = serde_json::json!({"success": true, "data": data});
                                Self::reply(&mut stream, &body.to_string());
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                stop,
                handle: Some(handle),
            }
        }

        fn reply(stream: &mut std::net::TcpStream, body: &str) {
            use std::io::Write;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }

        fn url(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }
    }

    impl Drop for MockAttempt {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn submit_once(mode: &'static str, flag: &str) -> Result<(Temp, Archive, Value)> {
        let t = Temp::new();
        let a = setup(&t)?;
        a.task("c", "t1", "Pwn", "旗舰题")?;
        annotate_swarm_unresolved(&a, &t, "t1", "tr-1")?;
        let server = MockAttempt::start(vec!["旗舰题".to_string()], mode);
        let bridge = PathBuf::from(configure_auto(&a, &t, &server.url())?);
        let token = install_token(&a)?;
        let tick1 = a.handoff_tick("c")?;
        assert!(
            tick1["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["step"] == "dispatch"),
            "{tick1}"
        );
        let outbox = bridge.join("outbox").join("c-t1-h0001.json");
        fs::create_dir_all(outbox.parent().unwrap())?;
        fs::write(
            &outbox,
            serde_json::to_vec(&serde_json::json!({
                "handoff": "h0001",
                "contest": "c",
                "task": "t1",
                "status": "solved",
                "flag": flag
            }))?,
        )?;
        let tick2 = a.handoff_tick("c")?;
        assert!(
            tick2["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["task"] == "t1" && x["step"] == "submit"),
            "{tick2}"
        );
        let last = last_handoff(&a, "t1").unwrap();
        drop(server);
        drop(token);
        Ok((t, a, last))
    }

    #[test]
    fn handoff_submit_records_ledger_with_platform_evidence_and_never_fakes_success() -> Result<()>
    {
        // 平台明确 is_pass=true：回执 correct + 账本 verified + flag/来源/提交页证据落账。
        let (t, a, last) = submit_once("pass", "flag{first_try}")?;
        assert_eq!(last["state"], serde_json::json!("submitted"), "{last}");
        assert_eq!(last["outcome"], serde_json::json!("correct"), "{last}");
        let ledger = crate::solved::list(&t.root())?;
        assert_eq!(ledger["count"], 1, "{ledger}");
        let row = &ledger["entries"][0];
        assert_eq!(row["task_id"], "t1");
        assert_eq!(row["flag"], "flag{first_try}");
        assert_eq!(row["solver"], "btfly");
        assert_eq!(row["verified"], true);
        assert_eq!(row["is_duplicate"], false);
        assert_eq!(row["score"], 300);
        assert_eq!(
            row["submit_url"],
            "https://ccb.xctf.org.cn/saas/contest/web/contest/flag/rid9/ContestPage"
        );
        assert_eq!(row["submit_response"]["verdict"], "correct");
        assert_eq!(row["submit_response"]["is_pass"], true);
        assert!(
            !row["submit_response"]
                .to_string()
                .contains("ctfd-token-local-123456"),
            "提交证据不得包含令牌：{row}"
        );
        // 归档记录链：最新记录是平台回执且 outcome=Correct（任务视为已解出）。
        let recs = a.verify("c", "t1")?.records;
        assert!(
            matches!(
                recs.last().and_then(|r| r.annotation.clone()),
                Some(Annotation::Receipt {
                    outcome: Outcome::Correct,
                    origin: Some(ReceiptOrigin::PlatformApi),
                    ..
                })
            ),
            "回执应为 Correct：{:?}",
            recs.last().map(|r| r.annotation.clone())
        );
        drop((t, a));

        // is_pass=false：不改已解状态、不写账本、回执 incorrect。
        let (t, a, last) = submit_once("fail", "flag{wrong}")?;
        assert_eq!(last["state"], serde_json::json!("submitted"), "{last}");
        assert_eq!(last["outcome"], serde_json::json!("incorrect"), "{last}");
        assert!(
            crate::solved::read_entries(&t.root())
                .unwrap_or_default()
                .is_empty()
        );
        let recs = a.verify("c", "t1")?.records;
        assert!(matches!(
            recs.last().and_then(|r| r.annotation.clone()),
            Some(Annotation::Receipt {
                outcome: Outcome::Incorrect,
                ..
            })
        ));
        drop((t, a));

        // 仅 is_duplicate（is_pass 不明）：结论 unknown，不伪造成功。
        let (t, _a, last) = submit_once("dup_only", "flag{dup_unknown}")?;
        assert_eq!(last["outcome"], serde_json::json!("unknown"), "{last}");
        assert!(
            crate::solved::read_entries(&t.root())
                .unwrap_or_default()
                .is_empty()
        );
        drop((t, _a));

        // 网络错误/断连：回执 unknown（结果未知），不写账本。
        let (t, _a, last) = submit_once("close", "flag{net}")?;
        assert_eq!(last["outcome"], serde_json::json!("unknown"), "{last}");
        assert!(
            crate::solved::read_entries(&t.root())
                .unwrap_or_default()
                .is_empty()
        );
        drop((t, _a));

        // is_pass=true 且 is_duplicate=true：此前已解，仍 verified 并标 duplicate。
        let (t, _a, last) = submit_once("dup", "flag{already}")?;
        assert_eq!(
            last["outcome"],
            serde_json::json!("already-solved"),
            "{last}"
        );
        let ledger = crate::solved::list(&t.root())?;
        assert_eq!(ledger["count"], 1, "{ledger}");
        assert_eq!(ledger["entries"][0]["verified"], true);
        assert_eq!(ledger["entries"][0]["is_duplicate"], true);
        Ok(())
    }
}
