#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};
pub mod layout;
mod video;
pub use video::{Segment, VideoReference};

pub const SCHEMA: u32 = 1;
pub const FOLDERS: [&str; 10] = [
    "01-题面与附件",
    "02-蜂群记录",
    "03-BTFly记录",
    "04-人工记录",
    "05-过程文件",
    "06-截图",
    "07-回执",
    "08-录像索引",
    "09-用量",
    "10-WP",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Attachment,
    Swarm,
    Btfly,
    Note,
    Artifact,
    Screenshot,
    Receipt,
    Video,
    Usage,
    Report,
}
impl Source {
    pub fn can_receive(self) -> bool {
        matches!(
            self,
            Self::Attachment
                | Self::Artifact
                | Self::Note
                | Self::Swarm
                | Self::Btfly
                | Self::Screenshot
        )
    }
    pub fn folder(self) -> &'static str {
        FOLDERS[self as usize]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Task {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub schema: u32,
    pub contest: String,
    pub id: String,
    pub title: String,
    pub category: String,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: u32,
    pub contest: String,
    pub task: String,
    pub revision: u64,
    pub previous: String,
    pub key: String,
    pub source: Source,
    pub filename: String,
    pub sha256: String,
    pub size: u64,
    pub saved_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<Annotation>,
}
impl Record {
    pub fn path(&self) -> String {
        format!(
            "{}/r{:08}/{}.bin",
            self.source.folder(),
            self.revision,
            self.sha256
        )
    }
    pub fn matches(&self, source: Source, name: &str, digest: &str) -> bool {
        self.source == source && self.filename == name && self.sha256 == digest
    }
}

// IDs are path segments. Never derive them from a user-supplied filesystem path.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
/// 供 h0001 这类交接单编号使用；与题号、操作键同一字符集。
pub fn note_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
/// 平台返回的 flag 原样保留，但拒绝空白与控制字符，避免把整段文本当成 flag 回传。
pub fn flag_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}
pub fn slug(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(24)
        .collect()
}
impl Task {
    pub fn rel(&self) -> String {
        format!(
            "tasks/cat-{}/t-{}-{}",
            slug(&self.category),
            self.id,
            slug(&self.title)
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Review {
    Pending,
    InReview,
    Deferred,
    Done,
    /// 自动复核判定为「尚未解出，不属于人工复核问题」，不计入待人工复核。
    Unsolved,
}
impl Review {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "待复核",
            Self::InReview => "复核中",
            Self::Deferred => "暂缓",
            Self::Done => "队员已结束",
            Self::Unsolved => "未解出",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Correct,
    AlreadySolved,
    Incorrect,
    Unknown,
}
impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Correct => "本次正确",
            Self::AlreadySolved => "此前已解",
            Self::Incorrect => "本次错误",
            Self::Unknown => "结果未知",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ToolClaim {
    Confirmed,
    Unresolved,
    InProgress,
    Unknown,
}
impl ToolClaim {
    pub fn label(self) -> &'static str {
        match self {
            Self::Confirmed => "自报成功",
            Self::Unresolved => "自报未解决",
            Self::InProgress => "自报处理中",
            Self::Unknown => "自报状态未知",
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffStatus {
    Solved,
    Unsolved,
    Error,
}
impl HandoffStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Solved => "已解出",
            Self::Unsolved => "未解出",
            Self::Error => "执行出错",
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptOrigin {
    PlatformApi,
    PlatformExport,
    PlatformScreenshot,
    Other,
}
impl ReceiptOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlatformApi => "平台接口回执",
            Self::PlatformExport => "平台导出",
            Self::PlatformScreenshot => "平台截图",
            Self::Other => "其他凭证",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Annotation {
    Filing {
        id: String,
        origin: Source,
    },
    Unfile {
        revision: u64,
    },
    Excerpt {
        reference: Excerpt,
    },
    Withdrawal {
        revision: u64,
    },
    Video {
        index: VideoReference,
    },
    Log {
        span: LogSpan,
    },
    Usage {
        entry: Usage,
    },
    UsageBatch {
        entries: Vec<Usage>,
    },
    Review {
        state: Review,
    },
    ToolReport {
        origin: Source,
        run: String,
        stage: String,
        claim: ToolClaim,
    },
    Receipt {
        stage: String,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<ReceiptOrigin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        official_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handoff: Option<String>,
    },
    Handoff {
        id: String,
        reason: String,
    },
    HandoffDispatch {
        id: String,
        dir: String,
    },
    BtflyResult {
        id: String,
        status: HandoffStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flag: Option<String>,
    },
    HandoffCancel {
        id: String,
        reason: String,
    },
}
impl Annotation {
    pub fn source(&self) -> Source {
        match self {
            Self::Filing { origin, .. } | Self::ToolReport { origin, .. } => *origin,
            Self::Unfile { .. } => Source::Note,
            Self::Video { .. } => Source::Video,
            Self::Log { span } => span.origin,
            Self::Usage { .. } | Self::UsageBatch { .. } => Source::Usage,
            Self::Excerpt { .. } | Self::Withdrawal { .. } | Self::Review { .. } => Source::Note,
            Self::Receipt { .. } => Source::Receipt,
            Self::BtflyResult { .. } => Source::Btfly,
            Self::Handoff { .. } | Self::HandoffDispatch { .. } | Self::HandoffCancel { .. } => {
                Source::Note
            }
        }
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::Filing { id, origin } => {
                id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) && origin.can_receive()
            }
            Self::Unfile { revision } => *revision > 0,
            Self::Video { index } => index.valid(),
            Self::Log { span } => span.valid(),
            Self::Usage { entry } => entry.valid(),
            Self::UsageBatch { entries } => {
                (1..=500).contains(&entries.len()) && entries.iter().all(Usage::valid)
            }
            Self::Excerpt { reference } => reference.valid(),
            Self::Withdrawal { revision } => *revision > 0,
            Self::Review { .. } => true,
            Self::ToolReport {
                origin, run, stage, ..
            } => {
                matches!(origin, Source::Swarm | Source::Btfly) && valid_id(run) && valid_id(stage)
            }
            Self::Receipt {
                stage,
                origin,
                official_ms,
                handoff,
                ..
            } => {
                valid_id(stage)
                    && handoff.as_ref().is_none_or(|h| valid_id(h))
                    && official_ms
                        .is_none_or(|t| origin.is_some() && (1..=253402300799999).contains(&t))
            }
            Self::Handoff { id, reason } => valid_id(id) && valid_id(reason),
            Self::HandoffDispatch { id, dir } => valid_id(id) && note_ok(dir, 512),
            Self::BtflyResult { id, status, flag } => {
                valid_id(id)
                    && (matches!(status, HandoffStatus::Solved) == flag.is_some())
                    && flag.as_ref().is_none_or(|f| flag_ok(f))
            }
            Self::HandoffCancel { id, reason } => valid_id(id) && note_ok(reason, 200),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Excerpt { reference: r } => format!(
                "摘录 · {} r{} · 第 {}–{} 行",
                r.source.task, r.source.revision, r.source.first, r.source.last
            ),
            Self::Withdrawal { revision } => format!("已撤销摘录 r{revision} · 仅留档"),
            Self::Filing { origin, .. } => format!("收件箱归档 · {}", origin.folder()),
            Self::Unfile { revision } => format!("已撤销归档 r{revision} · 仅留档"),
            Self::Video { index } => index.label(),
            Self::Log { span } => format!(
                "日志 · {} · 第 {} 代 · 字节 {}–{}{}",
                span.run,
                span.generation,
                span.from,
                span.to,
                match span.warning.as_deref() {
                    Some("truncated") => " · 文件截短，待复核",
                    Some("rotated") => " · 文件轮转，待复核",
                    Some(_) => " · 原有内容改写，待复核",
                    None => "",
                }
            ),
            Self::UsageBatch { entries } => {
                format!("用量原件 · {} 条观测，合计按请求去重", entries.len())
            }
            Self::Usage { entry } => {
                format!("用量记录 · {} · {} tokens", entry.model, entry.tokens)
            }
            Self::Review { state } => format!("人工复核 · {}", state.label()),
            Self::ToolReport {
                origin,
                run,
                stage,
                claim,
            } => format!(
                "工具自报 · {} · 运行 {} · 阶段 {} · {}",
                if *origin == Source::Swarm {
                    "蜂群"
                } else {
                    "BTFly"
                },
                run,
                stage,
                claim.label()
            ),
            Self::Receipt {
                stage,
                outcome,
                origin,
                ..
            } => {
                let suffix = origin
                    .map(|v| format!(" · {}", v.label()))
                    .unwrap_or_default();
                let prefix = if *origin == Some(ReceiptOrigin::PlatformApi) {
                    "平台接口回执"
                } else {
                    "人工登记回执"
                };
                format!("{prefix} · {stage} · {}{suffix}", outcome.label())
            }
            Self::Handoff { id, reason } => {
                format!("困难题交接 · {id} · 交接提示词 · 原因 {reason}")
            }
            Self::HandoffDispatch { id, .. } => format!("困难题交接 · {id} · 已投递交接包"),
            Self::BtflyResult { id, status, .. } => {
                format!("BTFly 交接回传 · {id} · {}", status.label())
            }
            Self::HandoffCancel { id, reason } => {
                format!("困难题交接 · {id} · 已取消 · {reason}")
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub provider: String,
    pub account: String,
    pub request_id: String,
    pub model: String,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Charge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_detail: Option<TokenDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<PriceVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billed_ms: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct PriceVersion {
    pub version: String,
    pub currency: String,
    pub unit_tokens: u64,
    pub input_micros: u64,
    pub output_micros: u64,
    pub cache_read_micros: u64,
    pub cache_write_micros: u64,
    pub reasoning_micros: u64,
}
impl PriceVersion {
    // Per 1, 1000 or 1M tokens at six decimal places. Exact to one trillionth.
    pub fn trillionths(&self, parts: &[u64; 5]) -> Option<u128> {
        if !valid_id(&self.version)
            || self.version.starts_with("sk-")
            || self.currency.len() != 3
            || !self.currency.bytes().all(|b| b.is_ascii_uppercase())
            || !matches!(self.unit_tokens, 1 | 1000 | 1_000_000)
        {
            return None;
        }
        let rates = [
            self.input_micros,
            self.output_micros,
            self.cache_read_micros,
            self.cache_write_micros,
            self.reasoning_micros,
        ];
        let sum = parts.iter().zip(rates).try_fold(0u128, |sum, (&n, rate)| {
            sum.checked_add(u128::from(n) * u128::from(rate))
        })?;
        sum.checked_mul(u128::from(1_000_000 / self.unit_tokens))
            .filter(|&n| n <= u128::from(u64::MAX) * 1_000_000)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TokenDetail {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    pub cache_in_input: bool,
    pub reasoning_in_output: bool,
}
impl TokenDetail {
    // Disjoint ordinary input, ordinary output, cache read/write and reasoning.
    pub fn normalized(&self, total: u64) -> Option<[u64; 5]> {
        let input = if self.cache_in_input {
            self.input
                .checked_sub(self.cache_read)?
                .checked_sub(self.cache_write)?
        } else {
            self.input
        };
        let output = if self.reasoning_in_output {
            self.output.checked_sub(self.reasoning)?
        } else {
            self.output
        };
        let parts = [
            input,
            output,
            self.cache_read,
            self.cache_write,
            self.reasoning,
        ];
        (parts.into_iter().try_fold(0u64, u64::checked_add)? == total).then_some(parts)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Charge {
    pub basis: Basis,
    pub currency: String,
    pub micros: u64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Basis {
    Actual,
    Estimated,
}
impl Usage {
    pub fn valid(&self) -> bool {
        let label = |name: &str| {
            !name.is_empty()
                && name.len() <= 160
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
        };
        valid_id(&self.provider)
            && valid_id(&self.account)
            && self
                .billed_ms
                .is_none_or(|t| (1..=253402300799999).contains(&t))
            && label(&self.request_id)
            && label(&self.model)
            && self
                .token_detail
                .as_ref()
                .is_none_or(|d| d.normalized(self.tokens).is_some())
            && self.price.as_ref().is_none_or(|p| {
                self.cost.is_none()
                    && self
                        .token_detail
                        .as_ref()
                        .and_then(|d| d.normalized(self.tokens))
                        .and_then(|parts| p.trillionths(&parts))
                        .is_some()
            })
            && self.cost.as_ref().is_none_or(|v| {
                v.currency.len() == 3 && v.currency.bytes().all(|b| b.is_ascii_uppercase())
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LogSpan {
    pub origin: Source,
    pub run: String,
    pub identity: String,
    pub generation: u64,
    pub from: u64,
    pub to: u64,
    pub prefix: String,
    pub warning: Option<String>,
}
impl LogSpan {
    pub fn valid(&self) -> bool {
        let hash = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        matches!(self.origin, Source::Swarm | Source::Btfly | Source::Note)
            && valid_id(&self.run)
            && self.generation > 0
            && self.to > self.from
            && hash(&self.identity)
            && hash(&self.prefix)
            && matches!(
                self.warning.as_deref(),
                None | Some("truncated" | "rotated" | "rewritten")
            )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExcerptSelection {
    pub task: String,
    pub revision: u64,
    pub sha256: String,
    pub first: u64,
    pub last: u64,
}
impl ExcerptSelection {
    pub fn valid(&self) -> bool {
        valid_id(&self.task)
            && self.revision > 0
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && self.first > 0
            && self.last >= self.first
            && self.last - self.first < 500
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Excerpt {
    pub source: ExcerptSelection,
    pub start: u64,
    pub end: u64,
    pub hidden: u64,
}
impl Excerpt {
    fn valid(&self) -> bool {
        self.source.valid()
            && self.start < self.end
            && self.end <= 32 * 1024 * 1024
            && self.hidden <= self.source.last - self.source.first + 1
    }
}
