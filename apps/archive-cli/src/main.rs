#![forbid(unsafe_code)]
use ccb_archive::{Archive, Result, verify_contest, verify_export, verify_logs};
use serde_json::{Value, json};
use std::{env, path::Path, process::ExitCode};

const HELP: &str = r#"CTF-Astionax中枢 本地比赛档案 0.1.0
  backup <已关闭的工作区> <工作区外的新备份目录>
  verify-backup <备份目录> <备份清单SHA256>
  restore-backup <备份目录> <备份清单SHA256> <工作区外的新恢复目录>
  preview-media <工作区> <赛事ID> <题号>
  stage-media <工作区> <赛事ID> <题号> <空闲保存位置的父目录> <预览码>
  finish-media <上一步的stage> <task_sha256> <录像会话的共同父目录> <预览码>
  verify-media <含原片副本> <副本清单SHA256>
  audit-recording <本机录像会话完整目录>
  video-reference <本机录像会话目录> <开始微秒> <结束微秒>
  link-video <工作区> <赛事ID> <题号> <本机录像会话目录> <开始微秒> <结束微秒> <操作键> <当前修订号>
  video-index <工作区> <赛事ID> <题号> <修订号>
  preflight <工作区>
  identity <工作区>
  init <新建或空工作区>
  contest <工作区> <赛事ID> <赛事名>
  contest-create <工作区> <赛事名> <开始时间Unix毫秒>（自动生成赛事编号并记入开始时间）
  task <工作区> <赛事ID> <题号> <分类> <题名>
  list <工作区>
  snapshot <工作区>
  receive <工作区> <赛事ID> <材料类别> <原件文件>
  inbox <工作区> <赛事ID> <页码，从0开始>
  file-material <工作区> <赛事ID> <题号> <收件编号> <操作键> <当前修订>
  unfile <工作区> <赛事ID> <题号> <归档修订> <操作键> <当前修订>
  excerpt <工作区> <赛事ID> <目标题号> <来源JSON含task,revision,sha256,first,last> <操作键> <目标当前修订>
  withdraw-excerpt <工作区> <赛事ID> <目标题号> <摘录修订号> <操作键> <目标当前修订>
  search-logs <工作区> <赛事ID> <题号> <搜索JSON含text,head,revision，可选source,cursor>
  log-sequence <工作区> <赛事ID> <题号> <修订号> <JSONL顶层序号字段>
  log-page <工作区> <赛事ID> <题号> <修订号> <页码，从0开始>
  timeline <工作区> <赛事ID> <题号> <早于此修订，0 取最新 50 项>
  import <工作区> <赛事ID> <题号> <来源> <文件> <操作键> <当前修订号>
  review <工作区> <赛事ID> <题号> <pending|in-review|deferred|done> <说明文件> <操作键> <当前修订号>
  tool-report <工作区> <赛事ID> <题号> <swarm|btfly> <运行ID> <阶段ID> <confirmed|unresolved|in-progress|unknown> <自报文件> <操作键> <当前修订号>
  evidence <工作区> <赛事ID> <题号> <早于此修订，0 取最新 20 项>
  receipt-proof <工作区> <赛事ID> <题号> <阶段ID> <correct|already-solved|incorrect|unknown> <platform-export|platform-screenshot|other> <凭证Unix毫秒或-> <凭证文件> <操作键> <当前修订号>
  receipt <工作区> <赛事ID> <题号> <阶段ID> <correct|already-solved|incorrect|unknown> <凭证文件> <操作键> <当前修订号>
  usage <工作区> <赛事ID> <题号> <本题用量JSON或JSONL> <操作键> <当前修订号>
  equipment <工作区> <赛事ID> <设备ID> <screen|camera|venue|other> <名称> <负责人> <保管位置> <pending|checked|gap> <说明> <操作键> <赛事事件修订号>
  clock <工作区> <赛事ID> <start|end> <操作键> <赛事事件修订号>
  contest-plan <工作区> <赛事ID>
  contest-plan-set <工作区> <赛事ID> <计划JSON：timezone,owner,planned_start_ms,planned_end_ms,materials,devices,reminders,notes>
  observe-state <工作区> <赛事ID>
  observe-pause <工作区> <赛事ID>
  observe-resume <工作区> <赛事ID>
  recovery-summary <工作区>
  batch-tasks <工作区> <赛事ID> <题目数组JSON：[{task,category,title}]>
  batch-attach-dir <工作区> <赛事ID> <JSON：{dir, task可选, category可选}>
  blood-list <工作区> <赛事ID>
  blood-set <工作区> <赛事ID> <题号> <first|second|third> <血位Unix毫秒或-> <备注>
  blood-clear <工作区> <赛事ID> <题号>
  budget <工作区> <赛事ID> <币种> <预算金额或-停用> <操作键> <赛事事件修订号>
  statement <工作区> <赛事ID> <本地账期汇总JSON> <操作键> <当前赛事修订号>
  statement-csv <工作区> <赛事ID> <工作区外的 .csv 账期核对新文件>
  profile <工作区> <赛事ID> <本地接口档案JSON> <操作键> <当前赛事修订号>
  quota <工作区> <赛事ID> <配额窗口JSON> <操作键> <赛事事件修订号>
  wallet <工作区> <赛事ID> <钱包别名> <接口别名逗号分隔> <币种> <余额或windows> <剩余> <总量> <有效分钟> <操作键> <赛事事件修订号>
  余额、剩余、总量未知时填 - 。严禁填入密钥。
  usage-summary <工作区> <赛事ID>
  status <工作区> <赛事ID> <题号>
  report <工作区> <赛事ID> <工作区外的新HTML文件>
  verify <工作区> <赛事ID> <题号>
  rebuild <工作区>
  export <工作区> <赛事ID> <题号> <工作区外的新目录>
  wp-file <工作区> <赛事ID> <题号> <快照head> <工作区外的 .html 新文件>
  wp-ai <工作区> <赛事ID> <题号> <Markdown 正文，仅当尚无正式稿时写入 10-WP/WP正式版.md>
  model-csv <工作区> <赛事ID> <工作区外的 .csv 明细新文件>
  bill-file <工作区> <赛事ID> <工作区外的 .xlsx / .csv / .json 新文件>
  preview-review <工作区> <赛事ID> <题号> <选择JSON>
  export-review <工作区> <赛事ID> <题号> <选择JSON> <预览码> <工作区外的新目录>
  verify-review <复核材料目录> <独立清单SHA256>
  preview-logs <工作区> <赛事ID> <题号> <逗号分隔的修订号>
  export-logs <工作区> <赛事ID> <题号> <修订号> <预览码> <工作区外的新目录>
  verify-logs <日志复核目录> <日志清单SHA256>
  preview-contest <工作区> <赛事ID>
  export-contest <工作区> <赛事ID> <工作区外的新目录> <预览码>
  verify-contest <全场副本目录> <全场清单SHA256>
  verify-export <导出目录> <导出时返回的清单SHA256>
  handoff-config <工作区> <赛事ID> <工作区外的交接目录> <平台http(s)地址> <true|false 自动值守> <操作键> <赛事事件修订号> [高级选项JSON，如 {"auto_start_btfly":false,"timeout_minutes":0,"retry_max":2,"retry_backoff_seconds":60}]
  handoff-ready <工作区> <赛事ID|*>
  handoff-create <工作区> <赛事ID> <题号> <swarm-unresolved|manual> <操作键> <当前修订号>
  handoff-dispatch <工作区> <赛事ID> <题号> <操作键> <当前修订号>
  handoff-collect <工作区> <赛事ID> <题号> <操作键> <当前修订号>
  handoff-submit <工作区> <赛事ID> <题号> <平台令牌或-> <操作键> <当前修订号>
  handoff-cancel <工作区> <赛事ID> <题号> <原因> <操作键> <当前修订号>
  handoff-view <工作区> <赛事ID> <题号>
  handoff-tick <工作区> <赛事ID>
  handoff-token <工作区> <赛事ID> <平台令牌>
  handoff-forget <工作区> <赛事ID>

ID、题号、操作键采用 1–48 个小写英文字母、数字、短横线或下划线。
来源 attachment / swarm / btfly / note / artifact / screenshot / receipt / video / usage / report
只操作本机材料。export 为私人单题副本，未做敏感信息脱敏，不能直接对外提交。
handoff 系列把蜂群未解的题目做成提示词与交接包（交接目录 inbox），收取解题方回传（outbox）后向平台提交一次。
平台令牌只以当前 Windows 用户 DPAPI 密文保存在本机用户目录，不写入工作区或事件账。
"#;

fn execute(args: &[String]) -> Result<Value> {
    if args.len() < 2 {
        return Err(HELP.into());
    }
    let root = Path::new(&args[1]);
    let tail = &args[2..];
    match (args[0].as_str(), tail) {
        ("audit-recording", []) => Ok(ccb_capture::audit(root).map_err(|e| e.to_string())?),
        ("video-reference", [from, to]) => Ok(json!(
            ccb_capture::reference(root, from.parse()?, to.parse()?).map_err(|e| e.to_string())?
        )),
        ("link-video", [c, t, dir, from, to, k, n]) => {
            let index = ccb_capture::reference(Path::new(dir), from.parse()?, to.parse()?)
                .map_err(|e| e.to_string())?;
            let a = Archive::open(root)?;
            if let Some(expected) = env::var_os("CCB_EXPECT_WORKSPACE") {
                a.require_workspace(expected.to_str().ok_or("工作区编号无效")?)?;
            }
            Ok(json!(a.link_video(c, t, index, k, n.parse()?)?))
        }
        ("recording-index", _) => Err("请使用 link-video 选择录像会话".into()),
        ("init", []) => {
            let a = Archive::init(root)?;
            Ok(json!({"created":root,"workspace_id":a.workspace_id()}))
        }
        ("backup", [out]) => {
            let a = Archive::open(root)?;
            if let Some(expected) = env::var_os("CCB_EXPECT_WORKSPACE") {
                a.require_workspace(expected.to_str().ok_or("工作区编号无效")?)?;
            }
            a.backup(Path::new(out))
        }
        ("finish-media", [hash, parent, token]) => {
            ccb_archive::finish_media(root, hash, Path::new(parent), token)
        }
        ("verify-media", [hash]) => ccb_archive::verify_media(root, hash),
        ("verify-backup", [h]) => ccb_archive::verify_backup(root, h),
        ("restore-backup", [h, out]) => ccb_archive::restore_backup(root, h, Path::new(out)),
        ("verify-review", [h]) => Ok(json!({"verified_files":ccb_archive::verify_review(root,h)?})),
        ("verify-logs", [h]) => Ok(json!({"verified_files":verify_logs(root,h)?})),
        ("verify-contest", [h]) => Ok(json!({"verified_tasks":verify_contest(root,h)?})),
        ("verify-export", [h]) => Ok(json!({"verified_files":verify_export(root,h)?})),
        _ => {
            let a = Archive::open(root)?;
            if let Some(expected) = env::var_os("CCB_EXPECT_WORKSPACE") {
                a.require_workspace(expected.to_str().ok_or("工作区编号无效")?)?;
            }
            ccb_commands::dispatch(&a, &args[0], tail)
        }
    }
}
fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "help" | "--help" | "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match execute(&args) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", json!({"error":e.to_string()}));
            ExitCode::FAILURE
        }
    }
}
