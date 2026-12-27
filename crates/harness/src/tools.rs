//! 工具注册表、工作区上下文（host 优先 / 直连兜底）与工具执行。
use crate::{adapters, agent, settings, store};
use ccb_domain::layout::Layout;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct Host<'a> {
    pub layout: &'a Layout,
    pub secret_dir: &'a Path,
    pub root: &'a Path,
    pub workspace_id: &'a str,
    /// 长驻 host 进程内可供流式任务共享的已打开档案（避免二次打开被互斥锁拒绝）。
    pub archive: Option<Arc<ccb_archive::Archive>>,
    /// 与 host 内核共享的档案操作串行锁；所有共享档案 dispatch 都必须持有它。
    pub archive_lock: Option<Arc<Mutex<()>>>,
}

pub struct Spec {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub tier: &'static str,
    pub args: &'static [(&'static str, &'static str)],
}

const NONE: &[(&str, &str)] = &[];

pub const SPECS: &[Spec] = &[
    Spec {
        name: "snapshot",
        label: "读取赛况快照",
        description: "读取赛事与题目的实时紧凑快照（脱敏裁剪）",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "list_tasks",
        label: "列出题目",
        description: "列出指定赛事的题目、修订、复核与交接状态",
        tier: "T0",
        args: &[("contest", "可选，赛事编号；单赛事可省略")],
    },
    Spec {
        name: "task_detail",
        label: "题目详情",
        description: "读取单题的修订、复核、交接、WP 与缺失项",
        tier: "T0",
        args: &[
            ("contest", "可选，赛事编号；单赛事可省略"),
            ("task", "必填，题号"),
        ],
    },
    Spec {
        name: "contest_plan",
        label: "读取赛事计划",
        description: "读取赛事计划、历史与时钟信息",
        tier: "T0",
        args: &[("contest", "可选，赛事编号")],
    },
    Spec {
        name: "observe_state",
        label: "观察状态",
        description: "读取赛事观察是否暂停",
        tier: "T0",
        args: &[("contest", "可选，赛事编号")],
    },
    Spec {
        name: "handoff_view",
        label: "交接详情",
        description: "查看单题交接单列表、提示词、回传与配置",
        tier: "T0",
        args: &[("contest", "可选，赛事编号"), ("task", "必填，题号")],
    },
    Spec {
        name: "preflight",
        label: "档案体检",
        description: "检查工作区写入、索引、暂存与收件箱健康",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "recovery_summary",
        label: "恢复摘要",
        description: "读取索引恢复与待处理暂存统计",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "inbox_list",
        label: "收件箱列表",
        description: "分页查看收件箱待处理材料与归档情况",
        tier: "T0",
        args: &[
            ("contest", "可选，赛事编号"),
            ("page", "可选，页码，默认 0"),
        ],
    },
    Spec {
        name: "skill_list",
        label: "技能列表",
        description: "列出可用技能及其启用状态",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "skill_load",
        label: "加载技能",
        description: "读取指定技能的完整正文与步骤",
        tier: "T0",
        args: &[("name", "必填，技能名称（小写字母、数字、短横线）")],
    },
    Spec {
        name: "experience_search",
        label: "检索经验",
        description: "按关键词检索已确认经验，未给关键词时返回最近经验",
        tier: "T0",
        args: &[
            ("query", "可选，空格分隔关键词"),
            ("limit", "可选，默认 4，最大 8"),
        ],
    },
    Spec {
        name: "knowledge_search",
        label: "检索知识库",
        description: "检索内置 CTF 原理知识库，返回匹配条目（只读）",
        tier: "T0",
        args: &[
            ("query", "必填，检索关键词"),
            ("family", "可选，知识分类；省略为全部分类"),
            ("limit", "可选，返回条数，默认 5，最大 20"),
        ],
    },
    Spec {
        name: "knowledge_read",
        label: "读取知识库节点",
        description: "按节点 id 读取内置 CTF 原理知识库条目全文（只读）",
        tier: "T0",
        args: &[("id", "必填，知识节点 id")],
    },
    Spec {
        name: "web_search",
        label: "联网搜索",
        description: "联网搜索公开网页资料，返回标题、链接与摘要（只读）",
        tier: "T0",
        args: &[
            ("query", "必填，搜索关键词"),
            ("limit", "可选，返回条数，默认 5，最大 20"),
        ],
    },
    Spec {
        name: "settings_list",
        label: "读取设置",
        description: "只读查看真实设置项；密钥不显示值",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "model_status",
        label: "模型状态",
        description: "读取中控台模型连接摘要（不含密钥）",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "btfly_status",
        label: "BTFLy 状态",
        description: "探测 BTFLy 守护进程是否可达及版本摘要",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "swarm_status",
        label: "蜂群状态",
        description: "统计蜂群相关进程数量（不返回路径）",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "automation_get",
        label: "读取自动化",
        description: "读取自动化配置（自动交接、tick 间隔、步数、端口）",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "automation_status",
        label: "自动值守状态",
        description: "只读查看自动值守规则（平台自动读题、自动交接）开关、最近执行、就绪缺失与错误",
        tier: "T0",
        args: NONE,
    },
    Spec {
        name: "suggest_actions",
        label: "提供快捷操作",
        description: "向界面提供 1–4 个快捷建议（label 及可选 prompt/tool/args/page/tab）",
        tier: "T0",
        args: &[(
            "actions",
            "必填，快捷建议数组；每项 {label, prompt?, tool?, args?, page?, tab?}",
        )],
    },
    Spec {
        name: "observe_pause",
        label: "暂停观察",
        description: "暂停赛事观察（不影响入档与录像）",
        tier: "T1",
        args: &[("contest", "可选，赛事编号")],
    },
    Spec {
        name: "observe_resume",
        label: "恢复观察",
        description: "恢复赛事观察",
        tier: "T1",
        args: &[("contest", "可选，赛事编号")],
    },
    Spec {
        name: "contest_plan_set",
        label: "更新赛事计划",
        description: "整体保存赛事计划 JSON",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("plan", "必填，完整计划对象"),
        ],
    },
    Spec {
        name: "handoff_create",
        label: "生成交接单",
        description: "为题目生成困难题交接提示词与交接单",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("reason", "可选，交接原因，默认 manual"),
        ],
    },
    Spec {
        name: "handoff_dispatch",
        label: "投递交接包",
        description: "把交接提示词与附件写入交接目录 inbox",
        tier: "T1",
        args: &[("contest", "可选，赛事编号"), ("task", "必填，题号")],
    },
    Spec {
        name: "handoff_collect",
        label: "收取回传",
        description: "读取交接目录 outbox 回传并归档",
        tier: "T1",
        args: &[("contest", "可选，赛事编号"), ("task", "必填，题号")],
    },
    Spec {
        name: "handoff_cancel",
        label: "取消交接单",
        description: "取消进行中的交接单",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("reason", "可选，取消原因，默认 manual"),
        ],
    },
    Spec {
        name: "handoff_tick",
        label: "推进交接值守",
        description: "对单个赛事执行一次自动交接推进",
        tier: "T1",
        args: &[("contest", "可选，仅一个赛事时自动选择")],
    },
    Spec {
        name: "rebuild",
        label: "重建索引",
        description: "重建工作区索引并核对历史",
        tier: "T1",
        args: NONE,
    },
    Spec {
        name: "batch_tasks",
        label: "批量登记题目",
        description: "按 {task,category,title} 数组批量建题",
        tier: "T1",
        args: &[("contest", "可选，赛事编号"), ("rows", "必填，题目行数组")],
    },
    Spec {
        name: "file_inbox_item",
        label: "归档收件材料",
        description: "把收件箱材料归档到指定题目",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("id", "必填，收件箱材料编号"),
        ],
    },
    Spec {
        name: "unfile_entry",
        label: "撤销归档",
        description: "撤销指定归档修订，原件保留在收件箱",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("rev", "必填，要撤销的归档修订号"),
        ],
    },
    Spec {
        name: "review_set",
        label: "设置复核状态",
        description: "设置题目人工复核状态（in-review/done/deferred/pending）",
        tier: "T1",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("status", "必填，复核状态"),
        ],
    },
    Spec {
        name: "export_contest",
        label: "导出赛事",
        description: "先预览再导出赛事到导出目录下的新目录",
        tier: "T1",
        args: &[("contest", "可选，赛事编号")],
    },
    Spec {
        name: "set_automation",
        label: "更新自动化",
        description: "合并更新自动化配置白名单字段并校验范围",
        tier: "T1",
        args: &[("patch", "必填，包含待修改字段的对象")],
    },
    Spec {
        name: "swarm_send_message",
        label: "发送蜂群消息",
        description: "向本机蜂群协调器发送协调消息",
        tier: "T1",
        args: &[
            ("text", "必填，消息文本（1–2000 字）"),
            ("port", "可选，端口，默认取自动化设置"),
        ],
    },
    Spec {
        name: "wp_draft",
        label: "生成 WP 草稿",
        description: "为题目写入带 AI 溯源头的新 WP 正式版文件（不覆盖已有正式稿）",
        tier: "T2",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("content", "必填，草稿正文"),
        ],
    },
    Spec {
        name: "handoff_config",
        label: "交接设置",
        description: "配置交接目录、平台地址与是否自动值守",
        tier: "T2",
        args: &[
            ("contest", "可选，赛事编号"),
            ("bridge", "必填，本机绝对交接目录"),
            ("platform", "必填，平台 http(s) 地址"),
            ("auto", "必填，布尔值"),
        ],
    },
    Spec {
        name: "handoff_submit",
        label: "提交平台",
        description: "用回传的 flag 向平台提交一次并保存回执",
        tier: "T2",
        args: &[
            ("contest", "可选，赛事编号"),
            ("task", "必填，题号"),
            ("token", "可选，默认使用已保存令牌"),
        ],
    },
    Spec {
        name: "batch_attach_dir",
        label: "批量导入附件目录",
        description: "把本机附件目录按题号入档，未匹配文件进入收件箱",
        tier: "T2",
        args: &[
            ("contest", "可选，赛事编号"),
            ("dir", "必填，本机绝对目录"),
            ("category", "可选，附件分类"),
        ],
    },
    Spec {
        name: "btfly_start",
        label: "启动 BTFLy",
        description: "启动本机 BTFLy 守护程序并等待就绪",
        tier: "T2",
        args: NONE,
    },
    Spec {
        name: "btfly_abort",
        label: "中止 BTFLy 任务",
        description: "请求 BTFLy 中止指定任务",
        tier: "T2",
        args: &[("task_id", "必填，BTFLy 任务编号")],
    },
    Spec {
        name: "swarm_start",
        label: "启动蜂群",
        description: "请求后台启动蜂群脚本",
        tier: "T2",
        args: &[("mode", "可选，启动模式，默认 solve")],
    },
    Spec {
        name: "swarm_stop",
        label: "停止蜂群",
        description: "结束本机蜂群相关进程（不含自身）",
        tier: "T2",
        args: NONE,
    },
];

pub fn tier_of(tool: &str) -> Option<&'static str> {
    SPECS.iter().find(|s| s.name == tool).map(|s| s.tier)
}

pub fn label_of(tool: &str) -> &'static str {
    SPECS
        .iter()
        .find(|s| s.name == tool)
        .map_or("工具", |s| s.label)
}

pub fn is_t2(tool: &str) -> bool {
    tier_of(tool) == Some("T2")
}

pub fn registry() -> Value {
    let tools: Vec<Value> = SPECS
        .iter()
        .map(|spec| {
            let mut args = serde_json::Map::new();
            for (k, v) in spec.args {
                args.insert((*k).to_string(), json!(v));
            }
            json!({
                "name": spec.name,
                "label": spec.label,
                "description": spec.description,
                "tier": spec.tier,
                "confirm": spec.tier == "T2",
                "args": Value::Object(args)
            })
        })
        .collect();
    json!({"ok": true, "tools": tools})
}

// ---------------------------------------------------------------------------
// 工作区上下文
// ---------------------------------------------------------------------------

enum Backend {
    Host,
    Direct(ccb_archive::Archive),
    Shared {
        archive: Arc<ccb_archive::Archive>,
        lock: Arc<Mutex<()>>,
    },
}

pub struct Workspace<'a> {
    exe: PathBuf,
    root: &'a Path,
    ws: &'a str,
    backend: Backend,
}

fn hide_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
}

fn host_request(
    exe: &Path,
    root: &Path,
    ws: &str,
    op: &str,
    args: &[String],
) -> ccb_archive::Result<Value> {
    use std::io::Write;
    let body = serde_json::to_vec(args)?;
    if body.len() > 1024 * 1024 {
        return Err("请求参数过大".into());
    }
    let mut cmd = Command::new(exe);
    cmd.args(["request-stdin", ws, op])
        .env("CCB_EXPECT_ROOT", root);
    hide_command(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动本机档案服务：{e}"))?;
    let sent = child
        .stdin
        .take()
        .ok_or("本机请求通道未连接")
        .and_then(|mut stdin| stdin.write_all(&body).map_err(|_| "本机请求传送中断"));
    let output = child
        .wait_with_output()
        .map_err(|e| format!("本机请求中断：{e}"))?;
    sent?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let err = text
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str::<Value>(line).ok())
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned));
        if let Some(err) = err {
            return Err(err.into());
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("本机服务未响应，请重新连接。".into());
        }
        let last = trimmed.lines().last().unwrap_or(trimmed);
        return Err(format!("本机服务返回错误：{last}").into());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "无法识别后台响应".into())
}

impl<'a> Workspace<'a> {
    pub fn open(root: &'a Path, ws: &'a str) -> ccb_archive::Result<Self> {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序：{e}"))?;
        let is_host = exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("ccb-archive-host.exe"));
        if is_host {
            match host_request(&exe, root, ws, "ping", &[]) {
                Ok(v) if v.get("online").and_then(Value::as_bool) == Some(true) => {
                    return Ok(Self {
                        exe,
                        root,
                        ws,
                        backend: Backend::Host,
                    });
                }
                Ok(_) | Err(_) => match ccb_archive::Archive::open(root) {
                    Ok(archive) => {
                        if !ws.is_empty() {
                            archive.require_workspace(ws)?;
                        }
                        return Ok(Self {
                            exe,
                            root,
                            ws,
                            backend: Backend::Direct(archive),
                        });
                    }
                    Err(_) => {
                        return Err("本机档案服务未响应，且无法直接打开工作区".into());
                    }
                },
            }
        }
        let archive = ccb_archive::Archive::open(root)?;
        if !ws.is_empty() {
            archive.require_workspace(ws)?;
        }
        Ok(Self {
            exe,
            root,
            ws,
            backend: Backend::Direct(archive),
        })
    }

    /// 进程内常驻 worker（core-serve / serve）直接打开工作区，不 spawn `request-stdin ping` 子进程。
    pub fn open_direct(root: &'a Path, ws: &'a str) -> ccb_archive::Result<Self> {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序：{e}"))?;
        let archive = ccb_archive::Archive::open(root)?;
        if !ws.is_empty() {
            archive.require_workspace(ws)?;
        }
        Ok(Self {
            exe,
            root,
            ws,
            backend: Backend::Direct(archive),
        })
    }

    /// 常驻 host 进程内共享同一 Archive 与操作串行锁（R3）：不 spawn 子进程，也不二次加锁打开工作区。
    pub fn open_shared(
        archive: Arc<ccb_archive::Archive>,
        lock: Arc<Mutex<()>>,
        root: &'a Path,
        ws: &'a str,
    ) -> ccb_archive::Result<Self> {
        let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序：{e}"))?;
        if !ws.is_empty() {
            let _guard = lock
                .lock()
                .map_err(|_| "本机档案锁不可用，请重试".to_string())?;
            archive.require_workspace(ws)?;
        }
        Ok(Self {
            exe,
            root,
            ws,
            backend: Backend::Shared { archive, lock },
        })
    }

    pub fn call(&self, op: &str, args: &[String]) -> ccb_archive::Result<Value> {
        match &self.backend {
            Backend::Host => host_request(&self.exe, self.root, self.ws, op, args),
            Backend::Direct(archive) => ccb_commands::dispatch(archive, op, args),
            Backend::Shared { archive, lock } => {
                let _guard = lock
                    .lock()
                    .map_err(|_| "本机档案锁不可用，请重试".to_string())?;
                ccb_commands::dispatch(archive, op, args)
            }
        }
    }

    pub fn snapshot(&self) -> ccb_archive::Result<Value> {
        self.call("snapshot", &[])
    }

    pub fn resolve_contest(&self, args: &Value) -> ccb_archive::Result<String> {
        if let Some(c) = args
            .get("contest")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(c.to_string());
        }
        let snap = self.snapshot()?;
        let ids: Vec<String> = snap["contests"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        if ids.len() == 1 {
            Ok(ids[0].clone())
        } else {
            Err("请指定赛事编号".into())
        }
    }

    pub fn task_row(&self, contest: &str, task: &str) -> ccb_archive::Result<Value> {
        let snap = self.snapshot()?;
        find_task(&snap, contest, task)
            .cloned()
            .ok_or_else(|| format!("未找到题目：{task}").into())
    }

    pub fn task_revision(&self, contest: &str, task: &str) -> ccb_archive::Result<u64> {
        let row = self.task_row(contest, task)?;
        row["revision"]
            .as_u64()
            .ok_or_else(|| "题目修订信息缺失".to_string().into())
    }

    pub fn contest_event_revision(&self, contest: &str) -> ccb_archive::Result<u64> {
        let snap = self.snapshot()?;
        find_contest(&snap, contest)
            .and_then(|row| row["event_revision"].as_u64())
            .ok_or_else(|| "赛事事件修订信息缺失".to_string().into())
    }
}

fn find_task<'v>(snap: &'v Value, contest: &str, task: &str) -> Option<&'v Value> {
    snap["tasks"]
        .as_array()?
        .iter()
        .find(|row| row["contest"].as_str() == Some(contest) && row["task"].as_str() == Some(task))
}

fn find_contest<'v>(snap: &'v Value, contest: &str) -> Option<&'v Value> {
    snap["contests"]
        .as_array()?
        .iter()
        .find(|row| row["id"].as_str() == Some(contest))
}

fn compact_handoff(row: &Value) -> Value {
    match row.get("handoff").and_then(Value::as_object) {
        Some(h) => json!({
            "id": h.get("id").cloned().unwrap_or(Value::Null),
            "state": h.get("state").cloned().unwrap_or(Value::Null),
            "status": h.get("status").cloned().unwrap_or(Value::Null)
        }),
        None => Value::Null,
    }
}

fn compact_task(row: &Value) -> Value {
    let missing = row
        .get("unregistered")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    json!({
        "contest": row.get("contest").cloned().unwrap_or(Value::Null),
        "task": row.get("task").cloned().unwrap_or(Value::Null),
        "title": row.get("title").cloned().unwrap_or(Value::Null),
        "category": row.get("category").cloned().unwrap_or(Value::Null),
        "revision": row.get("revision").cloned().unwrap_or(Value::Null),
        "review": row.get("review").cloned().unwrap_or(Value::Null),
        "handoff": compact_handoff(row),
        "wp": row.get("wp").cloned().unwrap_or(Value::Null),
        "missing": missing
    })
}

pub fn compact_snapshot(snap: &Value, task_cap: usize) -> Value {
    let contests: Vec<Value> = snap["contests"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    json!({
                        "id": row.get("id").cloned().unwrap_or(Value::Null),
                        "name": row.get("name").cloned().unwrap_or(Value::Null),
                        "event_revision": row.get("event_revision").cloned().unwrap_or(Value::Null),
                        "started_ms": row.get("started_ms").cloned().unwrap_or(Value::Null),
                        "ended_ms": row.get("ended_ms").cloned().unwrap_or(Value::Null)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let all_tasks = snap["tasks"].as_array().cloned().unwrap_or_default();
    let total = all_tasks.len();
    let tasks: Vec<Value> = all_tasks.iter().take(task_cap).map(compact_task).collect();
    store::sanitize_json(&json!({
        "contests": contests,
        "tasks": tasks,
        "counts": {"contests": contests.len(), "tasks": total}
    }))
}

// ---------------------------------------------------------------------------
// 模型摘要与工具结果构造
// ---------------------------------------------------------------------------

pub fn model_summary_for(info: &Value, app: &str) -> Value {
    let rec = &info["apps"][app];
    let iface = rec
        .get("interface")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let model = rec
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let state = rec["status"]["state"].as_str().unwrap_or("unconfigured");
    let verified = state == "verified";
    let has_secret = iface
        .and_then(|id| {
            info["interfaces"].as_array()?.iter().find_map(|item| {
                (item["id"].as_str() == Some(id))
                    .then(|| item["has_secret"].as_bool().unwrap_or(false))
            })
        })
        .unwrap_or(false);
    let env_configured = match app {
        "swarm" => info["files"]["swarm_env"]["has_model_config"]
            .as_bool()
            .unwrap_or(false),
        "btfly" => info["files"]["btfly_env"]["has_model_config"]
            .as_bool()
            .unwrap_or(false),
        _ => false,
    };
    let configured = if app == "console" {
        iface.is_some() && model.is_some() && has_secret
    } else {
        has_secret || env_configured || matches!(state, "verified" | "saved" | "changed")
    };
    json!({
        "app": app,
        "interface": iface,
        "model": model,
        "verified": verified,
        "configured": configured
    })
}

pub fn model_summary(layout: &Layout, secret_dir: &Path) -> ccb_archive::Result<Value> {
    let info = ccb_archive::models::request_at(layout, secret_dir, "models-info", &[])?;
    Ok(model_summary_for(&info, "console"))
}

fn ok_result(summary: impl Into<String>, data: Value) -> Value {
    let text = store::sanitize_for_model(&summary.into());
    json!({
        "ok": true,
        "summary": store::truncate_chars(&text, 800),
        "data": data
    })
}

fn fail_result(message: impl Into<String>) -> Value {
    let text = store::sanitize_for_model(&message.into());
    let short = store::truncate_chars(&text, 800);
    json!({"ok": false, "summary": short, "error": short})
}

/// 统计检索结果条数：优先 count 字段，其次兼容常见列表字段。
fn result_count(data: &Value) -> usize {
    data.get("count")
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
        .unwrap_or_else(|| {
            ["items", "results", "hits", "matches", "nodes", "rows"]
                .iter()
                .find_map(|key| data.get(*key).and_then(Value::as_array).map(Vec::len))
                .unwrap_or(0)
        })
}

fn req_text<'a>(args: &'a Value, key: &str) -> ccb_archive::Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少必填参数：{key}").into())
}

fn opt_text(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn u64_arg(args: &Value, key: &str) -> ccb_archive::Result<Option<u64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            .map(Some)
            .ok_or_else(|| format!("参数 {key} 必须是非负整数").into()),
    }
}

// ---------------------------------------------------------------------------
// 执行入口
// ---------------------------------------------------------------------------

/// 快捷建议允许跳转的页面白名单。
pub const SUGGESTION_PAGES: [&str; 8] = [
    "overview", "agent", "screens", "review", "archive", "usage", "tools", "settings",
];
pub const SUGGESTION_MAX_ITEMS: usize = 4;
const SUGGESTION_LABEL_MAX: usize = 40;
const SUGGESTION_TAB_MAX: usize = 32;
const SUGGESTION_PROMPT_MAX: usize = 2000;

/// 校验并裁剪快捷建议：最多 4 条；仅保留 label/prompt/tool/args/page/tab；
/// label ≤ 40 字；page 仅允许白名单页面；tab ≤ 32 字；其余字段丢弃。
pub fn normalize_suggestions(raw: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for item in raw {
        if out.len() >= SUGGESTION_MAX_ITEMS {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let field = |key: &str| {
            obj.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
        };
        let prompt = field("prompt");
        let tool = field("tool");
        let raw_label = field("label");
        let label_src = if !raw_label.is_empty() {
            raw_label
        } else if !prompt.is_empty() {
            prompt
        } else if !tool.is_empty() {
            tool
        } else {
            continue;
        };
        let label =
            store::truncate_chars(&store::sanitize_for_model(label_src), SUGGESTION_LABEL_MAX);
        if label.trim().is_empty() {
            continue;
        }
        let mut entry = serde_json::Map::new();
        entry.insert("label".to_string(), json!(label));
        if !prompt.is_empty() {
            entry.insert(
                "prompt".to_string(),
                json!(store::truncate_chars(
                    &store::sanitize_for_model(prompt),
                    SUGGESTION_PROMPT_MAX
                )),
            );
        }
        if !tool.is_empty() && tool.chars().count() <= 64 {
            entry.insert("tool".to_string(), json!(tool));
        }
        if let Some(args) = obj.get("args").filter(|v| v.is_object()) {
            entry.insert("args".to_string(), store::sanitize_json(args));
        }
        let page = field("page");
        if SUGGESTION_PAGES.contains(&page) {
            entry.insert("page".to_string(), json!(page));
        }
        let tab = field("tab");
        if !tab.is_empty() {
            entry.insert(
                "tab".to_string(),
                json!(store::truncate_chars(
                    &store::sanitize_for_model(tab),
                    SUGGESTION_TAB_MAX
                )),
            );
        }
        out.push(Value::Object(entry));
    }
    out
}

pub(crate) fn suggest_actions_result(args: &Value) -> ccb_archive::Result<Value> {
    let raw = args
        .get("actions")
        .and_then(Value::as_array)
        .ok_or("缺少必填参数：actions（快捷建议数组）")?;
    if raw.is_empty() {
        return Err("actions 至少需要 1 条快捷建议".into());
    }
    let items = normalize_suggestions(raw);
    if items.is_empty() {
        return Err("actions 中没有有效的快捷建议".into());
    }
    Ok(json!({
        "ok": true,
        "summary": "已提供快捷建议",
        "suggestions": items,
    }))
}

pub fn execute(host: &Host, ws: &Workspace, tool: &str, args: &Value) -> Value {
    let Some(tier) = tier_of(tool) else {
        return fail_result(format!("未知工具或不允许的工具：{tool}"));
    };
    if tier == "T3" {
        return fail_result(format!("不允许的工具：{tool}"));
    }
    let empty = json!({});
    let args = if args.is_null() {
        &empty
    } else if args.is_object() {
        args
    } else {
        return fail_result("工具参数必须是 JSON 对象");
    };
    match run_tool(host, ws, tool, args) {
        Ok(v) => v,
        Err(e) => fail_result(e.to_string()),
    }
}

fn run_tool(host: &Host, ws: &Workspace, tool: &str, args: &Value) -> ccb_archive::Result<Value> {
    match tool {
        "snapshot" => {
            let snap = ws.snapshot()?;
            let data = compact_snapshot(&snap, 120);
            let summary = format!(
                "当前 {} 个赛事、{} 道题（快照已脱敏裁剪）。",
                data["counts"]["contests"], data["counts"]["tasks"]
            );
            Ok(ok_result(summary, data))
        }
        "list_tasks" => {
            let c = ws.resolve_contest(args)?;
            let snap = ws.snapshot()?;
            let rows: Vec<Value> = snap["tasks"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter(|row| row["contest"].as_str() == Some(c.as_str()))
                        .map(compact_task)
                        .collect()
                })
                .unwrap_or_default();
            let names: Vec<String> = rows
                .iter()
                .take(12)
                .map(|row| {
                    format!(
                        "{}（{} / {}）",
                        row["task"].as_str().unwrap_or(""),
                        row["title"].as_str().unwrap_or(""),
                        row["review"].as_str().unwrap_or("未登记")
                    )
                })
                .collect();
            let summary = format!(
                "赛事 {} 共 {} 题：{}",
                c,
                rows.len(),
                if names.is_empty() {
                    "暂无题目".to_string()
                } else {
                    names.join("；")
                }
            );
            Ok(ok_result(summary, json!({"contest": c, "tasks": rows})))
        }
        "task_detail" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let row = ws.task_row(&c, t)?;
            let data = store::sanitize_json(&row);
            let summary = format!(
                "题目 {}/{}：{}；分类 {}；修订 {}；复核 {}；WP {}；交接 {}；缺失 {} 项。",
                c,
                t,
                row["title"].as_str().unwrap_or(""),
                row["category"].as_str().unwrap_or(""),
                row["revision"].as_u64().unwrap_or(0),
                row["review"].as_str().unwrap_or("未登记"),
                row["wp"].as_str().unwrap_or(""),
                row["handoff"]["state"].as_str().unwrap_or("无"),
                row["unregistered"].as_array().map(Vec::len).unwrap_or(0)
            );
            Ok(ok_result(summary, data))
        }
        "contest_plan" => {
            let c = ws.resolve_contest(args)?;
            let data = ws.call("contest-plan", std::slice::from_ref(&c))?;
            let owner = data["plan"]["owner"].as_str().unwrap_or("未填写");
            let tz = data["plan"]["timezone"].as_str().unwrap_or("未填写");
            let history = data["history"].as_array().map(Vec::len).unwrap_or(0);
            Ok(ok_result(
                format!(
                    "赛事 {c} 计划：负责人 {}，时区 {}，历史 {history} 条。",
                    owner, tz
                ),
                store::sanitize_json(&data),
            ))
        }
        "observe_state" => {
            let c = ws.resolve_contest(args)?;
            let data = ws.call("observe-state", std::slice::from_ref(&c))?;
            let paused = data["paused"].as_bool().unwrap_or(false);
            Ok(ok_result(
                format!(
                    "赛事 {c} 观察状态：{}。",
                    if paused { "已暂停" } else { "观察中" }
                ),
                data,
            ))
        }
        "handoff_view" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let data = ws.call("handoff-view", &[c.clone(), t.to_string()])?;
            let count = data["handoffs"].as_array().map(Vec::len).unwrap_or(0);
            let latest = data["handoffs"]
                .as_array()
                .and_then(|rows| rows.last())
                .map(|row| {
                    format!(
                        "{} {}",
                        row["id"].as_str().unwrap_or(""),
                        row["state"].as_str().unwrap_or("")
                    )
                })
                .unwrap_or_else(|| "无交接单".to_string());
            Ok(ok_result(
                format!("题目 {c}/{t} 交接记录 {count} 条，最新：{latest}。"),
                store::sanitize_json(&data),
            ))
        }
        "preflight" => {
            let data = ws.call("preflight", &[])?;
            let issues = data["issues"].as_array().map(Vec::len).unwrap_or(0);
            let ok = data["write_ok"].as_bool().unwrap_or(false)
                && data["index_ok"].as_bool().unwrap_or(false)
                && data["staging"].as_u64().unwrap_or(0) == 0;
            let issue_text: Vec<String> = data["issues"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .take(3)
                        .collect()
                })
                .unwrap_or_default();
            Ok(ok_result(
                format!(
                    "档案体检：{}；索引{}；暂存 {} 项；问题 {} 条{}。",
                    if data["write_ok"].as_bool().unwrap_or(false) {
                        "写入正常"
                    } else {
                        "写入异常"
                    },
                    if data["index_ok"].as_bool().unwrap_or(false) {
                        "正常"
                    } else {
                        "异常"
                    },
                    data["staging"].as_u64().unwrap_or(0),
                    issues,
                    if issue_text.is_empty() {
                        String::new()
                    } else {
                        format!("（{}）", issue_text.join("；"))
                    }
                ),
                json!({"ok": ok, "issues": issues, "data": store::sanitize_json(&data)}),
            ))
        }
        "recovery_summary" => {
            let data = ws.call("recovery-summary", &[])?;
            Ok(ok_result(
                format!(
                    "恢复摘要：题目 {}，无材料 {}，索引{}，暂存 {}，收件箱待处理 {}，核对异常 {}。",
                    data["tasks_total"].as_u64().unwrap_or(0),
                    data["tasks_without_material"].as_u64().unwrap_or(0),
                    if data["index_ok"].as_bool().unwrap_or(false) {
                        "正常"
                    } else {
                        "异常"
                    },
                    data["pending_staging"].as_u64().unwrap_or(0),
                    data["inbox_pending"].as_u64().unwrap_or(0),
                    data["verify_bad"].as_u64().unwrap_or(0)
                ),
                data,
            ))
        }
        "inbox_list" => {
            let c = ws.resolve_contest(args)?;
            let page = u64_arg(args, "page")?.unwrap_or(0);
            let data = ws.call("inbox", &[c.clone(), page.to_string()])?;
            Ok(ok_result(
                format!(
                    "赛事 {c} 收件箱：共 {} 份，待处理 {} 份，第 {}/{} 页。",
                    data["total"].as_u64().unwrap_or(0),
                    data["pending"].as_u64().unwrap_or(0),
                    data["page"].as_u64().unwrap_or(0) + 1,
                    data["pages"].as_u64().unwrap_or(1)
                ),
                store::sanitize_json(&data),
            ))
        }
        "skill_list" => {
            let data = agent::skill_list(host.layout)?;
            let skills = data["skills"].as_array().cloned().unwrap_or_default();
            let names: Vec<String> = skills
                .iter()
                .take(12)
                .map(|s| {
                    format!(
                        "{}{}",
                        s["name"].as_str().unwrap_or(""),
                        if s["enabled"].as_bool().unwrap_or(true) {
                            ""
                        } else {
                            "（已停用）"
                        }
                    )
                })
                .collect();
            Ok(ok_result(
                format!("共 {} 个技能：{}", skills.len(), names.join("、")),
                json!({"skills": skills}),
            ))
        }
        "skill_load" => {
            let data = agent::skill_load(host.layout, args)?;
            let name = data["name"].as_str().unwrap_or("");
            let content = data["content"].as_str().unwrap_or("");
            Ok(ok_result(
                format!("已加载技能 {name}（{} 字）。", content.chars().count()),
                data,
            ))
        }
        "experience_search" => {
            let data = agent::experience_search(host.layout, args)?;
            let items = data["items"].as_array().cloned().unwrap_or_default();
            let brief: Vec<String> = items
                .iter()
                .take(4)
                .map(|item| {
                    format!(
                        "[{}] {}：{}",
                        item["id"].as_str().unwrap_or(""),
                        item["trigger"].as_str().unwrap_or(""),
                        item["lesson"].as_str().unwrap_or("")
                    )
                })
                .collect();
            Ok(ok_result(
                format!(
                    "找到 {} 条经验{}",
                    items.len(),
                    if brief.is_empty() {
                        String::new()
                    } else {
                        format!("：{}", brief.join("；"))
                    }
                ),
                json!({"items": items}),
            ))
        }
        "knowledge_search" => {
            let query = req_text(args, "query")?;
            let family = opt_text(args, "family").unwrap_or_default();
            let limit = u64_arg(args, "limit")?.unwrap_or(5).clamp(1, 20) as usize;
            let data = ccb_archive::knowledge::search(host.layout, query, &family, limit)?;
            if data.get("available").and_then(Value::as_bool) == Some(false) {
                let reason = data
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("知识库不可用");
                return Err(format!("知识库检索失败：{reason}").into());
            }
            let count = result_count(&data);
            Ok(ok_result(format!("知识库检索完成：{count} 条结果。"), data))
        }
        "knowledge_read" => {
            let id = req_text(args, "id")?;
            let data = ccb_archive::knowledge::read_node(host.layout, id)?;
            let title = data
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            Ok(ok_result(format!("已读取知识节点 {id}：{title}。"), data))
        }
        "web_search" => {
            let query = req_text(args, "query")?;
            let limit = u64_arg(args, "limit")?.unwrap_or(5).clamp(1, 20) as usize;
            let data = ccb_archive::websearch::search_web(query, limit)?;
            if data.get("ok").and_then(Value::as_bool) == Some(false) {
                let reason = data
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("联网搜索不可用");
                return Err(reason.to_string().into());
            }
            let count = result_count(&data);
            Ok(ok_result(format!("联网搜索完成：{count} 条结果。"), data))
        }
        "settings_list" => {
            let data = settings::list(host)?;
            let groups = data["groups"].as_array().map(Vec::len).unwrap_or(0);
            let items: usize = data["groups"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|g| g["items"].as_array().map(Vec::len).unwrap_or(0))
                        .sum()
                })
                .unwrap_or(0);
            Ok(ok_result(
                format!("设置共 {groups} 组、{items} 项（只读视图，密钥不显示值）。"),
                store::sanitize_json(&data),
            ))
        }
        "model_status" => {
            let data = model_summary(host.layout, host.secret_dir)?;
            let summary = format!(
                "中控台模型：{}；接口 {}；模型 {}；{}。",
                if data["configured"].as_bool().unwrap_or(false) {
                    "已配置"
                } else {
                    "未配置"
                },
                data["interface"].as_str().unwrap_or("未选择"),
                data["model"].as_str().unwrap_or("未选择"),
                if data["verified"].as_bool().unwrap_or(false) {
                    "已验证"
                } else {
                    "未验证"
                }
            );
            Ok(ok_result(summary, data))
        }
        "btfly_status" => {
            let data = adapters::btfly_status(host.layout);
            let summary = if data["reachable"].as_bool().unwrap_or(false) {
                format!(
                    "BTFLy 运行中：版本 {}，模型网关 {} 个模型。",
                    data["version"].as_str().unwrap_or("未知"),
                    data["modelGateway"]["models"].as_u64().unwrap_or(0)
                )
            } else {
                format!(
                    "BTFLy 未运行：{}",
                    data["error"].as_str().unwrap_or("无法连接")
                )
            };
            Ok(ok_result(summary, data))
        }
        "swarm_status" => {
            let data = adapters::swarm_status().map_err(|e| e.to_string())?;
            let running = data["running"].as_u64().unwrap_or(0);
            let summary = if running == 0 {
                "蜂群未运行（0 个进程）。".to_string()
            } else {
                format!("蜂群运行中：{running} 个进程。")
            };
            Ok(ok_result(summary, data))
        }
        "automation_get" => {
            let data = store::read_automation(host.layout);
            let summary = format!(
                "自动化：自动交接{}，tick {} 秒，步数上限 {}，蜂群端口 {}。",
                if data["auto_handoff_btfly"].as_bool().unwrap_or(false) {
                    "开启"
                } else {
                    "关闭"
                },
                data["tick_seconds"].as_u64().unwrap_or(20),
                data["max_steps"].as_u64().unwrap_or(6),
                data["swarm_msg_port"].as_u64().unwrap_or(9400)
            );
            Ok(ok_result(summary, json!({"automation": data})))
        }
        "automation_status" => {
            let data = crate::automation::status(host)?;
            let rules = data["rules"].as_array().cloned().unwrap_or_default();
            let brief: Vec<String> = rules
                .iter()
                .map(|r| {
                    format!(
                        "{}：{}（{}）",
                        r["label"].as_str().unwrap_or("规则"),
                        match r["state"].as_str().unwrap_or("") {
                            "ok" => "正常",
                            "error" => "异常",
                            "blocked" => "未就绪",
                            "off" => "未开启",
                            "pending" => "等待首轮",
                            "waiting" => "等待事件",
                            other => other,
                        },
                        r["detail"].as_str().unwrap_or("")
                    )
                })
                .collect();
            Ok(ok_result(
                format!("自动值守：{}", brief.join("；")),
                store::sanitize_json(&data),
            ))
        }
        "observe_pause" | "observe_resume" => {
            let c = ws.resolve_contest(args)?;
            let op = if tool == "observe_pause" {
                "observe-pause"
            } else {
                "observe-resume"
            };
            let data = ws.call(op, std::slice::from_ref(&c))?;
            let paused = data["paused"].as_bool().unwrap_or(false);
            Ok(ok_result(
                format!("赛事 {c} 观察已{}。", if paused { "暂停" } else { "恢复" }),
                data,
            ))
        }
        "contest_plan_set" => {
            let c = ws.resolve_contest(args)?;
            let plan = args
                .get("plan")
                .filter(|v| v.is_object())
                .ok_or("缺少必填参数：plan（必须是 JSON 对象）")?;
            let data = ws.call("contest-plan-set", &[c.clone(), plan.to_string()])?;
            Ok(ok_result(
                format!("已更新赛事 {c} 的计划。"),
                store::sanitize_json(&data),
            ))
        }
        "handoff_create" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let reason = opt_text(args, "reason").unwrap_or_else(|| "manual".into());
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "handoff-create",
                &[c.clone(), t.to_string(), reason, key, rev.to_string()],
            )?;
            Ok(ok_result(
                format!("已为 {c}/{t} 生成交接提示词与交接单。"),
                data,
            ))
        }
        "handoff_dispatch" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "handoff-dispatch",
                &[c.clone(), t.to_string(), key, rev.to_string()],
            )?;
            Ok(ok_result(
                format!("已把 {c}/{t} 的交接包写入交接目录。"),
                data,
            ))
        }
        "handoff_collect" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "handoff-collect",
                &[c.clone(), t.to_string(), key, rev.to_string()],
            )?;
            Ok(ok_result(
                format!("已收取 {c}/{t} 的交接回传并归档。"),
                data,
            ))
        }
        "handoff_cancel" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let reason = opt_text(args, "reason").unwrap_or_else(|| "manual".into());
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "handoff-cancel",
                &[c.clone(), t.to_string(), reason, key, rev.to_string()],
            )?;
            Ok(ok_result(format!("已取消 {c}/{t} 的进行中交接单。"), data))
        }
        "handoff_tick" => {
            let c = ws.resolve_contest(args)?;
            let data = ws.call("handoff-tick", std::slice::from_ref(&c))?;
            let count = data["actions"].as_array().map(Vec::len).unwrap_or(0);
            let note = data["note"].as_str().unwrap_or("");
            Ok(ok_result(
                if note.is_empty() {
                    format!("赛事 {c} 交接值守完成，执行 {count} 个动作。")
                } else {
                    format!("赛事 {c} 交接值守：{note}。")
                },
                store::sanitize_json(&data),
            ))
        }
        "rebuild" => {
            let data = ws.call("rebuild", &[])?;
            Ok(ok_result(
                format!(
                    "已重建索引，共 {} 题。",
                    data["rebuilt_tasks"].as_u64().unwrap_or(0)
                ),
                data,
            ))
        }
        "batch_tasks" => {
            let c = ws.resolve_contest(args)?;
            let rows = args
                .get("rows")
                .filter(|v| v.is_array())
                .ok_or("缺少必填参数：rows（必须是数组）")?;
            let data = ws.call("batch-tasks", &[c.clone(), rows.to_string()])?;
            Ok(ok_result(
                format!(
                    "赛事 {c} 批量登记：新建 {}，已存在 {}，失败 {}。",
                    data["created"].as_array().map(Vec::len).unwrap_or(0),
                    data["existing"].as_array().map(Vec::len).unwrap_or(0),
                    data["failed"].as_array().map(Vec::len).unwrap_or(0)
                ),
                store::sanitize_json(&data),
            ))
        }
        "file_inbox_item" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let id = req_text(args, "id")?;
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "file-material",
                &[
                    c.clone(),
                    t.to_string(),
                    id.to_string(),
                    key,
                    rev.to_string(),
                ],
            )?;
            Ok(ok_result(
                format!("已将收件箱材料 {id} 归档到 {c}/{t}。"),
                data,
            ))
        }
        "unfile_entry" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let rev = u64_arg(args, "rev")?.ok_or("缺少必填参数：rev")?;
            if rev == 0 {
                return Err("参数 rev 必须大于 0".into());
            }
            let key = store::random_key();
            let task_rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "unfile",
                &[
                    c.clone(),
                    t.to_string(),
                    rev.to_string(),
                    key,
                    task_rev.to_string(),
                ],
            )?;
            Ok(ok_result(
                format!("已撤销 {c}/{t} 的归档 r{rev}，原件仍保留在收件箱。"),
                data,
            ))
        }
        "review_set" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let status = req_text(args, "status")?;
            let label = match status {
                "in-review" => "复核中",
                "done" => "队员已结束",
                "deferred" => "暂缓",
                "pending" => "待复核",
                _ => return Err("复核状态只能是 in-review、done、deferred 或 pending".into()),
            };
            let key = store::random_key();
            let task_rev = ws.task_revision(&c, t)?;
            let note_path = store::tmp_dir(host.layout).join(format!(
                "review-{}-{}.txt",
                store::now_ms(),
                store::random_hex()
            ));
            store::atomic_write(
                &note_path,
                format!(
                    "内置 Agent 于 {} 将复核状态设为 {status}（{label}）。",
                    store::now_ms()
                )
                .as_bytes(),
            )?;
            let path_text = note_path.to_string_lossy().to_string();
            let result = ws.call(
                "review",
                &[
                    c.clone(),
                    t.to_string(),
                    status.to_string(),
                    path_text,
                    key,
                    task_rev.to_string(),
                ],
            );
            let _ = fs::remove_file(&note_path);
            let data = result?;
            Ok(ok_result(
                format!("已把 {c}/{t} 的复核状态设为 {label}（{status}）。"),
                data,
            ))
        }
        "export_contest" => {
            let c = ws.resolve_contest(args)?;
            let preview = ws.call("preview-contest", std::slice::from_ref(&c))?;
            let token = preview["preview"]
                .as_str()
                .ok_or("预览失败：缺少预览令牌")?
                .to_string();
            let exports_dir = ccb_archive::storage::storage_info_at(host.layout)
                .ok()
                .and_then(|v| v["exports_dir"].as_str().map(PathBuf::from))
                .unwrap_or_else(|| host.layout.exports_dir());
            let base = exports_dir.join("harness");
            fs::create_dir_all(&base).map_err(|e| format!("无法创建导出目录：{e}"))?;
            let mut stamp = store::now_ms();
            let mut target = base.join(format!("{c}-{stamp}"));
            let mut guard = 0;
            while target.try_exists().unwrap_or(false) && guard < 20 {
                stamp += 1;
                target = base.join(format!("{c}-{stamp}"));
                guard += 1;
            }
            if target.try_exists().unwrap_or(false) {
                return Err("导出目标已存在，请稍后重试".into());
            }
            let target_text = target.to_string_lossy().to_string();
            let result = ws.call("export-contest", &[c.clone(), target_text.clone(), token])?;
            let sha = result["manifest_sha256"].as_str().unwrap_or("");
            let summary = format!(
                "已导出赛事 {c} 到新目录 {c}-{stamp}（清单摘要 {}）。",
                if sha.len() > 16 { &sha[..16] } else { sha }
            );
            Ok(ok_result(
                summary,
                json!({
                    "contest": c,
                    "dir_name": format!("{c}-{stamp}"),
                    "path": store::sanitize_for_model(&target_text),
                    "manifest_sha256": sha
                }),
            ))
        }
        "set_automation" => {
            let patch = args
                .get("patch")
                .filter(|v| v.is_object())
                .ok_or("缺少必填参数：patch（必须是 JSON 对象）")?;
            let automation = store::merge_automation(host.layout, patch)?;
            Ok(ok_result(
                format!(
                    "已更新自动化设置：自动交接{}，tick {} 秒，步数上限 {}，蜂群端口 {}。",
                    if automation["auto_handoff_btfly"].as_bool().unwrap_or(false) {
                        "开启"
                    } else {
                        "关闭"
                    },
                    automation["tick_seconds"].as_u64().unwrap_or(20),
                    automation["max_steps"].as_u64().unwrap_or(6),
                    automation["swarm_msg_port"].as_u64().unwrap_or(9400)
                ),
                json!({"automation": automation}),
            ))
        }
        "swarm_send_message" => {
            let text = req_text(args, "text")?;
            let port = match u64_arg(args, "port")? {
                Some(p) if (1..=65535).contains(&p) => p as u16,
                Some(_) => return Err("参数 port 必须在 1–65535 之间".into()),
                None => store::read_automation(host.layout)["swarm_msg_port"]
                    .as_u64()
                    .filter(|p| (1..=65535).contains(p))
                    .unwrap_or(9400) as u16,
            };
            let data = adapters::swarm_send_message(port, text).map_err(|e| e.to_string())?;
            let summary = match &data {
                Value::Object(map) => {
                    if let Some(msg) = map.get("message").and_then(Value::as_str) {
                        format!("已向蜂群发送消息：{msg}")
                    } else if map.get("queued").and_then(Value::as_bool) == Some(true) {
                        "已向蜂群排队发送消息。".to_string()
                    } else {
                        "已向蜂群发送消息。".to_string()
                    }
                }
                _ => "已向蜂群发送消息。".to_string(),
            };
            Ok(ok_result(summary, data))
        }
        "wp_draft" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let content = req_text(args, "content")?;
            let data = ws.call("wp-ai", &[c.clone(), t.to_string(), content.to_string()])?;
            Ok(ok_result(
                format!(
                    "已为 {c}/{t} 写入带 AI 溯源头的 WP 草稿（{} 字节）。",
                    data["bytes"].as_u64().unwrap_or(0)
                ),
                data,
            ))
        }
        "handoff_config" => {
            let c = ws.resolve_contest(args)?;
            let bridge = req_text(args, "bridge")?;
            let platform = req_text(args, "platform")?;
            let auto = args
                .get("auto")
                .and_then(Value::as_bool)
                .ok_or("缺少必填参数：auto（布尔值）")?;
            let key = store::random_key();
            let event_rev = ws.contest_event_revision(&c)?;
            let data = ws.call(
                "handoff-config",
                &[
                    c.clone(),
                    bridge.to_string(),
                    platform.to_string(),
                    if auto { "true".into() } else { "false".into() },
                    key,
                    event_rev.to_string(),
                ],
            )?;
            Ok(ok_result(
                format!(
                    "已保存赛事 {c} 的交接设置（自动值守 {}）。",
                    if auto { "开启" } else { "关闭" }
                ),
                store::sanitize_json(&data),
            ))
        }
        "handoff_submit" => {
            let c = ws.resolve_contest(args)?;
            let t = req_text(args, "task")?;
            let token = opt_text(args, "token").unwrap_or_else(|| "-".into());
            let key = store::random_key();
            let rev = ws.task_revision(&c, t)?;
            let data = ws.call(
                "handoff-submit",
                &[c.clone(), t.to_string(), token, key, rev.to_string()],
            )?;
            Ok(ok_result(
                format!("已向平台提交 {c}/{t} 的 flag 并保存回执。"),
                store::sanitize_json(&data),
            ))
        }
        "batch_attach_dir" => {
            let c = ws.resolve_contest(args)?;
            let dir = req_text(args, "dir")?;
            let mut req = serde_json::Map::new();
            req.insert("dir".into(), json!(dir));
            if let Some(cat) = opt_text(args, "category") {
                req.insert("category".into(), json!(cat));
            }
            let data = ws.call(
                "batch-attach-dir",
                &[c.clone(), Value::Object(req).to_string()],
            )?;
            Ok(ok_result(
                format!(
                    "赛事 {c} 附件目录处理：入档 {}，重复 {}，进入收件箱 {}，跳过 {}，共 {} 个文件。",
                    data["attached"].as_array().map(Vec::len).unwrap_or(0),
                    data["duplicates"].as_array().map(Vec::len).unwrap_or(0),
                    data["inboxed"].as_array().map(Vec::len).unwrap_or(0),
                    data["skipped"].as_array().map(Vec::len).unwrap_or(0),
                    data["total"].as_u64().unwrap_or(0)
                ),
                store::sanitize_json(&data),
            ))
        }
        "suggest_actions" => suggest_actions_result(args),
        "btfly_start" => {
            let data = adapters::btfly_start(host.layout).map_err(|e| e.to_string())?;
            let summary = data["summary"]
                .as_str()
                .unwrap_or("BTFLy 已启动")
                .to_string();
            Ok(ok_result(summary, data))
        }
        "btfly_abort" => {
            let id = req_text(args, "task_id")?.to_string();
            let data = adapters::btfly_abort(host.layout, &id).map_err(|e| e.to_string())?;
            Ok(ok_result(
                format!("已请求中止 BTFLy 任务 {id}。"),
                store::sanitize_json(&data),
            ))
        }
        "swarm_start" => {
            let mode = opt_text(args, "mode").unwrap_or_else(|| "solve".into());
            let data = adapters::swarm_start(host.layout, &mode).map_err(|e| e.to_string())?;
            let summary = data["summary"]
                .as_str()
                .unwrap_or("已请求启动蜂群")
                .to_string();
            Ok(ok_result(summary, data))
        }
        "swarm_stop" => {
            let data = adapters::swarm_stop().map_err(|e| e.to_string())?;
            let stopped = data["stopped"].as_u64().unwrap_or(0);
            Ok(ok_result(
                if stopped == 0 {
                    "没有运行中的蜂群进程。".to_string()
                } else {
                    format!("已结束 {stopped} 个蜂群进程。")
                },
                data,
            ))
        }
        _ => Err(format!("未知工具或不允许的工具：{tool}").into()),
    }
}

// ---------------------------------------------------------------------------
// 自动化辅助：供 automation 模块复用时间统计
// ---------------------------------------------------------------------------

pub fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
