//! 自动复核（`auto-review-v2`）：确定性规则引擎，不调用模型、不伪造回执。
//!
//! 规则（31 号文档 §4.2 / V-P0-08，v2 降噪语义）：
//! - R1 档案完整性：档案校验通过、无损坏；
//! - R2 平台回执：每个阶段仅一种结果；最终阶段 `correct` 为通过，`incorrect` /
//!   `already-solved` / `unknown` 仍留人工；尚无回执只表示尚未解出，不算异常；
//! - R3 回执归类：无未分类回执；
//! - R4 工具结论：无「蜂群已解 vs BTFLy 未解/出错」冲突；未决（处理中/未知）与
//!   尚无已解自报只表示进行中/未解出，不算异常；
//! - R5 交接闭环：已回传但执行出错/状态缺失、状态异常仍留人工；`queued`/`dispatched`
//!   等进行中交接与已回传未解出不算异常；
//! - R6 材料硬要求：仅当本场在准备台显式勾选要求截图/视频/附件/WP 时检查缺件，
//!   未勾选时缺件只记为提醒，不阻塞。
//!
//! 结论三态：`auto-pass`（无异常且平台最终回执已正确）写入 `Review::Done`；
//! `manual-required`（存在真实异常）写入 `Review::Pending`；`unsolved`（无异常但
//! 尚未解出/尚待完成，blocking 为空）写入 `Review::Unsolved`，不生成人工复核待办。
//!
//! 审计留痕完全复用现有归档修订链：审计记录（`Source::Note`，文件名
//! `auto-review-v2.json`）与状态记录（`Annotation::Review`）都作为普通修订写入，
//! 键按 `(task, evidence_revision, rule_version)` 幂等；人工 `deferred` 或人工 `done`
//! 不被覆盖。旧版 `auto-review-v1` 审计记录仍可按 v1 规则重算验证，不被 v2 误判。
use super::*;
use ccb_domain::{HandoffStatus, Outcome, Review, ToolClaim};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// 规则版本号；写入审计记录与复核摘要标签。
pub const RULE_VERSION: &str = "auto-review-v2";
/// 旧版规则版本号：仅用于兼容校验旧审计记录。
pub const RULE_VERSION_V1: &str = "auto-review-v1";
/// 自动复核结论：通过。
pub const DECISION_AUTO_PASS: &str = "auto-pass";
/// 自动复核结论：存在真实异常，留人工。
pub const DECISION_MANUAL: &str = "manual-required";
/// 自动复核结论：尚未解出/尚待完成，不属于人工复核问题。
pub const DECISION_UNSOLVED: &str = "unsolved";
/// 审计记录 schema。
pub const AUDIT_SCHEMA: &str = "ccb-auto-review-audit/1";
/// 赛事级材料硬要求配置 schema（`<赛事目录>/auto-review.json`）。
pub const CONFIG_SCHEMA: &str = "ccb-auto-review-config/1";

const CONFIG_FILE: &str = "auto-review.json";
const AUDIT_FILENAME: &str = "auto-review-v2.json";
const STATE_FILENAME: &str = "auto-review-v2-state.txt";
const AUDIT_KEY_PREFIX: &str = "auto-review-v2-audit-";
const DONE_KEY_PREFIX: &str = "auto-review-v2-done-";
const PENDING_KEY_PREFIX: &str = "auto-review-v2-pending-";
const UNSOLVED_KEY_PREFIX: &str = "auto-review-v2-unsolved-";
const V1_AUDIT_FILENAME: &str = "auto-review-v1.json";
const V1_AUDIT_KEY_PREFIX: &str = "auto-review-v1-audit-";
const V1_DONE_KEY_PREFIX: &str = "auto-review-v1-done-";
const V1_PENDING_KEY_PREFIX: &str = "auto-review-v1-pending-";
const PASS_SUMMARY: &str = "自动复核通过 · v2";
const PASS_SUMMARY_V1: &str = "自动复核通过 · v1";
const UNSOLVED_SUMMARY: &str = "尚未解出，不属于人工复核问题 · v2";
const UNSOLVED_REASON: &str = "尚未解出，不属于人工复核问题";
const FAIL_SUMMARY_PREFIX: &str = "自动复核未通过，留人工";

const RULE_NAMES: [(&str, &str); 6] = [
    ("R1", "档案完整性"),
    ("R2", "平台回执"),
    ("R3", "回执归类"),
    ("R4", "工具结论"),
    ("R5", "交接闭环"),
    ("R6", "材料硬要求"),
];

/// 本场准备台勾选的硬性材料要求。默认全部 `false`：缺截图/视频/附件/WP 只提醒不阻塞。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AutoReviewRequirements {
    pub require_screenshot: bool,
    pub require_video: bool,
    pub require_attachment: bool,
    pub require_wp: bool,
}

/// 材料存在性（仅统计未撤销的已归档材料；WP 取 `10-WP/WP正式版.md` 非空）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AutoReviewMaterials {
    pub attachment: bool,
    pub screenshot: bool,
    pub video: bool,
    pub wp: bool,
}

/// 一条平台回执观测（按修订顺序保存）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoReceipt {
    pub stage: String,
    pub outcome: Outcome,
}

/// 一条工具自报（蜂群/BTFLy 的 ToolReport，或由 BtflyResult 归并的结论）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoToolClaim {
    pub origin: Source,
    pub claim: ToolClaim,
}

/// 交接单快照（与 `handoff::states` 推出的状态一致）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoHandoffState {
    pub id: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<HandoffStatus>,
}

/// 纯规则输入：从归档修订推导出的确定性证据快照（随审计记录一并落盘，可重算验证）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AutoReviewEvidence {
    pub archive_ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_error: Option<String>,
    pub receipts: Vec<AutoReceipt>,
    pub unclassified_receipts: u64,
    pub tool_claims: Vec<AutoToolClaim>,
    pub handoffs: Vec<AutoHandoffState>,
    pub materials: AutoReviewMaterials,
    pub requirements: AutoReviewRequirements,
}

impl AutoReviewEvidence {
    fn archive_failed(requirements: AutoReviewRequirements, error: String) -> Self {
        Self {
            archive_ok: false,
            archive_error: Some(error),
            receipts: Vec::new(),
            unclassified_receipts: 0,
            tool_claims: Vec::new(),
            handoffs: Vec::new(),
            materials: AutoReviewMaterials::default(),
            requirements,
        }
    }
}

/// 一条未通过规则（异常留人工的中文原因）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoReviewIssue {
    pub rule: String,
    pub code: String,
    pub message: String,
}

/// 单条规则的检查结论（写入审计，便于核对）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoReviewRuleResult {
    pub rule: String,
    pub name: String,
    /// `pass` / `fail` / `skip`
    pub status: String,
    pub message: String,
}

/// 自动复核结论（纯规则输出）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AutoReviewResult {
    pub rule_version: String,
    pub auto_pass: bool,
    /// `auto-pass` 或 `manual-required`
    pub decision: String,
    pub summary: String,
    /// 中文原因列表：未通过时为全部异常原因；通过时为各规则通过说明。
    pub reasons: Vec<String>,
    /// 未通过规则列表；为空即通过。
    pub blocking: Vec<AutoReviewIssue>,
    /// 不阻塞的提醒（默认主要是缺截图/视频/附件/WP）。
    pub warnings: Vec<String>,
    /// R1–R6 明细。
    pub rules: Vec<AutoReviewRuleResult>,
    pub checked_ms: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolSide {
    Solved,
    Unsolved,
    Pending,
    None,
}

impl ToolSide {
    fn from_claim(claim: Option<ToolClaim>) -> Self {
        match claim {
            None => Self::None,
            Some(ToolClaim::Confirmed) => Self::Solved,
            Some(ToolClaim::Unresolved) => Self::Unsolved,
            Some(ToolClaim::InProgress | ToolClaim::Unknown) => Self::Pending,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Solved => "已解",
            Self::Unsolved => "未解",
            Self::Pending => "未决",
            Self::None => "无自报",
        }
    }
}

fn issue(rule: &str, code: &str, message: impl Into<String>) -> AutoReviewIssue {
    AutoReviewIssue {
        rule: rule.to_string(),
        code: code.to_string(),
        message: message.into(),
    }
}

fn rule_name(rule: &str) -> &'static str {
    RULE_NAMES
        .iter()
        .find(|(id, _)| *id == rule)
        .map(|(_, name)| *name)
        .unwrap_or("")
}

fn rule_result(rule: &str, status: &str, message: impl Into<String>) -> AutoReviewRuleResult {
    AutoReviewRuleResult {
        rule: rule.to_string(),
        name: rule_name(rule).to_string(),
        status: status.to_string(),
        message: message.into(),
    }
}

fn join_issue_messages(issues: &[AutoReviewIssue]) -> String {
    issues
        .iter()
        .map(|i| i.message.as_str())
        .collect::<Vec<_>>()
        .join("；")
}

fn finish_auto_review_v1(
    issues: Vec<AutoReviewIssue>,
    warnings: Vec<String>,
    rules: Vec<AutoReviewRuleResult>,
    checked_ms: u64,
) -> AutoReviewResult {
    let auto_pass = issues.is_empty();
    let (decision, summary, reasons) = if auto_pass {
        let reasons = rules
            .iter()
            .filter(|r| r.status == "pass")
            .map(|r| r.message.clone())
            .collect::<Vec<_>>();
        (DECISION_AUTO_PASS, PASS_SUMMARY_V1.to_string(), reasons)
    } else {
        let reasons = issues.iter().map(|i| i.message.clone()).collect::<Vec<_>>();
        let summary = format!("{FAIL_SUMMARY_PREFIX}（{} 项异常）", issues.len());
        (DECISION_MANUAL, summary, reasons)
    };
    AutoReviewResult {
        rule_version: RULE_VERSION_V1.to_string(),
        auto_pass,
        decision: decision.to_string(),
        summary,
        reasons,
        blocking: issues,
        warnings,
        rules,
        checked_ms,
    }
}

/// 纯规则评估（旧版 v1）：仅用于兼容重算历史审计记录。
fn evaluate_auto_review_v1(evidence: &AutoReviewEvidence, checked_ms: u64) -> AutoReviewResult {
    let mut issues: Vec<AutoReviewIssue> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut rules: Vec<AutoReviewRuleResult> = Vec::new();

    // R1 档案完整性：档案校验未通过时不再继续，避免基于不可信证据下结论。
    if !evidence.archive_ok {
        let detail = evidence
            .archive_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let message = match detail {
            Some(e) => format!("R1 档案完整性：档案校验未通过，存在数据丢失风险（{e}）"),
            None => "R1 档案完整性：档案校验未通过，存在数据丢失风险".to_string(),
        };
        issues.push(issue("R1", "archive-integrity", message.clone()));
        rules.push(rule_result("R1", "fail", message));
        for (id, _) in RULE_NAMES.iter().skip(1) {
            rules.push(rule_result(
                id,
                "skip",
                format!("{id} 未检查：档案完整性未通过"),
            ));
        }
        return finish_auto_review_v1(issues, warnings, rules, checked_ms);
    }
    rules.push(rule_result(
        "R1",
        "pass",
        "R1 档案完整性：档案校验通过，无损坏",
    ));

    // R2 平台回执：每个阶段仅一种结果；最终阶段必须为 correct。
    let mut r2_issues: Vec<AutoReviewIssue> = Vec::new();
    let mut r2_pass: Option<String> = None;
    if evidence.receipts.is_empty() {
        r2_issues.push(issue(
            "R2",
            "no-receipt",
            "R2 平台回执：尚无平台回执，无法确认提交结果",
        ));
    } else {
        let mut order: Vec<&str> = Vec::new();
        let mut outcomes: BTreeMap<&str, BTreeSet<Outcome>> = BTreeMap::new();
        for obs in &evidence.receipts {
            let stage = obs.stage.as_str();
            if !outcomes.contains_key(stage) {
                order.push(stage);
            }
            outcomes.entry(stage).or_default().insert(obs.outcome);
        }
        let mut conflicts: Vec<String> = Vec::new();
        for stage in &order {
            if let Some(set) = outcomes.get(*stage)
                && set.len() > 1
            {
                let labels = set.iter().map(|o| o.label()).collect::<Vec<_>>().join("、");
                conflicts.push(format!("{stage}（{labels}）"));
            }
        }
        if !conflicts.is_empty() {
            r2_issues.push(issue(
                "R2",
                "receipt-conflict",
                format!(
                    "R2 平台回执：阶段 {} 出现多种结果，回执冲突，需人工核对",
                    conflicts.join("；")
                ),
            ));
        }
        let last_stage = evidence
            .receipts
            .last()
            .map(|o| o.stage.as_str())
            .unwrap_or_default();
        if let Some(set) = outcomes.get(last_stage)
            && set.len() == 1
        {
            let outcome = *set.iter().next().expect("唯一结果");
            match outcome {
                    Outcome::Correct => {
                        r2_pass = Some(format!(
                            "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，各阶段仅一种结果",
                            outcome.label()
                        ));
                    }
                    Outcome::Incorrect => r2_issues.push(issue(
                        "R2",
                        "final-incorrect",
                        format!(
                            "R2 平台回执：最终阶段 {last_stage} 回执为「{}」（flag 错误），需人工复核",
                            outcome.label()
                        ),
                    )),
                    Outcome::AlreadySolved => r2_issues.push(issue(
                        "R2",
                        "final-already-solved",
                        format!(
                            "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，非本次提交正确，需人工确认",
                            outcome.label()
                        ),
                    )),
                    Outcome::Unknown => r2_issues.push(issue(
                        "R2",
                        "final-unknown",
                        format!(
                            "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，需人工核对",
                            outcome.label()
                        ),
                    )),
                }
        }
    }
    if r2_issues.is_empty() {
        rules.push(rule_result(
            "R2",
            "pass",
            r2_pass.unwrap_or_else(|| "R2 平台回执：检查通过".to_string()),
        ));
    } else {
        rules.push(rule_result("R2", "fail", join_issue_messages(&r2_issues)));
        issues.extend(r2_issues);
    }

    // R3 回执归类：不得存在未分类回执。
    if evidence.unclassified_receipts > 0 {
        let message = format!(
            "R3 回执归类：存在 {} 份未分类回执，请补分类后再自动复核",
            evidence.unclassified_receipts
        );
        issues.push(issue("R3", "unclassified-receipts", message.clone()));
        rules.push(rule_result("R3", "fail", message));
    } else {
        rules.push(rule_result("R3", "pass", "R3 回执归类：无未分类回执"));
    }

    // R4 工具结论：至少一条已解自报（蜂群或 BTFLy），无未决/冲突自报。
    let latest = |origin: Source| -> Option<ToolClaim> {
        evidence
            .tool_claims
            .iter()
            .rev()
            .find(|c| c.origin == origin)
            .map(|c| c.claim)
    };
    let swarm = ToolSide::from_claim(latest(Source::Swarm));
    let btfl = ToolSide::from_claim(latest(Source::Btfly));
    let mut r4_issues: Vec<AutoReviewIssue> = Vec::new();
    if swarm == ToolSide::Pending || btfl == ToolSide::Pending {
        let detail = format!("蜂群：{}，BTFLy：{}", swarm.label(), btfl.label());
        r4_issues.push(issue(
            "R4",
            "tool-pending",
            format!("R4 工具结论：存在未决工具自报（{detail}），需人工确认"),
        ));
    }
    if swarm == ToolSide::Solved && btfl == ToolSide::Unsolved {
        r4_issues.push(issue(
            "R4",
            "tool-conflict",
            "R4 工具结论：蜂群自报已解，但 BTFLy 回传未解或出错，两方结论冲突，需人工核对",
        ));
    }
    let solved = swarm == ToolSide::Solved || btfl == ToolSide::Solved;
    if !solved && r4_issues.is_empty() {
        r4_issues.push(issue(
            "R4",
            "no-solved-tool-report",
            "R4 工具结论：没有已解的工具自报（蜂群与 BTFLy 均未自报成功），需人工复核",
        ));
    }
    if r4_issues.is_empty() {
        let message = match (swarm, btfl) {
            (ToolSide::Unsolved, ToolSide::Solved) => {
                "R4 工具结论：蜂群自报未解后由 BTFLy 交接解出，无未决或冲突自报"
            }
            (_, ToolSide::Solved) => "R4 工具结论：BTFLy 自报已解，无未决或冲突自报",
            (ToolSide::Solved, _) => "R4 工具结论：蜂群自报已解，无未决或冲突自报",
            _ => "R4 工具结论：存在已解工具自报",
        };
        rules.push(rule_result("R4", "pass", message));
    } else {
        rules.push(rule_result("R4", "fail", join_issue_messages(&r4_issues)));
        issues.extend(r4_issues);
    }

    // R5 交接闭环：不得有卡在待处理/阻塞的交接单。
    let mut r5_issues: Vec<AutoReviewIssue> = Vec::new();
    for h in &evidence.handoffs {
        match h.state.as_str() {
            "queued" => r5_issues.push(issue(
                "R5",
                "handoff-open",
                format!("R5 交接闭环：交接单 {} 待投递，尚未完成", h.id),
            )),
            "dispatched" => r5_issues.push(issue(
                "R5",
                "handoff-open",
                format!("R5 交接闭环：交接单 {} 已投递，等待 BTFLy 回传", h.id),
            )),
            "returned" => match h.status {
                Some(HandoffStatus::Solved) => {}
                Some(status) => r5_issues.push(issue(
                    "R5",
                    "handoff-unsolved",
                    format!(
                        "R5 交接闭环：交接单 {} 已回传但「{}」，需人工处理或重试",
                        h.id,
                        status.label()
                    ),
                )),
                None => r5_issues.push(issue(
                    "R5",
                    "handoff-unsolved",
                    format!("R5 交接闭环：交接单 {} 已回传但状态缺失，需人工核对", h.id),
                )),
            },
            "submitted" | "cancelled" => {}
            other => r5_issues.push(issue(
                "R5",
                "handoff-unknown",
                format!(
                    "R5 交接闭环：交接单 {} 状态异常（{other}），需人工核对",
                    h.id
                ),
            )),
        }
    }
    if r5_issues.is_empty() {
        let message = if evidence.handoffs.is_empty() {
            "R5 交接闭环：无交接单"
        } else {
            "R5 交接闭环：交接单均已闭环"
        };
        rules.push(rule_result("R5", "pass", message));
    } else {
        rules.push(rule_result("R5", "fail", join_issue_messages(&r5_issues)));
        issues.extend(r5_issues);
    }

    // R6 材料硬要求：勾选才阻塞，否则缺件只提醒。
    let mut r6_issues: Vec<AutoReviewIssue> = Vec::new();
    let mut r6_warnings: Vec<String> = Vec::new();
    let req = &evidence.requirements;
    let mat = &evidence.materials;
    let checks: [(&str, bool, bool, &str, &str); 4] = [
        (
            "attachment",
            req.require_attachment,
            mat.attachment,
            "R6 材料硬要求：本场勾选要求附件，但尚未登记附件材料",
            "提醒：尚未登记附件（本场未勾选硬要求，不阻塞）",
        ),
        (
            "screenshot",
            req.require_screenshot,
            mat.screenshot,
            "R6 材料硬要求：本场勾选要求截图，但尚未登记截图",
            "提醒：尚未登记截图（本场未勾选硬要求，不阻塞）",
        ),
        (
            "video",
            req.require_video,
            mat.video,
            "R6 材料硬要求：本场勾选要求视频，但尚未登记录像索引",
            "提醒：尚未登记录像索引（本场未勾选硬要求，不阻塞）",
        ),
        (
            "wp",
            req.require_wp,
            mat.wp,
            "R6 材料硬要求：本场勾选要求 WP 正式稿，但尚未形成 WP 正式稿",
            "提醒：尚未形成 WP 正式稿（本场未勾选硬要求，不阻塞）",
        ),
    ];
    for (code, required, present, block_msg, warn_msg) in checks {
        if !present {
            if required {
                r6_issues.push(issue("R6", &format!("missing-{code}"), block_msg));
            } else {
                r6_warnings.push(warn_msg.to_string());
            }
        }
    }
    warnings.extend(r6_warnings.iter().cloned());
    if r6_issues.is_empty() {
        let message = if r6_warnings.is_empty() {
            "R6 材料硬要求：硬性材料要求均满足".to_string()
        } else {
            format!(
                "R6 材料硬要求：未触发硬性要求，缺件仅提醒（{} 项）",
                r6_warnings.len()
            )
        };
        rules.push(rule_result("R6", "pass", message));
    } else {
        rules.push(rule_result("R6", "fail", join_issue_messages(&r6_issues)));
        issues.extend(r6_issues);
    }

    finish_auto_review_v1(issues, warnings, rules, checked_ms)
}

/// v2 结论收敛：有阻塞异常 → manual-required；无异常且平台最终回执已正确 → auto-pass；
/// 无异常但尚未解出/尚待完成 → unsolved（blocking 为空，不生成人工复核待办）。
fn finish_auto_review(
    issues: Vec<AutoReviewIssue>,
    warnings: Vec<String>,
    rules: Vec<AutoReviewRuleResult>,
    checked_ms: u64,
    confirmed_solved: bool,
) -> AutoReviewResult {
    let (auto_pass, decision, summary, reasons) = if !issues.is_empty() {
        let reasons = issues.iter().map(|i| i.message.clone()).collect::<Vec<_>>();
        let summary = format!("{FAIL_SUMMARY_PREFIX}（{} 项异常）", issues.len());
        (false, DECISION_MANUAL, summary, reasons)
    } else if confirmed_solved {
        let reasons = rules
            .iter()
            .filter(|r| r.status == "pass")
            .map(|r| r.message.clone())
            .collect::<Vec<_>>();
        (true, DECISION_AUTO_PASS, PASS_SUMMARY.to_string(), reasons)
    } else {
        let mut reasons = vec![UNSOLVED_REASON.to_string()];
        reasons.extend(
            rules
                .iter()
                .filter(|r| r.status == "skip")
                .map(|r| r.message.clone()),
        );
        (
            false,
            DECISION_UNSOLVED,
            UNSOLVED_SUMMARY.to_string(),
            reasons,
        )
    };
    AutoReviewResult {
        rule_version: RULE_VERSION.to_string(),
        auto_pass,
        decision: decision.to_string(),
        summary,
        reasons,
        blocking: issues,
        warnings,
        rules,
        checked_ms,
    }
}

/// v2 纯规则评估：给定证据快照与检查时间（Unix 毫秒），按 `auto-review-v2`
/// 返回三态结论（auto-pass / manual-required / unsolved）。
pub fn evaluate_auto_review(evidence: &AutoReviewEvidence, checked_ms: u64) -> AutoReviewResult {
    let mut issues: Vec<AutoReviewIssue> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut rules: Vec<AutoReviewRuleResult> = Vec::new();

    // R1 档案完整性：档案校验未通过时不再继续，避免基于不可信证据下结论。
    if !evidence.archive_ok {
        let detail = evidence
            .archive_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let message = match detail {
            Some(e) => format!("R1 档案完整性：档案校验未通过，存在数据丢失风险（{e}）"),
            None => "R1 档案完整性：档案校验未通过，存在数据丢失风险".to_string(),
        };
        issues.push(issue("R1", "archive-integrity", message.clone()));
        rules.push(rule_result("R1", "fail", message));
        for (id, _) in RULE_NAMES.iter().skip(1) {
            rules.push(rule_result(
                id,
                "skip",
                format!("{id} 未检查：档案完整性未通过"),
            ));
        }
        return finish_auto_review(issues, warnings, rules, checked_ms, false);
    }
    rules.push(rule_result(
        "R1",
        "pass",
        "R1 档案完整性：档案校验通过，无损坏",
    ));

    // R2 平台回执：阶段冲突、最终错误/此前已解/结果未知仍留人工；尚无回执仅表示未解出。
    let mut r2_issues: Vec<AutoReviewIssue> = Vec::new();
    let mut r2_pass: Option<String> = None;
    let mut r2_skip: Option<String> = None;
    if evidence.receipts.is_empty() {
        r2_skip = Some("R2 平台回执：尚无平台回执，尚未解出（不属于人工复核问题）".to_string());
    } else {
        let mut order: Vec<&str> = Vec::new();
        let mut outcomes: BTreeMap<&str, BTreeSet<Outcome>> = BTreeMap::new();
        for obs in &evidence.receipts {
            let stage = obs.stage.as_str();
            if !outcomes.contains_key(stage) {
                order.push(stage);
            }
            outcomes.entry(stage).or_default().insert(obs.outcome);
        }
        let mut conflicts: Vec<String> = Vec::new();
        for stage in &order {
            if let Some(set) = outcomes.get(*stage)
                && set.len() > 1
            {
                let labels = set.iter().map(|o| o.label()).collect::<Vec<_>>().join("、");
                conflicts.push(format!("{stage}（{labels}）"));
            }
        }
        if !conflicts.is_empty() {
            r2_issues.push(issue(
                "R2",
                "receipt-conflict",
                format!(
                    "R2 平台回执：阶段 {} 出现多种结果，回执冲突，需人工核对",
                    conflicts.join("；")
                ),
            ));
        }
        let last_stage = evidence
            .receipts
            .last()
            .map(|o| o.stage.as_str())
            .unwrap_or_default();
        if let Some(set) = outcomes.get(last_stage)
            && set.len() == 1
        {
            let outcome = *set.iter().next().expect("唯一结果");
            match outcome {
                Outcome::Correct => {
                    r2_pass = Some(format!(
                        "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，各阶段仅一种结果",
                        outcome.label()
                    ));
                }
                Outcome::Incorrect => r2_issues.push(issue(
                    "R2",
                    "final-incorrect",
                    format!(
                        "R2 平台回执：最终阶段 {last_stage} 回执为「{}」（flag 错误），需人工复核",
                        outcome.label()
                    ),
                )),
                Outcome::AlreadySolved => r2_issues.push(issue(
                    "R2",
                    "final-already-solved",
                    format!(
                        "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，非本次提交正确，需人工确认",
                        outcome.label()
                    ),
                )),
                Outcome::Unknown => r2_issues.push(issue(
                    "R2",
                    "final-unknown",
                    format!(
                        "R2 平台回执：最终阶段 {last_stage} 回执为「{}」，需人工核对",
                        outcome.label()
                    ),
                )),
            }
        }
    }
    let confirmed_solved = r2_issues.is_empty() && r2_pass.is_some();
    if let Some(message) = &r2_pass
        && r2_issues.is_empty()
    {
        rules.push(rule_result("R2", "pass", message.clone()));
    } else if !r2_issues.is_empty() {
        rules.push(rule_result("R2", "fail", join_issue_messages(&r2_issues)));
        issues.extend(r2_issues);
    } else {
        rules.push(rule_result(
            "R2",
            "skip",
            r2_skip.unwrap_or_else(|| "R2 平台回执：等待最终结果".to_string()),
        ));
    }

    // R3 回执归类：不得存在未分类回执。
    if evidence.unclassified_receipts > 0 {
        let message = format!(
            "R3 回执归类：存在 {} 份未分类回执，请补分类后再自动复核",
            evidence.unclassified_receipts
        );
        issues.push(issue("R3", "unclassified-receipts", message.clone()));
        rules.push(rule_result("R3", "fail", message));
    } else {
        rules.push(rule_result("R3", "pass", "R3 回执归类：无未分类回执"));
    }

    // R4 工具结论：仅两方结论冲突留人工；未决/尚无已解自报属于进行中或未解出。
    let latest = |origin: Source| -> Option<ToolClaim> {
        evidence
            .tool_claims
            .iter()
            .rev()
            .find(|c| c.origin == origin)
            .map(|c| c.claim)
    };
    let swarm = ToolSide::from_claim(latest(Source::Swarm));
    let btfl = ToolSide::from_claim(latest(Source::Btfly));
    let mut r4_issues: Vec<AutoReviewIssue> = Vec::new();
    if swarm == ToolSide::Solved && btfl == ToolSide::Unsolved {
        r4_issues.push(issue(
            "R4",
            "tool-conflict",
            "R4 工具结论：蜂群自报已解，但 BTFLy 回传未解或出错，两方结论冲突，需人工核对",
        ));
    }
    let solved = swarm == ToolSide::Solved || btfl == ToolSide::Solved;
    if !r4_issues.is_empty() {
        rules.push(rule_result("R4", "fail", join_issue_messages(&r4_issues)));
        issues.extend(r4_issues);
    } else if solved {
        let message = match (swarm, btfl) {
            (ToolSide::Unsolved, ToolSide::Solved) => {
                "R4 工具结论：蜂群自报未解后由 BTFLy 交接解出，无冲突自报"
            }
            (_, ToolSide::Solved) => "R4 工具结论：BTFLy 自报已解，无冲突自报",
            (ToolSide::Solved, _) => "R4 工具结论：蜂群自报已解，无冲突自报",
            _ => "R4 工具结论：存在已解工具自报",
        };
        rules.push(rule_result("R4", "pass", message));
    } else if confirmed_solved {
        rules.push(rule_result(
            "R4",
            "pass",
            "R4 工具结论：无已解工具自报，但平台最终回执已判定正确",
        ));
    } else if swarm == ToolSide::Pending || btfl == ToolSide::Pending {
        let detail = format!("蜂群：{}，BTFLy：{}", swarm.label(), btfl.label());
        rules.push(rule_result(
            "R4",
            "skip",
            format!("R4 工具结论：工具自报未决（{detail}），进行中，不属于人工复核问题"),
        ));
    } else {
        rules.push(rule_result(
            "R4",
            "skip",
            "R4 工具结论：尚无已解工具自报，尚未解出（不属于人工复核问题）",
        ));
    }

    // R5 交接闭环：执行出错/状态缺失/状态异常留人工；进行中与已回传未解出不算异常。
    let mut r5_issues: Vec<AutoReviewIssue> = Vec::new();
    let mut r5_pending: Vec<String> = Vec::new();
    for h in &evidence.handoffs {
        match h.state.as_str() {
            "queued" => r5_pending.push(format!("交接单 {} 待投递（进行中）", h.id)),
            "dispatched" => {
                r5_pending.push(format!("交接单 {} 已投递待回传（进行中）", h.id));
            }
            "returned" => match h.status {
                Some(HandoffStatus::Solved) => {}
                Some(HandoffStatus::Unsolved) => r5_pending.push(format!(
                    "交接单 {} 已回传未解出（不属于人工复核问题）",
                    h.id
                )),
                Some(HandoffStatus::Error) => r5_issues.push(issue(
                    "R5",
                    "handoff-failed",
                    format!(
                        "R5 交接闭环：交接单 {} 已回传但「{}」，执行失败，需人工处理或重试",
                        h.id,
                        HandoffStatus::Error.label()
                    ),
                )),
                None => r5_issues.push(issue(
                    "R5",
                    "handoff-abnormal",
                    format!("R5 交接闭环：交接单 {} 已回传但状态缺失，需人工核对", h.id),
                )),
            },
            "submitted" | "cancelled" => {}
            other => r5_issues.push(issue(
                "R5",
                "handoff-unknown",
                format!(
                    "R5 交接闭环：交接单 {} 状态异常（{other}），需人工核对",
                    h.id
                ),
            )),
        }
    }
    if !r5_issues.is_empty() {
        rules.push(rule_result("R5", "fail", join_issue_messages(&r5_issues)));
        issues.extend(r5_issues);
    } else if !r5_pending.is_empty() {
        rules.push(rule_result(
            "R5",
            "skip",
            format!("R5 交接闭环：{}（非人工复核问题）", r5_pending.join("；")),
        ));
    } else {
        let message = if evidence.handoffs.is_empty() {
            "R5 交接闭环：无交接单"
        } else {
            "R5 交接闭环：交接单均已闭环"
        };
        rules.push(rule_result("R5", "pass", message));
    }

    // R6 材料硬要求：勾选才阻塞，否则缺件只提醒。
    let mut r6_issues: Vec<AutoReviewIssue> = Vec::new();
    let mut r6_warnings: Vec<String> = Vec::new();
    let req = &evidence.requirements;
    let mat = &evidence.materials;
    let checks: [(&str, bool, bool, &str, &str); 4] = [
        (
            "attachment",
            req.require_attachment,
            mat.attachment,
            "R6 材料硬要求：本场勾选要求附件，但尚未登记附件材料",
            "提醒：尚未登记附件（本场未勾选硬要求，不阻塞）",
        ),
        (
            "screenshot",
            req.require_screenshot,
            mat.screenshot,
            "R6 材料硬要求：本场勾选要求截图，但尚未登记截图",
            "提醒：尚未登记截图（本场未勾选硬要求，不阻塞）",
        ),
        (
            "video",
            req.require_video,
            mat.video,
            "R6 材料硬要求：本场勾选要求视频，但尚未登记录像索引",
            "提醒：尚未登记录像索引（本场未勾选硬要求，不阻塞）",
        ),
        (
            "wp",
            req.require_wp,
            mat.wp,
            "R6 材料硬要求：本场勾选要求 WP 正式稿，但尚未形成 WP 正式稿",
            "提醒：尚未形成 WP 正式稿（本场未勾选硬要求，不阻塞）",
        ),
    ];
    for (code, required, present, block_msg, warn_msg) in checks {
        if !present {
            if required {
                r6_issues.push(issue("R6", &format!("missing-{code}"), block_msg));
            } else {
                r6_warnings.push(warn_msg.to_string());
            }
        }
    }
    warnings.extend(r6_warnings.iter().cloned());
    if r6_issues.is_empty() {
        let message = if r6_warnings.is_empty() {
            "R6 材料硬要求：硬性材料要求均满足".to_string()
        } else {
            format!(
                "R6 材料硬要求：未触发硬性要求，缺件仅提醒（{} 项）",
                r6_warnings.len()
            )
        };
        rules.push(rule_result("R6", "pass", message));
    } else {
        rules.push(rule_result("R6", "fail", join_issue_messages(&r6_issues)));
        issues.extend(r6_issues);
    }

    finish_auto_review(issues, warnings, rules, checked_ms, confirmed_solved)
}

/// 重算并验证一条审计记录：证据快照、规则版本与派生字段必须与对应规则版本一致
/// （`auto-review-v2` 用 v2 规则，旧 `auto-review-v1` 审计仍按 v1 规则重算）。
/// 成功返回重算得到的结论。
pub fn verify_auto_review_audit(audit: &Value) -> Result<AutoReviewResult> {
    require(
        audit["schema"] == json!(AUDIT_SCHEMA),
        "自动复核审计记录版本不符",
    )?;
    let version = audit["rule_version"]
        .as_str()
        .filter(|v| *v == RULE_VERSION || *v == RULE_VERSION_V1)
        .ok_or("自动复核规则版本不符")?;
    require(
        audit["executor"] == json!("system"),
        "自动复核审计执行者不符",
    )?;
    require(
        valid_id(audit["contest"].as_str().unwrap_or_default())
            && valid_id(audit["task"].as_str().unwrap_or_default()),
        "自动复核审计归属无效",
    )?;
    require(
        audit["evidence_revision"].as_u64().is_some(),
        "自动复核审计证据修订号无效",
    )?;
    let checked_ms = audit["checked_ms"].as_u64().ok_or("自动复核审计时间无效")?;
    let evidence: AutoReviewEvidence = serde_json::from_value(audit["evidence"].clone())
        .map_err(|_| "自动复核审计证据快照格式不正确")?;
    let expected = if version == RULE_VERSION_V1 {
        evaluate_auto_review_v1(&evidence, checked_ms)
    } else {
        evaluate_auto_review(&evidence, checked_ms)
    };
    require(expected.rule_version == version, "自动复核规则版本不符")?;
    require(
        audit["auto_pass"] == json!(expected.auto_pass),
        "自动复核审计结论与规则重算不一致",
    )?;
    require(
        audit["decision"] == json!(expected.decision),
        "自动复核审计判定与规则重算不一致",
    )?;
    require(
        audit["summary"] == json!(expected.summary),
        "自动复核审计摘要与规则重算不一致",
    )?;
    require(
        audit["reasons"] == serde_json::to_value(&expected.reasons)?,
        "自动复核审计原因与规则重算不一致",
    )?;
    require(
        audit["blocking"] == serde_json::to_value(&expected.blocking)?,
        "自动复核审计异常列表与规则重算不一致",
    )?;
    require(
        audit["warnings"] == serde_json::to_value(&expected.warnings)?,
        "自动复核审计提醒与规则重算不一致",
    )?;
    require(
        audit["rules"] == serde_json::to_value(&expected.rules)?,
        "自动复核审计规则明细与规则重算不一致",
    )?;
    Ok(expected)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    #[serde(default = "default_config_schema")]
    schema: String,
    #[serde(default)]
    require_screenshot: bool,
    #[serde(default)]
    require_video: bool,
    #[serde(default)]
    require_attachment: bool,
    #[serde(default)]
    require_wp: bool,
}

fn default_config_schema() -> String {
    CONFIG_SCHEMA.to_string()
}

impl ConfigFile {
    fn requirements(&self) -> AutoReviewRequirements {
        AutoReviewRequirements {
            require_screenshot: self.require_screenshot,
            require_video: self.require_video,
            require_attachment: self.require_attachment,
            require_wp: self.require_wp,
        }
    }
}

#[derive(Clone, Copy)]
struct ReviewInfo {
    state: Option<Review>,
    auto: bool,
    revision: Option<u64>,
}

fn auto_review_state_key(key: &str) -> bool {
    [
        DONE_KEY_PREFIX,
        PENDING_KEY_PREFIX,
        UNSOLVED_KEY_PREFIX,
        V1_DONE_KEY_PREFIX,
        V1_PENDING_KEY_PREFIX,
    ]
    .iter()
    .any(|prefix| key.starts_with(prefix))
}

fn review_info(b: &Bundle) -> ReviewInfo {
    let mut info = ReviewInfo {
        state: None,
        auto: false,
        revision: None,
    };
    for r in &b.records {
        if let Some(Annotation::Review { state }) = &r.annotation {
            info = ReviewInfo {
                state: Some(*state),
                auto: auto_review_state_key(&r.key),
                revision: Some(r.revision),
            };
        }
    }
    info
}

fn review_source(info: ReviewInfo) -> Value {
    match info.state {
        None => Value::Null,
        Some(_) if info.auto => json!("auto"),
        Some(_) => json!("human"),
    }
}

fn review_label(info: ReviewInfo) -> String {
    match info.state {
        None => "未登记".to_string(),
        Some(Review::Done) if info.auto => PASS_SUMMARY.to_string(),
        Some(Review::Pending) if info.auto => "自动复核异常 · 待人工".to_string(),
        Some(state) => state.label().to_string(),
    }
}

fn is_audit_record(r: &Record) -> bool {
    r.source == Source::Note
        && r.annotation.is_none()
        && ((r.filename == AUDIT_FILENAME && r.key.starts_with(AUDIT_KEY_PREFIX))
            || (r.filename == V1_AUDIT_FILENAME && r.key.starts_with(V1_AUDIT_KEY_PREFIX)))
}

/// 证据修订号：最近一条“非人工/自动复核记录、非自动复核审计记录”的修订。
/// 材料导入、回执、工具自报、交接变化都会推进它；人工复核与自动复核自身的写入不会。
fn evidence_revision(b: &Bundle) -> u64 {
    b.records
        .iter()
        .rev()
        .find(|r| !matches!(&r.annotation, Some(Annotation::Review { .. })) && !is_audit_record(r))
        .map(|r| r.revision)
        .unwrap_or(0)
}

/// 自动复核输出面向用户/CLI，绝不携带本机绝对路径：把看似绝对路径的空白分词替换为占位符。
fn redact_local_paths(text: &str) -> String {
    fn looks_abs(word: &str) -> bool {
        let b = word.as_bytes();
        if b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/')
        {
            return true;
        }
        if word.starts_with("\\\\") {
            return true;
        }
        word.starts_with('/') && word.len() > 1 && !word.starts_with("//")
    }
    text.split_whitespace()
        .map(|word| {
            let core = word.trim_end_matches([')', ']', '}', ',', ';', '。', '；']);
            if looks_abs(core) {
                let suffix = &word[core.len()..];
                format!("<本机路径>{suffix}")
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 材料硬要求的稳定指纹：要求变化而证据修订未变时用于区分审计幂等键。
fn requirements_fingerprint(req: &AutoReviewRequirements) -> String {
    let raw = serde_json::to_string(req).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in raw.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 从已验证的 Bundle 推导规则证据快照。
fn evidence_from_bundle(
    b: &Bundle,
    path: &Path,
    requirements: AutoReviewRequirements,
) -> AutoReviewEvidence {
    let mut evidence = AutoReviewEvidence {
        archive_ok: true,
        archive_error: None,
        receipts: Vec::new(),
        unclassified_receipts: 0,
        tool_claims: Vec::new(),
        handoffs: Vec::new(),
        materials: AutoReviewMaterials::default(),
        requirements,
    };
    for r in &b.records {
        match &r.annotation {
            Some(Annotation::Receipt { stage, outcome, .. }) => {
                evidence.receipts.push(AutoReceipt {
                    stage: stage.clone(),
                    outcome: *outcome,
                });
            }
            Some(Annotation::ToolReport { origin, claim, .. }) => {
                evidence.tool_claims.push(AutoToolClaim {
                    origin: *origin,
                    claim: *claim,
                });
            }
            Some(Annotation::BtflyResult { status, .. }) => {
                evidence.tool_claims.push(AutoToolClaim {
                    origin: Source::Btfly,
                    claim: if matches!(status, HandoffStatus::Solved) {
                        ToolClaim::Confirmed
                    } else {
                        ToolClaim::Unresolved
                    },
                });
            }
            None if r.source == Source::Receipt => evidence.unclassified_receipts += 1,
            _ => {}
        }
        if !b.withdrawn(r.revision) {
            match r.source {
                Source::Attachment => evidence.materials.attachment = true,
                Source::Screenshot => evidence.materials.screenshot = true,
                Source::Video => evidence.materials.video = true,
                _ => {}
            }
        }
    }
    evidence.handoffs = crate::handoff::states(b)
        .into_iter()
        .map(|row| AutoHandoffState {
            id: row.id,
            state: row.state,
            status: row.status,
        })
        .collect();
    let formal = path.join(FORMAL);
    evidence.materials.wp = fs::metadata(&formal).is_ok_and(|m| m.is_file() && m.len() > 0);
    evidence
}

fn state_text(decision: &str, evidence_revision: u64, result: &AutoReviewResult) -> String {
    match decision {
        DECISION_AUTO_PASS => format!(
            "{PASS_SUMMARY}（规则版本 {RULE_VERSION}，证据修订 {evidence_revision}，执行者 system）\n"
        ),
        DECISION_UNSOLVED => {
            let mut text = format!(
                "{UNSOLVED_REASON}（规则版本 {RULE_VERSION}，证据修订 {evidence_revision}，执行者 system）：\n"
            );
            for rule in result.rules.iter().filter(|r| r.status == "skip") {
                text.push_str(&format!("- [{}] {}\n", rule.rule, rule.message));
            }
            text
        }
        _ => {
            let mut text = format!(
                "自动复核未通过，留人工（规则版本 {RULE_VERSION}，证据修订 {evidence_revision}，执行者 system）：\n"
            );
            for issue in &result.blocking {
                text.push_str(&format!("- [{}] {}\n", issue.rule, issue.message));
            }
            text
        }
    }
}

impl Archive {
    fn auto_review_contest_base(&self, c: &str) -> Result<PathBuf> {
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

    /// 读取本场准备台的材料硬要求；未配置时全部为 `false`（缺件只提醒）。
    /// 对全部赛事执行一次自动复核（幂等；供后台调度线程调用，异常逐题记录不中断）。
    pub fn auto_review_all(&self) -> Result<Value> {
        let contests_dir = self.root.join("contests");
        let mut contests: Vec<String> = Vec::new();
        if let Ok(entries) = fs::read_dir(&contests_dir) {
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                if let Ok(meta) = serde_json::from_slice::<Value>(
                    &fs::read(entry.path().join("contest.json")).unwrap_or_default(),
                ) && let Some(c) = meta["id"].as_str()
                {
                    contests.push(c.to_string());
                }
            }
        }
        contests.sort();
        let mut results = Vec::new();
        for c in contests {
            match self.auto_review_contest(&c) {
                Ok(v) => results.push(v),
                Err(e) => results.push(serde_json::json!({"contest": c, "error": e.to_string()})),
            }
        }
        Ok(serde_json::json!({"at_ms": now(), "results": results}))
    }

    pub fn auto_review_requirements(&self, c: &str) -> Result<AutoReviewRequirements> {
        let base = self.auto_review_contest_base(c)?;
        let path = base.join(CONFIG_FILE);
        if !path.try_exists()? {
            return Ok(AutoReviewRequirements::default());
        }
        local(&path)?;
        let cfg: ConfigFile = json(&path)?;
        require(cfg.schema == CONFIG_SCHEMA, "自动复核配置版本不兼容")?;
        Ok(cfg.requirements())
    }

    /// 保存本场准备台的材料硬要求（幂等覆盖，不写修订链）。
    /// 输入为 JSON 对象，字段 `require_screenshot/require_video/require_attachment/require_wp`，
    /// `schema` 可省略，若提供必须为 `ccb-auto-review-config/1`。
    pub fn auto_review_requirements_set(&self, c: &str, data: &str) -> Result<Value> {
        require(data.len() <= 4096, "自动复核配置过长")?;
        let cfg: ConfigFile = serde_json::from_str(data).map_err(|_| "自动复核配置格式不正确")?;
        require(cfg.schema == CONFIG_SCHEMA, "自动复核配置版本不兼容")?;
        let base = self.auto_review_contest_base(c)?;
        let path = base.join(CONFIG_FILE);
        if path.try_exists()? {
            local(&path)?;
        }
        store_json(&path, &cfg)?;
        Ok(json!({"contest": c, "requirements": cfg.requirements()}))
    }

    /// 只读评估：完整校验档案并按 `auto-review-v2` 返回结构化结论（不写入任何记录）。
    ///
    /// 返回字段包含 `rule_version/auto_pass/decision/summary/reasons/blocking/warnings/rules/checked_ms`，
    /// 以及 `contest/task/executor/archive_ok/archive_error/requirements`、`head`、
    /// `archive_revision`、`evidence_revision`、`review`、`review_source`、
    /// `review_label`、`review_revision`、`last_audit_revision`、`last_audit_ms`。
    /// 档案校验失败时仍返回结构化结论（R1 阻塞，其余规则 skip），不返回 `Err`。
    pub fn auto_review_status(&self, c: &str, t: &str) -> Result<Value> {
        let requirements = self.auto_review_requirements(c)?;
        let path = self.find(c, t)?;
        let (evidence, archive_error, bundle) = match verified_bundle(&path, true) {
            Ok(b) => {
                require(b.task.contest == c && b.task.id == t, "题目身份已改变")?;
                let ev = evidence_from_bundle(&b, &path, requirements.clone());
                (ev, None, Some(b))
            }
            Err(err) => {
                let message = redact_local_paths(&err.to_string());
                (
                    AutoReviewEvidence::archive_failed(requirements.clone(), message.clone()),
                    Some(message),
                    None,
                )
            }
        };
        let result = evaluate_auto_review(&evidence, now());
        let mut value = serde_json::to_value(&result)?;
        value["contest"] = json!(c);
        value["task"] = json!(t);
        value["executor"] = json!("system");
        value["archive_ok"] = json!(evidence.archive_ok);
        value["archive_error"] = match &archive_error {
            Some(e) => json!(e),
            None => Value::Null,
        };
        value["requirements"] = serde_json::to_value(&requirements)?;
        if let Some(b) = &bundle {
            let info = review_info(b);
            value["head"] = json!(b.head);
            value["archive_revision"] = json!(b.records.len());
            value["evidence_revision"] = json!(evidence_revision(b));
            value["review"] = serde_json::to_value(info.state)?;
            value["review_source"] = review_source(info);
            value["review_revision"] = json!(info.revision);
            value["review_label"] = json!(review_label(info));
            match b.records.iter().rev().find(|r| is_audit_record(r)) {
                Some(r) => {
                    value["last_audit_revision"] = json!(r.revision);
                    value["last_audit_ms"] = json!(r.saved_ms);
                }
                None => {
                    value["last_audit_revision"] = Value::Null;
                    value["last_audit_ms"] = Value::Null;
                }
            }
        } else {
            value["head"] = Value::Null;
            value["archive_revision"] = Value::Null;
            value["evidence_revision"] = Value::Null;
            value["review"] = Value::Null;
            value["review_source"] = Value::Null;
            value["review_revision"] = Value::Null;
            value["review_label"] = json!("未登记");
            value["last_audit_revision"] = Value::Null;
            value["last_audit_ms"] = Value::Null;
        }
        Ok(value)
    }

    /// 执行自动复核并落盘留痕（全部通过现有归档修订链写入，键幂等）。
    ///
    /// - 无异常且平台最终回执已正确（`auto-pass`）→ 写 `Review::Done`；
    /// - 存在真实异常（`manual-required`）且无人为保护 → `null`/自动 `done`/自动 `unsolved`
    ///   置为 `Review::Pending`，`pending/in-review` 保持；
    /// - 无异常但尚未解出/尚待完成（`unsolved`）→ 写 `Review::Unsolved`，不写 `Review::Pending`，
    ///   不生成人工复核待办；人工已置为 `pending/in-review` 时保持人工状态；
    /// - 人工 `deferred` 或人工 `done` → 不覆盖，`action` 为 `skipped-human` / `kept-human`；
    /// - 每次评估（按 `(task, evidence_revision, rule_version)` 仅首次）写一条审计记录
    ///   （`Source::Note`、`auto-review-v2.json`，含规则版本、检查结果、证据修订号、时间、执行者 system）。
    ///
    /// 返回审计记录字段及 `persisted/already_processed/audit_revision/audit_saved_ms`、
    /// `review/review_source/review_label`。重复触发返回已存审计（`already_processed=true`）
    /// 且不新增修订。
    pub fn auto_review_run(&self, c: &str, t: &str) -> Result<Value> {
        let requirements = self.auto_review_requirements(c)?;
        let _ = self.find(c, t)?;
        let (p, b) = match self.prepare_commit(c, t) {
            Ok(v) => v,
            Err(err) => {
                let message = redact_local_paths(&err.to_string());
                let evidence =
                    AutoReviewEvidence::archive_failed(requirements.clone(), message.clone());
                let result = evaluate_auto_review(&evidence, now());
                let mut value = serde_json::to_value(&result)?;
                value["contest"] = json!(c);
                value["task"] = json!(t);
                value["executor"] = json!("system");
                value["archive_ok"] = json!(false);
                value["archive_error"] = json!(message);
                value["requirements"] = serde_json::to_value(&requirements)?;
                value["action"] = json!("archive-failed");
                value["state_written"] = json!(false);
                value["review_before"] = Value::Null;
                value["review_after"] = Value::Null;
                value["persisted"] = json!(false);
                value["already_processed"] = json!(false);
                value["audit_revision"] = Value::Null;
                value["review"] = Value::Null;
                value["review_source"] = Value::Null;
                value["review_label"] = json!("未登记");
                return Ok(value);
            }
        };
        require(b.task.contest == c && b.task.id == t, "题目身份已改变")?;
        let e = evidence_revision(&b);
        let base_key = format!("{AUDIT_KEY_PREFIX}{e}");
        let mut audit_key = base_key.clone();
        if let Some(record) = b.records.iter().find(|r| r.key == base_key) {
            require(is_audit_record(record), "自动复核审计记录冲突")?;
            let mut value: Value = serde_json::from_slice(&fs::read(p.join(record.path()))?)?;
            verify_auto_review_audit(&value)?;
            let stored_reqs: Option<AutoReviewRequirements> = value
                .get("requirements")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok());
            let info_before = review_info(&b);
            let human_protected = matches!(info_before.state, Some(Review::Deferred))
                || (matches!(info_before.state, Some(Review::Done)) && !info_before.auto);
            // 人工已复核（deferred / 人工 done）的题不受自动复核要求变化影响，沿用历史审计。
            let mut stale = stored_reqs.as_ref() != Some(&requirements) && !human_protected;
            if stale {
                // 要求变化但证据修订未变：先按当前要求重算结论；结论不变则沿用旧审计（幂等），
                // 结论翻转（例如加严后旧自动通过不再成立）才让旧审计失效并重新审计。
                let current = evaluate_auto_review(
                    &evidence_from_bundle(&b, &p, requirements.clone()),
                    now(),
                );
                stale = current.decision != value["decision"].as_str().unwrap_or_default();
            }
            if !stale {
                let info = review_info(&b);
                value["archive_ok"] = json!(true);
                value["persisted"] = json!(true);
                value["already_processed"] = json!(true);
                value["state_written"] = json!(false);
                value["audit_revision"] = json!(record.revision);
                value["audit_saved_ms"] = json!(record.saved_ms);
                value["review"] = serde_json::to_value(info.state)?;
                value["review_source"] = review_source(info);
                value["review_label"] = json!(review_label(info));
                return Ok(value);
            }
            // 要求变化导致结论翻转：用要求指纹区分新审计键，重新评估。
            audit_key = format!("{base_key}-r{}", requirements_fingerprint(&requirements));
            if let Some(record2) = b.records.iter().find(|r| r.key == audit_key) {
                require(is_audit_record(record2), "自动复核审计记录冲突")?;
                let mut value2: Value = serde_json::from_slice(&fs::read(p.join(record2.path()))?)?;
                verify_auto_review_audit(&value2)?;
                let stored2: Option<AutoReviewRequirements> = value2
                    .get("requirements")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok());
                if stored2.as_ref() == Some(&requirements) {
                    let info = review_info(&b);
                    value2["archive_ok"] = json!(true);
                    value2["persisted"] = json!(true);
                    value2["already_processed"] = json!(true);
                    value2["state_written"] = json!(false);
                    value2["audit_revision"] = json!(record2.revision);
                    value2["audit_saved_ms"] = json!(record2.saved_ms);
                    value2["review"] = serde_json::to_value(info.state)?;
                    value2["review_source"] = review_source(info);
                    value2["review_label"] = json!(review_label(info));
                    return Ok(value2);
                }
                audit_key = format!("{audit_key}-t{}", now());
            }
        }

        let evidence = evidence_from_bundle(&b, &p, requirements.clone());
        let result = evaluate_auto_review(&evidence, now());
        let info = review_info(&b);
        let review_before = info.state;
        let protected = matches!(review_before, Some(Review::Deferred))
            || (matches!(review_before, Some(Review::Done)) && !info.auto);
        enum Target {
            Done,
            Pending,
            Unsolved,
        }
        let human_hold = matches!(
            review_before,
            Some(Review::Pending) | Some(Review::InReview)
        ) && !info.auto;
        let (action, target): (&str, Option<Target>) = if result.auto_pass {
            if protected {
                ("skipped-human", None)
            } else if matches!(review_before, Some(Review::Done)) {
                // 之前由自动复核写入 done，本次证据仍通过：只需补写审计。
                (DECISION_AUTO_PASS, None)
            } else {
                (DECISION_AUTO_PASS, Some(Target::Done))
            }
        } else if protected {
            ("kept-human", None)
        } else if result.decision == DECISION_MANUAL {
            match review_before {
                Some(Review::Pending) | Some(Review::InReview) => (DECISION_MANUAL, None),
                None | Some(Review::Done) | Some(Review::Unsolved) => {
                    (DECISION_MANUAL, Some(Target::Pending))
                }
                Some(Review::Deferred) => unreachable!("deferred 已按人工保护处理"),
            }
        } else if human_hold {
            // 人工已置为待复核/复核中：保持人工状态，不把未解出判为自动未解出。
            (DECISION_UNSOLVED, None)
        } else if matches!(review_before, Some(Review::Unsolved)) && info.auto {
            // 之前已由自动复核写入未解出：只需补写审计。
            (DECISION_UNSOLVED, None)
        } else {
            (DECISION_UNSOLVED, Some(Target::Unsolved))
        };

        let mut state_written = false;
        let mut review_after = review_before;
        if let Some(target) = target {
            let (state, key) = match target {
                Target::Done => (Review::Done, format!("{DONE_KEY_PREFIX}{e}")),
                Target::Pending => (Review::Pending, format!("{PENDING_KEY_PREFIX}{e}")),
                Target::Unsolved => (Review::Unsolved, format!("{UNSOLVED_KEY_PREFIX}{e}")),
            };
            let already = match b.records.iter().find(|r| r.key == key) {
                Some(existing) => {
                    require(
                        matches!(&existing.annotation, Some(Annotation::Review { state: s }) if *s == state),
                        "自动复核状态记录冲突",
                    )?;
                    true
                }
                None => false,
            };
            if !already {
                let text = state_text(&result.decision, e, &result);
                let (p1, b1) = self.prepare_commit(c, t)?;
                let expected = b1.records.len() as u64;
                self.store(
                    (p1, b1),
                    (Source::Note, Some(Annotation::Review { state })),
                    Material::Inline(STATE_FILENAME.to_owned(), text.into_bytes()),
                    &key,
                    expected,
                )?;
                state_written = true;
            }
            review_after = Some(state);
        }

        let audit = json!({
            "schema": AUDIT_SCHEMA,
            "rule_version": RULE_VERSION,
            "contest": c,
            "task": t,
            "executor": "system",
            "evidence_revision": e,
            "archive_revision": b.records.len(),
            "head": b.head,
            "checked_ms": result.checked_ms,
            "auto_pass": result.auto_pass,
            "decision": result.decision,
            "summary": result.summary,
            "reasons": result.reasons,
            "blocking": result.blocking,
            "warnings": result.warnings,
            "rules": result.rules,
            "action": action,
            "review_before": review_before,
            "review_after": review_after,
            "state_written": state_written,
            "requirements": requirements,
            "evidence": evidence,
        });
        let bytes = serde_json::to_vec_pretty(&audit)?;
        let (p2, b2) = self.prepare_commit(c, t)?;
        let expected = b2.records.len() as u64;
        let record = self.store(
            (p2, b2),
            (Source::Note, None),
            Material::Inline(AUDIT_FILENAME.to_owned(), bytes),
            &audit_key,
            expected,
        )?;
        let mut value = audit;
        value["archive_ok"] = json!(true);
        value["persisted"] = json!(true);
        value["already_processed"] = json!(false);
        value["audit_revision"] = json!(record.revision);
        value["audit_saved_ms"] = json!(record.saved_ms);
        let (_, latest) = self.prepare_commit(c, t)?;
        let info = review_info(&latest);
        value["review"] = serde_json::to_value(info.state)?;
        value["review_source"] = review_source(info);
        value["review_label"] = json!(review_label(info));
        Ok(value)
    }

    /// 读取最近一条自动复核审计记录并重新验证（规则重算 + 归档修订链校验）。
    pub fn auto_review_audit(&self, c: &str, t: &str) -> Result<Value> {
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, true)?;
        require(b.task.contest == c && b.task.id == t, "题目身份已改变")?;
        let record = b
            .records
            .iter()
            .rev()
            .find(|r| is_audit_record(r))
            .ok_or("该题尚无自动复核审计记录")?;
        let audit: Value = serde_json::from_slice(&fs::read(path.join(record.path()))?)?;
        let recomputed = verify_auto_review_audit(&audit)?;
        Ok(json!({
            "found": true,
            "valid": true,
            "revision": record.revision,
            "saved_ms": record.saved_ms,
            "sha256": record.sha256,
            "rule_version": recomputed.rule_version,
            "auto_pass": recomputed.auto_pass,
            "decision": recomputed.decision,
            "audit": audit,
        }))
    }

    /// 对本场全部题目执行自动复核（准备台“自动复核全部”入口）；返回汇总与逐题结果。
    pub fn auto_review_contest(&self, c: &str) -> Result<Value> {
        let requirements = self.auto_review_requirements(c)?;
        let started = now();
        let paths = self.contest_paths(c)?;
        let mut items: Vec<Value> = Vec::new();
        let (mut passed, mut manual, mut unsolved, mut skipped, mut failed) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        for p in paths {
            let item = match verified_bundle(&p, true) {
                Ok(b) => {
                    let t = b.task.id.clone();
                    match self.auto_review_run(c, &t) {
                        Ok(v) => v,
                        Err(e) => json!({
                            "contest": c,
                            "task": t,
                            "rule_version": RULE_VERSION,
                            "auto_pass": false,
                            "decision": "manual-required",
                            "summary": format!("{FAIL_SUMMARY_PREFIX}（执行失败）"),
                            "reasons": [format!("自动复核执行失败：{e}")],
                            "blocking": [{"rule": "R1", "code": "run-failed", "message": format!("自动复核执行失败：{e}")}],
                            "warnings": [],
                            "rules": [],
                            "action": "error",
                            "persisted": false,
                            "already_processed": false,
                        }),
                    }
                }
                Err(e) => {
                    let task = json::<Task>(&p.join("task.json"))
                        .ok()
                        .map(|t| t.id)
                        .unwrap_or_default();
                    let err_text = redact_local_paths(&e.to_string());
                    json!({
                        "contest": c,
                        "task": task,
                        "rule_version": RULE_VERSION,
                        "auto_pass": false,
                        "decision": "manual-required",
                        "summary": format!("{FAIL_SUMMARY_PREFIX}（档案完整性异常）"),
                        "reasons": [format!("R1 档案完整性：档案校验未通过，存在数据丢失风险（{err_text}）")],
                        "blocking": [{"rule": "R1", "code": "archive-integrity", "message": format!("R1 档案完整性：档案校验未通过，存在数据丢失风险（{err_text}）")}],
                        "warnings": [],
                        "rules": [],
                        "action": "archive-failed",
                        "persisted": false,
                        "already_processed": false,
                    })
                }
            };
            match item["action"].as_str().unwrap_or_default() {
                "auto-pass" => passed += 1,
                "manual-required" => manual += 1,
                "unsolved" => unsolved += 1,
                "skipped-human" | "kept-human" => skipped += 1,
                _ => failed += 1,
            }
            items.push(item);
        }
        let elapsed_ms = now().saturating_sub(started);
        Ok(json!({
            "contest": c,
            "rule_version": RULE_VERSION,
            "total": items.len(),
            "auto_passed": passed,
            "manual_required": manual,
            "unsolved": unsolved,
            "skipped_human": skipped,
            "errors": failed,
            "elapsed_ms": elapsed_ms,
            "requirements": requirements,
            "items": items,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn passing_evidence() -> AutoReviewEvidence {
        AutoReviewEvidence {
            archive_ok: true,
            archive_error: None,
            receipts: vec![AutoReceipt {
                stage: "platform-h0001".into(),
                outcome: Outcome::Correct,
            }],
            unclassified_receipts: 0,
            tool_claims: vec![
                AutoToolClaim {
                    origin: Source::Swarm,
                    claim: ToolClaim::Unresolved,
                },
                AutoToolClaim {
                    origin: Source::Btfly,
                    claim: ToolClaim::Confirmed,
                },
            ],
            handoffs: vec![AutoHandoffState {
                id: "h0001".into(),
                state: "submitted".into(),
                status: Some(HandoffStatus::Solved),
            }],
            materials: AutoReviewMaterials {
                attachment: true,
                screenshot: false,
                video: true,
                wp: false,
            },
            requirements: AutoReviewRequirements::default(),
        }
    }

    #[test]
    fn auto_review_evaluate_passes_handoff_v04_boundary() -> Result<()> {
        let evidence = passing_evidence();
        let result = evaluate_auto_review(&evidence, 12345);
        assert_eq!(result.rule_version, RULE_VERSION);
        assert!(result.auto_pass, "{:?}", result.blocking);
        assert_eq!(result.decision, "auto-pass");
        assert_eq!(result.summary, PASS_SUMMARY);
        assert!(result.blocking.is_empty());
        assert_eq!(result.reasons.len(), 6);
        assert_eq!(result.checked_ms, 12345);
        assert!(result.warnings.iter().any(|w| w.contains("截图")));
        assert!(result.warnings.iter().any(|w| w.contains("WP")));
        assert_eq!(result.rules.len(), 6);
        assert!(result.rules.iter().all(|r| r.status == "pass"));
        let serialized = serde_json::to_value(&result)?;
        assert_eq!(serialized["auto_pass"], json!(true));
        assert_eq!(serialized["checked_ms"], json!(12345));
        Ok(())
    }

    #[test]
    fn auto_review_evaluate_blocks_receipt_conflict() -> Result<()> {
        let mut evidence = passing_evidence();
        evidence.receipts.push(AutoReceipt {
            stage: "platform-h0001".into(),
            outcome: Outcome::Incorrect,
        });
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, "manual-required");
        assert!(result.summary.starts_with(FAIL_SUMMARY_PREFIX));
        assert!(
            result
                .blocking
                .iter()
                .any(|b| b.rule == "R2" && b.code == "receipt-conflict")
        );
        assert!(result.reasons.iter().any(|r| r.contains("冲突")));
        Ok(())
    }

    #[test]
    fn auto_review_evaluate_missing_receipt_is_unsolved_not_manual() {
        let mut evidence = passing_evidence();
        evidence.receipts.clear();
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass, "无回执不得自动通过");
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert_ne!(result.decision, DECISION_MANUAL);
        assert!(result.blocking.is_empty(), "纯未解出不得产生阻塞项");
        assert_eq!(result.summary, UNSOLVED_SUMMARY);
        assert!(
            result
                .reasons
                .iter()
                .any(|r| r.contains("尚未解出，不属于人工复核问题")),
            "{:?}",
            result.reasons
        );
        let r2 = result.rules.iter().find(|r| r.rule == "R2").unwrap();
        assert_eq!(r2.status, "skip");
        assert!(!r2.message.contains("需人工"));

        // 未解出 + 未决工具自报：仍为 unsolved，不转人工
        let mut evidence = passing_evidence();
        evidence.receipts.clear();
        evidence.tool_claims = vec![AutoToolClaim {
            origin: Source::Swarm,
            claim: ToolClaim::InProgress,
        }];
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert!(result.blocking.is_empty(), "{:?}", result.blocking);
        let r4 = result.rules.iter().find(|r| r.rule == "R4").unwrap();
        assert_eq!(r4.status, "skip");

        // 进行中的交接单（queued/dispatched）不算异常
        for state in ["queued", "dispatched"] {
            let mut evidence = passing_evidence();
            evidence.receipts.clear();
            evidence.tool_claims.clear();
            evidence.handoffs[0].state = state.into();
            evidence.handoffs[0].status = None;
            let result = evaluate_auto_review(&evidence, 1);
            assert!(!result.auto_pass, "{state}");
            assert_eq!(result.decision, DECISION_UNSOLVED, "{state}");
            assert!(result.blocking.is_empty(), "{state}: {:?}", result.blocking);
            let r5 = result.rules.iter().find(|r| r.rule == "R5").unwrap();
            assert_eq!(r5.status, "skip", "{state}");
        }

        // 交接已回传未解出：不是异常（无已解冲突时）
        let mut evidence = passing_evidence();
        evidence.receipts.clear();
        evidence.tool_claims.clear();
        evidence.handoffs[0].state = "returned".into();
        evidence.handoffs[0].status = Some(HandoffStatus::Unsolved);
        let result = evaluate_auto_review(&evidence, 1);
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert!(result.blocking.is_empty(), "{:?}", result.blocking);
    }

    #[test]
    fn auto_review_evaluate_blocks_unclassified_receipts() {
        let mut evidence = passing_evidence();
        evidence.unclassified_receipts = 2;
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert!(
            result
                .blocking
                .iter()
                .any(|b| b.rule == "R3" && b.code == "unclassified-receipts")
        );
        assert!(result.reasons.iter().any(|r| r.contains("未分类")));
    }

    #[test]
    fn auto_review_evaluate_blocks_handoff_error_and_abnormal_states() {
        for (state, status, code) in [
            ("returned", Some(HandoffStatus::Error), "handoff-failed"),
            ("returned", None, "handoff-abnormal"),
            ("blocked", None, "handoff-unknown"),
            ("mystery", Some(HandoffStatus::Solved), "handoff-unknown"),
        ] {
            let mut evidence = passing_evidence();
            evidence.receipts.clear();
            evidence.tool_claims.clear();
            evidence.handoffs[0].state = state.into();
            evidence.handoffs[0].status = status;
            let result = evaluate_auto_review(&evidence, 1);
            assert!(!result.auto_pass, "{state}");
            assert_eq!(result.decision, DECISION_MANUAL, "{state}");
            assert!(
                result
                    .blocking
                    .iter()
                    .any(|b| b.rule == "R5" && b.code == code),
                "{state}: {:?}",
                result.blocking
            );
            assert!(result.reasons.iter().any(|r| r.contains("R5 交接闭环")));
        }
        // 已闭环的交接单不阻塞
        for (state, status) in [
            ("cancelled", Some(HandoffStatus::Solved)),
            ("submitted", Some(HandoffStatus::Solved)),
            ("returned", Some(HandoffStatus::Solved)),
        ] {
            let mut evidence = passing_evidence();
            evidence.handoffs[0].state = state.into();
            evidence.handoffs[0].status = status;
            let result = evaluate_auto_review(&evidence, 1);
            assert!(result.auto_pass, "{state}: {:?}", result.blocking);
        }
    }

    #[test]
    fn auto_review_evaluate_blocks_missing_hard_material() {
        let mut evidence = passing_evidence();
        evidence.materials = AutoReviewMaterials::default();
        evidence.requirements = AutoReviewRequirements {
            require_screenshot: true,
            require_video: true,
            require_attachment: true,
            require_wp: true,
        };
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        for code in [
            "missing-attachment",
            "missing-screenshot",
            "missing-video",
            "missing-wp",
        ] {
            assert!(
                result
                    .blocking
                    .iter()
                    .any(|b| b.rule == "R6" && b.code == code),
                "{code}"
            );
        }
        assert!(result.warnings.is_empty());

        // 未勾选时缺截图/视频/WP 只提醒不阻塞
        let result = evaluate_auto_review(&passing_evidence(), 1);
        assert!(result.auto_pass);
        assert!(result.warnings.iter().any(|w| w.contains("截图")));
        assert!(result.warnings.iter().any(|w| w.contains("WP")));
    }

    #[test]
    fn auto_review_evaluate_blocks_non_correct_final_receipts() {
        for (outcome, code) in [
            (Outcome::Incorrect, "final-incorrect"),
            (Outcome::AlreadySolved, "final-already-solved"),
            (Outcome::Unknown, "final-unknown"),
        ] {
            let mut evidence = passing_evidence();
            evidence.receipts = vec![AutoReceipt {
                stage: "platform-h0001".into(),
                outcome,
            }];
            let result = evaluate_auto_review(&evidence, 1);
            assert!(!result.auto_pass);
            assert!(
                result
                    .blocking
                    .iter()
                    .any(|b| b.rule == "R2" && b.code == code),
                "{code}"
            );
        }
        // 前序阶段失败后最终阶段 correct：各阶段仅一种结果且最终 correct。
        let mut evidence = passing_evidence();
        evidence.receipts = vec![
            AutoReceipt {
                stage: "stage-1".into(),
                outcome: Outcome::Incorrect,
            },
            AutoReceipt {
                stage: "stage-2".into(),
                outcome: Outcome::Correct,
            },
        ];
        assert!(evaluate_auto_review(&evidence, 1).auto_pass);
    }

    #[test]
    fn auto_review_evaluate_checks_tool_conclusions() {
        // 无已解自报且无平台回执 → 尚未解出，不产生人工复核阻塞项
        let mut evidence = passing_evidence();
        evidence.tool_claims.clear();
        evidence.receipts.clear();
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert!(result.blocking.is_empty(), "{:?}", result.blocking);
        assert_eq!(
            result.rules.iter().find(|r| r.rule == "R4").unwrap().status,
            "skip"
        );

        // 未决工具自报（InProgress）+ 无回执 → 进行中，不转人工
        let mut evidence = passing_evidence();
        evidence.receipts.clear();
        evidence.tool_claims = vec![AutoToolClaim {
            origin: Source::Swarm,
            claim: ToolClaim::InProgress,
        }];
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert!(result.blocking.is_empty(), "{:?}", result.blocking);
        assert_eq!(
            result.rules.iter().find(|r| r.rule == "R4").unwrap().status,
            "skip"
        );
        assert_eq!(
            result.rules.iter().find(|r| r.rule == "R2").unwrap().status,
            "skip"
        );

        // 工具自报已解，但平台回执未确认 → 仍未解出（非人工复核问题）
        let mut evidence = passing_evidence();
        evidence.receipts.clear();
        evidence.tool_claims = vec![AutoToolClaim {
            origin: Source::Swarm,
            claim: ToolClaim::Confirmed,
        }];
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, DECISION_UNSOLVED);
        assert!(result.blocking.is_empty(), "{:?}", result.blocking);
        assert_eq!(
            result.rules.iter().find(|r| r.rule == "R4").unwrap().status,
            "pass"
        );

        // 蜂群已解 + BTFLy 未解/出错 → 真实结论冲突，必须拦人工
        let mut evidence = passing_evidence();
        evidence.tool_claims = vec![
            AutoToolClaim {
                origin: Source::Swarm,
                claim: ToolClaim::Confirmed,
            },
            AutoToolClaim {
                origin: Source::Btfly,
                claim: ToolClaim::Unresolved,
            },
        ];
        let result = evaluate_auto_review(&evidence, 1);
        assert!(!result.auto_pass);
        assert_eq!(result.decision, DECISION_MANUAL);
        assert!(
            result
                .blocking
                .iter()
                .any(|b| b.rule == "R4" && b.code == "tool-conflict")
        );

        // 蜂群未解后由 BTFLy 解出 → 不冲突
        let mut evidence = passing_evidence();
        evidence.tool_claims = vec![
            AutoToolClaim {
                origin: Source::Swarm,
                claim: ToolClaim::Unresolved,
            },
            AutoToolClaim {
                origin: Source::Btfly,
                claim: ToolClaim::Confirmed,
            },
        ];
        assert!(evaluate_auto_review(&evidence, 1).auto_pass);
    }

    #[test]
    fn auto_review_evaluate_archive_failure_stops_other_rules() {
        let evidence = AutoReviewEvidence::archive_failed(
            AutoReviewRequirements::default(),
            "清单不一致".into(),
        );
        let result = evaluate_auto_review(&evidence, 9);
        assert!(!result.auto_pass);
        assert_eq!(result.blocking.len(), 1);
        assert_eq!(result.blocking[0].rule, "R1");
        assert!(result.blocking[0].message.contains("清单不一致"));
        assert_eq!(result.rules.len(), 6);
        assert_eq!(result.rules[0].status, "fail");
        assert!(result.rules[1..].iter().all(|r| r.status == "skip"));
    }

    #[test]
    fn auto_review_audit_round_trip_is_verifiable() -> Result<()> {
        let evidence = passing_evidence();
        let result = evaluate_auto_review(&evidence, 777);
        let requirements = evidence.requirements.clone();
        let audit = json!({
            "schema": AUDIT_SCHEMA,
            "rule_version": RULE_VERSION,
            "contest": "c",
            "task": "t1",
            "executor": "system",
            "evidence_revision": 4,
            "archive_revision": 4,
            "head": "0".repeat(64),
            "checked_ms": 777,
            "auto_pass": result.auto_pass,
            "decision": result.decision,
            "summary": result.summary,
            "reasons": result.reasons,
            "blocking": result.blocking,
            "warnings": result.warnings,
            "rules": result.rules,
            "action": "auto-pass",
            "review_before": null,
            "review_after": "done",
            "state_written": true,
            "requirements": requirements,
            "evidence": evidence,
        });
        assert!(verify_auto_review_audit(&audit)?.auto_pass);

        let mut tampered = audit.clone();
        tampered["auto_pass"] = json!(false);
        assert!(verify_auto_review_audit(&tampered).is_err());

        let mut tampered = audit.clone();
        tampered["blocking"] = json!([{"rule":"R2","code":"no-receipt","message":"伪造"}]);
        assert!(verify_auto_review_audit(&tampered).is_err());

        let mut tampered = audit;
        tampered["evidence"]["unclassified_receipts"] = json!(3);
        assert!(verify_auto_review_audit(&tampered).is_err());
        Ok(())
    }

    fn memory_record(
        revision: u64,
        source: Source,
        filename: &str,
        key: &str,
        annotation: Option<Annotation>,
    ) -> Record {
        Record {
            schema: SCHEMA,
            contest: "c".into(),
            task: "t1".into(),
            revision,
            previous: "0".repeat(64),
            key: key.into(),
            source,
            filename: filename.into(),
            sha256: "a".repeat(64),
            size: 1,
            saved_ms: revision,
            annotation,
        }
    }

    #[test]
    fn auto_review_bundle_evidence_and_revision_rules() -> Result<()> {
        let mut records = vec![
            memory_record(
                1,
                Source::Receipt,
                "r1.json",
                "k1",
                Some(Annotation::Receipt {
                    stage: "s1".into(),
                    outcome: Outcome::Correct,
                    origin: None,
                    official_ms: None,
                    handoff: None,
                }),
            ),
            memory_record(2, Source::Screenshot, "s.png", "k2", None),
            memory_record(
                3,
                Source::Note,
                "review.txt",
                "manual-review",
                Some(Annotation::Review {
                    state: Review::Done,
                }),
            ),
            memory_record(
                4,
                Source::Note,
                AUDIT_FILENAME,
                &format!("{AUDIT_KEY_PREFIX}2"),
                None,
            ),
        ];
        let bundle = Bundle {
            task: Task {
                workspace: None,
                schema: SCHEMA,
                contest: "c".into(),
                id: "t1".into(),
                title: "题".into(),
                category: "web".into(),
                created_ms: 1,
            },
            records: records.clone(),
            head: "f".repeat(64),
        };
        assert_eq!(evidence_revision(&bundle), 2);
        let info = review_info(&bundle);
        assert_eq!(info.state, Some(Review::Done));
        assert!(!info.auto);
        assert_eq!(review_label(info), "队员已结束");
        assert_eq!(review_source(info), json!("human"));

        let evidence = evidence_from_bundle(
            &bundle,
            Path::new("no-such-task-dir"),
            AutoReviewRequirements::default(),
        );
        assert!(evidence.archive_ok);
        assert_eq!(evidence.receipts.len(), 1);
        assert_eq!(evidence.receipts[0].stage, "s1");
        assert_eq!(evidence.unclassified_receipts, 0);
        assert!(evidence.materials.screenshot);
        assert!(!evidence.materials.video);
        assert!(!evidence.materials.wp);

        // 自动状态记录可被识别，且同样不改变证据修订号
        records.push(memory_record(
            5,
            Source::Note,
            STATE_FILENAME,
            &format!("{DONE_KEY_PREFIX}2"),
            Some(Annotation::Review {
                state: Review::Done,
            }),
        ));
        let bundle = Bundle { records, ..bundle };
        assert_eq!(evidence_revision(&bundle), 2);
        let info = review_info(&bundle);
        assert!(info.auto);
        assert_eq!(review_label(info), PASS_SUMMARY);
        assert_eq!(review_source(info), json!("auto"));

        // 未分类回执计数
        let unclassified = Bundle {
            task: bundle.task.clone(),
            records: vec![memory_record(1, Source::Receipt, "raw.json", "k9", None)],
            head: "f".repeat(64),
        };
        let evidence = evidence_from_bundle(
            &unclassified,
            Path::new("no-such-task-dir"),
            AutoReviewRequirements::default(),
        );
        assert_eq!(evidence.unclassified_receipts, 1);
        Ok(())
    }

    static SEQ: AtomicU64 = AtomicU64::new(0);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Result<Self> {
            let dir = std::env::temp_dir().join(format!(
                "ccb auto-review-{}-{}-{}",
                std::process::id(),
                now(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir)?;
            Ok(Self(dir))
        }
        fn root(&self) -> PathBuf {
            self.0.join("工作 区")
        }
        fn file(&self, name: &str) -> Result<PathBuf> {
            let p = self.0.join(name);
            write_new(&p, b"auto-review evidence")?;
            Ok(p)
        }
        fn setup(&self) -> Result<Archive> {
            let a = Archive::init(&self.root())?;
            a.contest("c", "赛事")?;
            a.task("c", "t1", "web", "题目一")?;
            Ok(a)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("ccb auto-review-"))
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn receipt_note(stage: &str, outcome: Outcome) -> Annotation {
        Annotation::Receipt {
            stage: stage.into(),
            outcome,
            origin: None,
            official_ms: None,
            handoff: None,
        }
    }

    fn tool_note(origin: Source, run: &str, stage: &str, claim: ToolClaim) -> Annotation {
        Annotation::ToolReport {
            origin,
            run: run.into(),
            stage: stage.into(),
            claim,
        }
    }

    #[test]
    fn auto_review_archive_run_persists_audit_and_is_idempotent() -> Result<()> {
        let f = Temp::new()?;
        let a = f.setup()?;
        let note = f.file("证据.txt")?;
        a.annotate(
            "c",
            "t1",
            receipt_note("stage1", Outcome::Correct),
            &note,
            "rcpt-1",
            0,
        )?;
        a.annotate(
            "c",
            "t1",
            tool_note(Source::Swarm, "run1", "stage1", ToolClaim::Confirmed),
            &note,
            "tool-1",
            1,
        )?;

        let status = a.auto_review_status("c", "t1")?;
        assert_eq!(status["rule_version"], json!(RULE_VERSION));
        assert_eq!(status["auto_pass"], json!(true));
        assert_eq!(status["decision"], json!("auto-pass"));
        assert_eq!(status["summary"], json!(PASS_SUMMARY));
        assert!(status["blocking"].as_array().is_some_and(|v| v.is_empty()));
        assert!(status["warnings"].as_array().is_some_and(|v| {
            v.iter()
                .any(|w| w.as_str().is_some_and(|s| s.contains("截图")))
        }));
        assert_eq!(status["review"], Value::Null);
        assert_eq!(status["review_source"], Value::Null);
        assert_eq!(status["evidence_revision"], json!(2));
        assert_eq!(status["archive_revision"], json!(2));
        assert_eq!(status["head"], json!(a.verify("c", "t1")?.head));
        // 只读状态评估不写入任何记录
        assert_eq!(a.verify("c", "t1")?.records.len(), 2);

        let run = a.auto_review_run("c", "t1")?;
        assert_eq!(run["auto_pass"], json!(true));
        assert_eq!(run["action"], json!("auto-pass"));
        assert_eq!(run["state_written"], json!(true));
        assert_eq!(run["already_processed"], json!(false));
        assert_eq!(run["persisted"], json!(true));
        assert_eq!(run["audit_revision"], json!(4));
        assert_eq!(run["review_before"], Value::Null);
        assert_eq!(run["review_after"], json!("done"));
        assert_eq!(run["executor"], json!("system"));
        assert_eq!(run["evidence_revision"], json!(2));
        assert_eq!(a.status("c", "t1")?["review"], json!("done"));
        let after = a.auto_review_status("c", "t1")?;
        assert_eq!(after["review"], json!("done"));
        assert_eq!(after["review_source"], json!("auto"));
        assert_eq!(after["review_label"], json!(PASS_SUMMARY));
        assert_eq!(after["last_audit_revision"], json!(4));

        let again = a.auto_review_run("c", "t1")?;
        assert_eq!(again["already_processed"], json!(true));
        assert_eq!(again["audit_revision"], json!(4));
        assert_eq!(a.verify("c", "t1")?.records.len(), 4);

        let audit = a.auto_review_audit("c", "t1")?;
        assert_eq!(audit["found"], json!(true));
        assert_eq!(audit["valid"], json!(true));
        assert_eq!(audit["revision"], json!(4));
        assert_eq!(audit["audit"]["schema"], json!(AUDIT_SCHEMA));
        assert_eq!(audit["audit"]["rule_version"], json!(RULE_VERSION));
        assert_eq!(audit["audit"]["executor"], json!("system"));
        assert_eq!(audit["audit"]["evidence_revision"], json!(2));
        assert_eq!(audit["audit"]["archive_revision"], json!(2));
        assert_eq!(audit["audit"]["auto_pass"], json!(true));
        assert!(audit["audit"]["checked_ms"].as_u64().is_some());

        // 新冲突回执：证据版本变化，自动复核降级为待人工并留下新审计
        a.annotate(
            "c",
            "t1",
            receipt_note("stage1", Outcome::Incorrect),
            &note,
            "rcpt-2",
            4,
        )?;
        let manual = a.auto_review_run("c", "t1")?;
        assert_eq!(manual["auto_pass"], json!(false));
        assert_eq!(manual["action"], json!("manual-required"));
        assert_eq!(manual["evidence_revision"], json!(5));
        assert_eq!(manual["state_written"], json!(true));
        assert_eq!(manual["review_after"], json!("pending"));
        assert_eq!(manual["audit_revision"], json!(7));
        assert!(manual["blocking"].as_array().is_some_and(|v| {
            v.iter()
                .any(|b| b["rule"] == "R2" && b["code"] == "receipt-conflict")
        }));
        assert_eq!(a.status("c", "t1")?["review"], json!("pending"));
        let manual_status = a.auto_review_status("c", "t1")?;
        assert_eq!(manual_status["review_source"], json!("auto"));
        assert_eq!(
            manual_status["review_label"],
            json!("自动复核异常 · 待人工")
        );
        assert!(manual_status["reasons"].as_array().is_some_and(|v| {
            v.iter()
                .any(|r| r.as_str().is_some_and(|s| s.contains("冲突")))
        }));

        let contest = a.auto_review_contest("c")?;
        assert_eq!(contest["contest"], json!("c"));
        assert_eq!(contest["total"], json!(1));
        assert_eq!(contest["manual_required"], json!(1));
        assert_eq!(contest["items"].as_array().map(Vec::len), Some(1));
        Ok(())
    }

    #[test]
    fn auto_review_archive_never_overrides_human_deferred_or_done() -> Result<()> {
        let f = Temp::new()?;
        let a = f.setup()?;
        a.task("c", "t2", "web", "题目二")?;
        let note = f.file("人工说明.txt")?;
        // t1: 人工暂缓
        a.annotate(
            "c",
            "t1",
            Annotation::Review {
                state: Review::Deferred,
            },
            &note,
            "human-defer",
            0,
        )?;
        a.annotate(
            "c",
            "t1",
            receipt_note("s1", Outcome::Correct),
            &note,
            "rcpt-a",
            1,
        )?;
        a.annotate(
            "c",
            "t1",
            tool_note(Source::Swarm, "r1", "s1", ToolClaim::Confirmed),
            &note,
            "tool-a",
            2,
        )?;
        let r = a.auto_review_run("c", "t1")?;
        assert_eq!(r["auto_pass"], json!(true));
        assert_eq!(r["action"], json!("skipped-human"));
        assert_eq!(r["state_written"], json!(false));
        assert_eq!(r["review_before"], json!("deferred"));
        assert_eq!(r["review_after"], json!("deferred"));
        assert_eq!(r["audit_revision"], json!(4));
        assert_eq!(a.status("c", "t1")?["review"], json!("deferred"));
        let s = a.auto_review_status("c", "t1")?;
        assert_eq!(s["review_source"], json!("human"));
        assert_eq!(s["review_label"], json!("暂缓"));
        assert_eq!(a.auto_review_audit("c", "t1")?["valid"], json!(true));

        // t2: 人工已结束
        a.annotate(
            "c",
            "t2",
            Annotation::Review {
                state: Review::Done,
            },
            &note,
            "human-done",
            0,
        )?;
        a.annotate(
            "c",
            "t2",
            receipt_note("s1", Outcome::Correct),
            &note,
            "rcpt-b",
            1,
        )?;
        a.annotate(
            "c",
            "t2",
            tool_note(Source::Swarm, "r2", "s1", ToolClaim::Confirmed),
            &note,
            "tool-b",
            2,
        )?;
        let r = a.auto_review_run("c", "t2")?;
        assert_eq!(r["auto_pass"], json!(true));
        assert_eq!(r["action"], json!("skipped-human"));
        assert_eq!(r["state_written"], json!(false));
        assert_eq!(r["review_after"], json!("done"));
        let s = a.auto_review_status("c", "t2")?;
        assert_eq!(s["review"], json!("done"));
        assert_eq!(s["review_source"], json!("human"));
        assert_eq!(s["review_label"], json!("队员已结束"));
        Ok(())
    }

    #[test]
    fn auto_review_archive_honors_contest_material_requirements() -> Result<()> {
        let f = Temp::new()?;
        let a = f.setup()?;
        let note = f.file("回执.txt")?;
        assert_eq!(
            a.auto_review_requirements("c")?,
            AutoReviewRequirements::default()
        );
        let saved = a.auto_review_requirements_set(
            "c",
            r#"{"require_screenshot":true,"require_video":false}"#,
        )?;
        assert_eq!(saved["requirements"]["require_screenshot"], json!(true));
        let req = a.auto_review_requirements("c")?;
        assert!(
            req.require_screenshot
                && !req.require_video
                && !req.require_attachment
                && !req.require_wp
        );
        assert!(
            a.auto_review_requirements_set("c", r#"{"require_screenshot":true,"unknown":1}"#)
                .is_err()
        );
        assert!(
            a.auto_review_requirements_set("c", r#"{"schema":"wrong","require_screenshot":true}"#)
                .is_err()
        );

        a.annotate(
            "c",
            "t1",
            receipt_note("s1", Outcome::Correct),
            &note,
            "rcpt",
            0,
        )?;
        a.annotate(
            "c",
            "t1",
            tool_note(Source::Swarm, "r1", "s1", ToolClaim::Confirmed),
            &note,
            "tool",
            1,
        )?;

        let blocked = a.auto_review_run("c", "t1")?;
        assert_eq!(blocked["auto_pass"], json!(false));
        assert_eq!(blocked["action"], json!("manual-required"));
        assert!(blocked["blocking"].as_array().is_some_and(|v| {
            v.iter()
                .any(|b| b["rule"] == "R6" && b["code"] == "missing-screenshot")
        }));
        assert_eq!(a.status("c", "t1")?["review"], json!("pending"));

        // 登记截图后（证据版本变化）自动通过
        let shot = f.0.join("截图.png");
        write_new(&shot, b"\x89PNG\r\n\x1a\nmock")?;
        a.import("c", "t1", Source::Screenshot, &shot, "shot-1", 4)?;
        let passed = a.auto_review_run("c", "t1")?;
        assert_eq!(passed["auto_pass"], json!(true));
        assert_eq!(passed["action"], json!("auto-pass"));
        assert_eq!(passed["review_before"], json!("pending"));
        assert_eq!(passed["review_after"], json!("done"));
        assert_eq!(a.status("c", "t1")?["review"], json!("done"));
        Ok(())
    }

    #[test]
    fn auto_review_archive_unsolved_is_not_pending_or_manual() -> Result<()> {
        let f = Temp::new()?;
        let a = f.setup()?;
        let note = f.file("未解出说明.txt")?;

        // 无回执、无已解自报：判为未解出，不写 pending、不生成人工复核待办
        let r = a.auto_review_run("c", "t1")?;
        assert_eq!(r["auto_pass"], json!(false));
        assert_eq!(r["decision"], json!("unsolved"));
        assert_eq!(r["action"], json!("unsolved"));
        assert_eq!(r["state_written"], json!(true));
        assert_eq!(r["review_before"], Value::Null);
        assert_eq!(r["review_after"], json!("unsolved"));
        assert!(r["blocking"].as_array().is_some_and(|v| v.is_empty()));
        assert_eq!(a.status("c", "t1")?["review"], json!("unsolved"));
        let s = a.auto_review_status("c", "t1")?;
        assert_eq!(s["review"], json!("unsolved"));
        assert_eq!(s["review_source"], json!("auto"));
        assert_eq!(s["review_label"], json!("未解出"));
        assert_eq!(s["decision"], json!("unsolved"));
        assert_eq!(a.auto_review_audit("c", "t1")?["valid"], json!(true));
        let contest = a.auto_review_contest("c")?;
        assert_eq!(contest["manual_required"], json!(0));
        assert_eq!(contest["unsolved"], json!(1));
        assert_eq!(contest["auto_passed"], json!(0));

        // 进行中工具自报（InProgress）：仍为未解出，不转人工
        let rev = a.verify("c", "t1")?.records.len() as u64;
        a.annotate(
            "c",
            "t1",
            tool_note(Source::Swarm, "run-1", "s1", ToolClaim::InProgress),
            &note,
            "tool-progress",
            rev,
        )?;
        let r = a.auto_review_run("c", "t1")?;
        assert_eq!(r["auto_pass"], json!(false));
        assert_eq!(r["decision"], json!("unsolved"));
        assert_eq!(r["action"], json!("unsolved"));
        assert_eq!(r["state_written"], json!(false));
        assert_eq!(r["review_after"], json!("unsolved"));
        assert_eq!(a.status("c", "t1")?["review"], json!("unsolved"));
        let audit = a.auto_review_audit("c", "t1")?;
        assert_eq!(audit["valid"], json!(true));
        assert_eq!(audit["decision"], json!("unsolved"));
        assert_eq!(audit["audit"]["decision"], json!("unsolved"));
        assert_eq!(audit["audit"]["rule_version"], json!(RULE_VERSION));
        assert_eq!(
            audit["audit"]["rules"]
                .as_array()
                .and_then(|v| v.iter().find(|r| r["rule"] == "R4"))
                .map(|r| r["status"].clone()),
            Some(json!("skip"))
        );

        // 重复触发幂等：返回已存审计且不新增记录
        let before = a.verify("c", "t1")?.records.len();
        let again = a.auto_review_run("c", "t1")?;
        assert_eq!(again["already_processed"], json!(true));
        assert_eq!(again["decision"], json!("unsolved"));
        assert_eq!(a.verify("c", "t1")?.records.len(), before);

        // 平台正确回执出现后：自动通过，评审置为 done
        a.annotate(
            "c",
            "t1",
            receipt_note("s1", Outcome::Correct),
            &note,
            "rcpt-1",
            a.verify("c", "t1")?.records.len() as u64,
        )?;
        let passed = a.auto_review_run("c", "t1")?;
        assert_eq!(passed["auto_pass"], json!(true));
        assert_eq!(passed["decision"], json!("auto-pass"));
        assert_eq!(passed["review_before"], json!("unsolved"));
        assert_eq!(passed["review_after"], json!("done"));
        assert_eq!(a.status("c", "t1")?["review"], json!("done"));
        Ok(())
    }

    #[test]
    fn auto_review_archive_keeps_human_pending_and_manual_conflicts() -> Result<()> {
        let f = Temp::new()?;
        let a = f.setup()?;
        let note = f.file("人工核对.txt")?;

        // 人工已置为待复核：未解出不得覆盖成 unsolved，也不得清掉人工待复核
        a.annotate(
            "c",
            "t1",
            Annotation::Review {
                state: Review::Pending,
            },
            &note,
            "human-pending",
            0,
        )?;
        let r = a.auto_review_run("c", "t1")?;
        assert_eq!(r["decision"], json!("unsolved"));
        assert_eq!(r["action"], json!("unsolved"));
        assert_eq!(r["state_written"], json!(false));
        assert_eq!(r["review_before"], json!("pending"));
        assert_eq!(r["review_after"], json!("pending"));
        let s = a.auto_review_status("c", "t1")?;
        assert_eq!(s["review"], json!("pending"));
        assert_eq!(s["review_source"], json!("human"));
        assert_eq!(s["review_label"], json!("待复核"));

        // 回执冲突（同阶段两种结果）：真实问题，仍为 manual-required
        let rev = a.verify("c", "t1")?.records.len() as u64;
        a.annotate(
            "c",
            "t1",
            receipt_note("s1", Outcome::Correct),
            &note,
            "rcpt-a",
            rev,
        )?;
        a.annotate(
            "c",
            "t1",
            receipt_note("s1", Outcome::Incorrect),
            &note,
            "rcpt-b",
            rev + 1,
        )?;
        let r = a.auto_review_run("c", "t1")?;
        assert_eq!(r["auto_pass"], json!(false));
        assert_eq!(r["decision"], json!("manual-required"));
        assert_eq!(r["action"], json!("manual-required"));
        assert!(r["blocking"].as_array().is_some_and(|v| {
            v.iter()
                .any(|b| b["rule"] == "R2" && b["code"] == "receipt-conflict")
        }));
        assert_eq!(r["review_after"], json!("pending"));
        assert_eq!(a.status("c", "t1")?["review"], json!("pending"));

        // 未解出任务遇到真实冲突（蜂群已解 vs BTFLy 未解）：升级为 pending
        a.task("c", "t3", "web", "题目三")?;
        let rev3 = a.verify("c", "t3")?.records.len() as u64;
        a.annotate(
            "c",
            "t3",
            tool_note(Source::Swarm, "r1", "s1", ToolClaim::Confirmed),
            &note,
            "swarm-solved",
            rev3,
        )?;
        a.annotate(
            "c",
            "t3",
            tool_note(Source::Btfly, "b1", "s1", ToolClaim::Unresolved),
            &note,
            "btfly-unsolved",
            rev3 + 1,
        )?;
        let conflict = a.auto_review_run("c", "t3")?;
        assert_eq!(conflict["auto_pass"], json!(false));
        assert_eq!(conflict["decision"], json!("manual-required"));
        assert!(conflict["blocking"].as_array().is_some_and(|v| {
            v.iter()
                .any(|b| b["rule"] == "R4" && b["code"] == "tool-conflict")
        }));
        assert_eq!(a.status("c", "t3")?["review"], json!("pending"));
        assert_eq!(conflict["review_after"], json!("pending"));
        Ok(())
    }

    #[test]
    fn auto_review_v1_audit_still_verifies_with_v1_rules() -> Result<()> {
        let evidence = passing_evidence();
        let result = evaluate_auto_review_v1(&evidence, 42);
        assert_eq!(result.rule_version, RULE_VERSION_V1);
        assert_eq!(result.summary, PASS_SUMMARY_V1);
        let audit = json!({
            "schema": AUDIT_SCHEMA,
            "rule_version": RULE_VERSION_V1,
            "contest": "c",
            "task": "t1",
            "executor": "system",
            "evidence_revision": 2,
            "archive_revision": 2,
            "head": "0".repeat(64),
            "checked_ms": 42,
            "auto_pass": result.auto_pass,
            "decision": result.decision,
            "summary": result.summary,
            "reasons": result.reasons,
            "blocking": result.blocking,
            "warnings": result.warnings,
            "rules": result.rules,
            "action": "auto-pass",
            "review_before": null,
            "review_after": "done",
            "state_written": true,
            "requirements": evidence.requirements.clone(),
            "evidence": evidence,
        });
        let verified = verify_auto_review_audit(&audit)?;
        assert_eq!(verified.rule_version, RULE_VERSION_V1);
        assert!(verified.auto_pass);

        let mut unknown = audit.clone();
        unknown["rule_version"] = json!("auto-review-v9");
        assert!(verify_auto_review_audit(&unknown).is_err());

        // 旧 v1 规则下“无回执”曾判 manual-required：必须仍按 v1 重算而不是被 v2 误判
        let mut no_receipt = passing_evidence();
        no_receipt.receipts.clear();
        let v1_result = evaluate_auto_review_v1(&no_receipt, 7);
        assert_eq!(v1_result.decision, "manual-required");
        assert_eq!(evaluate_auto_review(&no_receipt, 7).decision, "unsolved");
        Ok(())
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::*;

    #[test]
    fn redact_local_paths_removes_windows_and_unix_absolute_paths() {
        let raw =
            "DIGEST_MISMATCH \\\\?\\D:\\work\\contests\\c1\\01-题面与附件\\r1\\abc.bin (retry)";
        let redacted = redact_local_paths(raw);
        assert!(redacted.contains("DIGEST_MISMATCH"));
        assert!(redacted.contains("<本机路径>"));
        assert!(!redacted.contains("D:\\"));
        assert!(!redacted.contains("abc.bin"));
        let unix = "open /tmp/ccb/secret/file.bin failed";
        let redacted_unix = redact_local_paths(unix);
        assert!(!redacted_unix.contains("/tmp/ccb"));
        assert!(redacted_unix.contains("<本机路径>"));
    }

    #[test]
    fn requirements_fingerprint_changes_with_requirement_flags() {
        let a = AutoReviewRequirements::default();
        let b = AutoReviewRequirements {
            require_screenshot: true,
            ..Default::default()
        };
        assert_ne!(requirements_fingerprint(&a), requirements_fingerprint(&b));
        assert_eq!(requirements_fingerprint(&a), requirements_fingerprint(&a));
    }
}
