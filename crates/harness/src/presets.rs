//! 内置预设：10 个内置技能、默认规则、默认经验与 frontmatter 解析。
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct BuiltinSkill {
    pub name: &'static str,
    pub content: &'static str,
}

/// 解析后的技能 frontmatter 与正文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub fields: BTreeMap<String, String>,
    pub lists: BTreeMap<String, Vec<String>>,
    pub body: String,
}

impl Meta {
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }
    pub fn tools(&self) -> Vec<String> {
        self.lists.get("tools").cloned().unwrap_or_default()
    }
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[s.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[s.len() - 1] == b'\'')
        {
            return s[1..s.len() - 1].to_string();
        }
    }
    s.to_string()
}

/// 解析技能文件：要求以 `---` 围栏开头并闭合；仅支持简单的键值与列表子集。
pub fn parse_skill(content: &str) -> Option<Meta> {
    let text = content.strip_prefix('\u{feff}').unwrap_or(content);
    let first = text.split_inclusive('\n').next()?;
    if first.trim() != "---" {
        return None;
    }
    let mut fields = BTreeMap::new();
    let mut lists: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut offset = first.len();
    let mut closed = false;
    for line in text[offset..].split_inclusive('\n') {
        offset += line.len();
        let trimmed = line.trim();
        if trimmed == "---" {
            closed = true;
            break;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            let key = current.clone()?;
            lists.entry(key).or_default().push(unquote(item.trim()));
            continue;
        }
        let (k, v) = trimmed.split_once(':')?;
        let key = k.trim();
        if key.is_empty() {
            return None;
        }
        let val = v.trim();
        current = Some(key.to_string());
        if val.is_empty() {
            lists.entry(key.to_string()).or_default();
            continue;
        }
        if val.starts_with('[') && val.ends_with(']') {
            let inner = &val[1..val.len() - 1];
            let items: Vec<String> = inner
                .split(',')
                .map(|s| unquote(s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            lists.insert(key.to_string(), items);
        } else if key == "tools" {
            let items: Vec<String> = val
                .split(',')
                .map(|s| unquote(s.trim()))
                .filter(|s| !s.is_empty())
                .collect();
            lists.insert(key.to_string(), items);
        } else {
            fields.insert(key.to_string(), unquote(val));
        }
    }
    if !closed {
        return None;
    }
    Some(Meta {
        fields,
        lists,
        body: text[offset..].trim_start_matches('\n').to_string(),
    })
}

pub const BUILTIN_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        name: "match-brief",
        content: r#"---
name: match-brief
description: 汇总当前赛事赛况、题量、复核与交接风险
trigger: 需要赛况汇报、赛中小结或收尾总结时
tools: [snapshot, list_tasks, task_detail, contest_plan, observe_state, handoff_view, preflight, recovery_summary, inbox_list, swarm_status, btfly_status]
risk: T0
inputs: 可选赛事编号（单赛事可省略）
output: 中文赛况摘要（题目进度、复核、交接、待处理风险）
version: 1
source: builtin
---
## 步骤
1. 先用 `snapshot` 或 `list_tasks` 获取赛事题目、修订与复核状态。
2. 用 `contest_plan` 与 `observe_state` 核对计划与观察状态。
3. 用 `preflight`、`recovery_summary` 检查档案健康与待处理材料；需要时用 `inbox_list` 查看收件箱。
4. 对已发起交接的题目用 `handoff_view` 查看交接进度；必要时用 `swarm_status`、`btfly_status` 了解外部工具状态。
5. 只汇报工具返回的事实与数量，不推测未返回的信息。

## 安全边界
- 只使用只读工具，不触发任何写操作。
- 不读取密钥或令牌，不在回复中出现本机绝对路径。
- 信息不足时明确列出缺失项，必要时向用户提问。

## 输出格式
- 一段中文要点：赛事与题量、各状态计数、正在进行的交接、风险与建议下一步。
"#,
    },
    BuiltinSkill {
        name: "material-tidy",
        content: r#"---
name: material-tidy
description: 整理收件箱待归档材料到题目，可撤销且不改原件
trigger: 需要把收件箱材料归档到题目或撤销错误归档时
tools: [inbox_list, snapshot, task_detail, file_inbox_item, unfile_entry]
risk: T1
inputs: 赛事编号、目标题号、收件箱材料编号或待撤销归档修订
output: 归档/撤销结果与剩余待处理清单
version: 1
source: builtin
---
## 步骤
1. 用 `inbox_list` 查看待处理材料编号，用 `snapshot` 或 `task_detail` 确认目标题目与最新修订。
2. 归档前向用户说明材料编号与目标题号；调用 `file_inbox_item` 完成归档。
3. 若归档错误，用 `unfile_entry` 撤销指定归档修订（需提供该归档记录的修订号与题目当前修订）。
4. 完成后复述本次归档与撤销条目。

## 安全边界
- 只整理收件箱与归档记录，不修改或删除原件。
- 归档与撤销只新增可追溯修订，必须写清原因。
- 不确定目标题号时先询问用户，不猜测。

## 输出格式
- 列出已归档（材料编号 → 题号/修订）与已撤销条目，并说明剩余待处理数量。
"#,
    },
    BuiltinSkill {
        name: "task-file-audit",
        content: r#"---
name: task-file-audit
description: 体检单题材料完整性与档案风险
trigger: 需要检查某题缺少哪些材料、回执或交接风险时
tools: [task_detail, snapshot, handoff_view, preflight, contest_plan, observe_state]
risk: T0
inputs: 赛事编号（可选）、题号
output: 单题体检结论（缺失材料、复核、回执、交接与建议）
version: 1
source: builtin
---
## 步骤
1. 用 `task_detail` 获取题目当前修订、复核、交接与缺失项。
2. 用 `handoff_view` 查看该题交接单状态与回执信息。
3. 需要时用 `preflight` 检查工作区健康，用 `contest_plan` 与 `observe_state` 核对赛事计划与观察状态。
4. 汇总缺失项与风险，给出只读建议。

## 安全边界
- 只读检查，不修改任何题目或材料。
- 不读取材料原文之外的凭据，不输出本机绝对路径。
- 不虚构缺失项，仅依据工具结果列出。

## 输出格式
- 题号与题名；材料/回执/复核/交接状态；缺失与风险清单；建议的下一步（可选只读或需确认动作）。
"#,
    },
    BuiltinSkill {
        name: "review-assist",
        content: r#"---
name: review-assist
description: 辅助人工复核，列出对照与建议并按需调用复核设置工具
trigger: 需要核对题目复核状态或辅助判断复核结论时
tools: [task_detail, snapshot, review_set, observe_state, handoff_view]
risk: T1
inputs: 赛事编号（可选）、题号、期望复核状态
output: 复核对照摘要与实际状态变更结果
version: 1
source: builtin
---
## 步骤
1. 用 `task_detail` 与 `snapshot` 读取当前复核状态与材料概况，用 `handoff_view` 查看交接与回执线索。
2. 向用户列出支持与疑点对照，明确哪些只是建议。
3. 若用户确认要改状态，说明目标状态（in-review/done/deferred/pending），再调用 `review_set` 执行。
4. 调用后复述工具返回的真实结果；失败时原样说明原因。

## 安全边界
- 只给复核建议，不代替人工判断。
- 实际状态变更必须走 `review_set`，并明确说明这是写操作。
- 缺少依据时先询问用户，不凭猜测改状态。

## 输出格式
- 当前状态与证据对照；建议状态与理由；如果已通过 `review_set` 变更，列出执行结果。
"#,
    },
    BuiltinSkill {
        name: "bulk-import",
        content: r#"---
name: bulk-import
description: 批量建题并导入附件目录
trigger: 需要按清单批量登记题目或批量整理附件目录时
tools: [snapshot, batch_tasks, batch_attach_dir, contest_plan, task_detail]
risk: T2
inputs: 赛事编号（可选）、题目清单行或附件目录路径
output: 批量登记与附件处理结果统计
version: 1
source: builtin
---
## 步骤
1. 用 `snapshot` 或 `contest_plan` 确认赛事存在与当前题目清单，避免重复建题。
2. 与用户核对批量行（task/category/title）后调用 `batch_tasks`。
3. 附件目录场景先说明目录路径与分类，调用 `batch_attach_dir`（T2，需人工确认）。
4. 用 `task_detail` 抽查部分题目，汇报新建、已存在、失败与跳过数量。

## 安全边界
- 批量写入需人工确认；未确认时不假设已执行。
- 不编造清单内容，不修改已有题目元数据。
- 不输出本机绝对路径；不读取密钥。

## 输出格式
- 新建题号列表、已存在数量、失败原因摘要、附件入档/收件数量。
"#,
    },
    BuiltinSkill {
        name: "contest-export",
        content: r#"---
name: contest-export
description: 赛后导出交付：先体检再导出新目录
trigger: 需要为某场赛事生成赛后导出交付包时
tools: [preflight, snapshot, list_tasks, task_detail, recovery_summary, export_contest]
risk: T1
inputs: 赛事编号（可选）
output: 导出前体检结论与导出结果摘要
version: 1
source: builtin
---
## 步骤
1. 先用 `preflight` 检查工作区写入、索引与暂存状态；有阻塞问题时先告知用户。
2. 用 `snapshot` 与 `list_tasks` 核对赛事题目范围，用 `recovery_summary` 查看异常计数。
3. 确认用户要导出后调用 `export_contest`；目标必须是新目录，已存在时工具会拒绝。
4. 返回导出结果的清单摘要与目标名称，不覆盖已有导出。

## 安全边界
- 导出只写新文件，不覆盖现有目录。
- 体检未通过或存在未核对暂存材料时，先停止并说明。
- 不输出真实本机绝对路径，不读取密钥。

## 输出格式
- 体检摘要；导出是否成功；清单摘要（sha256）与题目数量。
"#,
    },
    BuiltinSkill {
        name: "wp-draft",
        content: r#"---
name: wp-draft
description: 根据本地档案生成 WP 草稿，不覆盖已有正式稿
trigger: 需要为某题整理 WP 材料底稿或 AI 草稿时
tools: [task_detail, snapshot, handoff_view, wp_draft]
risk: T2
inputs: 赛事编号（可选）、题号、草稿正文
output: WP 草稿写入结果与溯源说明
version: 1
source: builtin
---
## 步骤
1. 用 `task_detail` 与 `snapshot` 核对题目当前修订、材料与 WP 状态，必要时用 `handoff_view` 参考交接数据。
2. 起草正文时只引用工具返回的事实，标注待人工核对项。
3. 向用户确认后调用 `wp_draft`（T2，需人工确认）；工具会写入带 AI 溯源头的正式版文件。
4. 若存在既有正式稿，工具会拒绝覆盖，此时如实转达并等待人工处理。

## 安全边界
- 无正式稿才允许写入；绝不覆盖已有正式稿或人工文件。
- 写入动作需人工确认，不假装已写入。
- 不编造材料内容，不输出本机绝对路径或密钥。

## 输出格式
- 写入路径（相对档案路径）、字节数、溯源标记与后续人工审阅提醒。
"#,
    },
    BuiltinSkill {
        name: "handoff-to-btfly",
        content: r#"---
name: handoff-to-btfly
description: 把高难题按要求配置、生成、投递交接单并转交 BTFLy
trigger: 需要把某道难题交给 BTFLy 解题或查看交接进度时
tools: [task_detail, handoff_view, handoff_config, handoff_create, handoff_dispatch, handoff_collect, handoff_submit, handoff_cancel, handoff_tick, btfly_status, btfly_start, btfly_abort]
risk: T2
inputs: 赛事编号（可选）、题号、交接原因或配置参数
output: 交接单状态流转结果与 BTFLy 状态摘要
version: 1
source: builtin
---
## 步骤
1. 用 `task_detail` 与 `handoff_view` 查看题目当前交接单、配置与是否已有令牌（不读取令牌值）。
2. 需要配置交接目录/平台时先与用户确认参数，再调用 `handoff_config`（T2）。
3. 依次说明并请求确认：`handoff_create` 生成单 → `handoff_dispatch` 投递 → 等待回传后 `handoff_collect` → 必要时 `handoff_submit` 提交；取消用 `handoff_cancel`。
4. 用 `handoff_tick` 推进一次自动值守；用 `btfly_status` 查看 BTFLy（`btfly_start`、`btfly_abort` 为 T2 动作）。
5. 每步复述真实返回的交接单状态，不假设平台已提交。

## 安全边界
- 所有 T2 动作需人工确认；未知或越权工具一律拒绝。
- 不读取、不输出平台令牌与密钥；不编造 flag。
- 遇回执冲突或失败先停下请用户核对。

## 输出格式
- 当前交接单编号与状态、已执行的步骤及结果、下一步需用户确认的动作。
"#,
    },
    BuiltinSkill {
        name: "swarm-duty",
        content: r#"---
name: swarm-duty
description: 蜂群值守：查看进程、发送协调消息、按需启停
trigger: 需要查看蜂群运行状态、向蜂群发送消息或启停蜂群时
tools: [swarm_status, swarm_send_message, swarm_start, swarm_stop, snapshot, list_tasks, handoff_view]
risk: T2
inputs: 赛事编号（可选）、消息文本或启停模式
output: 蜂群状态摘要与操作结果
version: 1
source: builtin
---
## 步骤
1. 先用 `swarm_status` 查看蜂群运行进程数量。
2. 需要协调时，与用户确认消息内容（1–2000 字）后调用 `swarm_send_message`。
3. 需要启动或停止蜂群时说明影响并请求确认，再调用 `swarm_start` 或 `swarm_stop`（T2）。
4. 结合 `snapshot`、`list_tasks`、`handoff_view` 汇报高难题与交接状态，不虚构蜂群结论。

## 安全边界
- 启停蜂群为 T2 动作，必须等待人工确认。
- 不修改蜂群脚本与 .env，不读取密钥。
- 连接失败时如实报告“蜂群协调器未运行或端口不对”。

## 输出格式
- 蜂群进程数量与启停结果；已发送消息的回执摘要；相關题目/交接状态。
"#,
    },
    BuiltinSkill {
        name: "settings-helper",
        content: r#"---
name: settings-helper
description: 设置向导：只读检查设置并按需引导修改
trigger: 需要查看或调整中控台设置、模型状态、自动化或规则时
tools: [settings_list, model_status, automation_get, set_automation, observe_pause, observe_resume, contest_plan_set, handoff_config]
risk: T2
inputs: 期望调整的设置项与目标值
output: 当前设置摘要、校验结果与修改后的真实值
version: 1
source: builtin
---
## 步骤
1. 先用 `settings_list` 查看真实设置值；用 `model_status` 查看模型连接摘要，用 `automation_get` 查看自动化配置。
2. 说明可选修改项与风险；模型密钥、密钥配置与 `agent.rules` 规则修改仅能由用户在界面操作（界面操作：设置 → 模型与接口 / Agent 规则），模型不直接修改。
3. 可写项按用途调用：观察暂停/恢复用 `observe_pause`/`observe_resume`，计划修改用 `contest_plan_set`，交接配置用 `handoff_config`（T2），自动化用 `set_automation`。
4. 修改后再次读取或说明工具返回的真实新值，不猜测。

## 安全边界
- 不读取或回显任何密钥、令牌。
- 界面专属设置不假装可改；只通过已允许的工具操作。
- T2 动作需人工确认；未知设置项一律拒绝。

## 输出格式
- 当前值摘要；拟修改项与原因；实际修改结果或需用户在界面完成的指引。
"#,
    },
];

pub const DEFAULT_RULES: &str = "1. 原件只读：不修改、移动或删除任何已归档原件与用户文件，只新增可撤销记录。\n2. WP 无正式稿才写草稿，并保留 AI 溯源头；不覆盖已有正式稿。\n3. 提交 flag 必须服从策略与人工确认，遇回执冲突先停下核对。\n4. 密钥、令牌与账号凭据不进对话、日志、事件或摘要。\n5. 拿不准先查询工具结果，信息不足先问用户，不编造。\n6. 关键动作写明原因与影响范围，优先可撤销的小步操作。\n7. 导出只写新目录或新文件，不覆盖已有导出。\n8. T2 动作必须等待人工确认，不假装已经执行。\n";

pub fn default_experiences(now: u64) -> Vec<Value> {
    let rows = [
        (
            "e0001",
            "材料引用",
            "材料引用必须带归档位置（赛事、题号、修订与相对路径），不凭记忆引用。",
        ),
        (
            "e0002",
            "导出",
            "导出前先执行 preflight 并核对问题列表，再调用导出。",
        ),
        (
            "e0003",
            "WP 草稿",
            "WP 正式稿未定稿前不覆盖；只允许新建 AI 草稿并保留溯源。",
        ),
        (
            "e0004",
            "提交 flag",
            "提交前先查看回执与冲突，遇多种结果先停下请用户核对。",
        ),
        (
            "e0005",
            "信息不足",
            "信息不足时先查 snapshot 与相关只读工具，再决定下一步。",
        ),
    ];
    rows.iter()
        .enumerate()
        .map(|(i, (id, trigger, lesson))| {
            json!({
                "id": id,
                "scope": "global",
                "trigger": trigger,
                "lesson": lesson,
                "confidence": "confirmed",
                "source": "preset",
                "created_ms": now + i as u64,
                "uses": 0,
                "last_used_ms": 0,
                "enabled": true
            })
        })
        .collect()
}
