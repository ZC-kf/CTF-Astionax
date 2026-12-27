#![forbid(unsafe_code)]
pub mod adapters;
mod backup;
pub use backup::{restore_backup, verify_backup};
mod bills;
mod derivatives;
mod excerpts;
mod handoff;
pub mod health;
pub use ccb_domain::ExcerptSelection;
mod files;
pub use derivatives::verify_logs;
mod inbox;
mod index;
mod logs;
mod media;
pub use media::{finish_media, verify_media};
pub mod models;
enum Material {
    Incoming {
        path: PathBuf,
        name: String,
        hash: String,
        size: u64,
    },
    File(PathBuf),
    Inline(String, Vec<u8>),
}
mod ledger;
mod package;
mod preflight;
pub use package::verify_contest;
mod rest;
mod review;
pub use review::verify_review;
mod search;
mod sequence;
pub use search::Query as LogQuery;
pub mod auto_review;
pub mod billing;
pub mod collab;
pub mod diagnostics;
pub mod knowledge;
pub mod prepare;
pub mod sandbox;
pub mod solved;
mod statements;
pub mod storage;
mod summary;
mod usage;
pub mod websearch;
mod wp;
use ccb_domain::Annotation;
use ccb_domain::{FOLDERS, Record, SCHEMA, Source, Task, valid_id};
use files::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub task: Task,
    pub records: Vec<Record>,
    pub head: String,
}
pub struct Archive {
    search: std::sync::Mutex<search::Index>,
    root: PathBuf,
    _guard: fs::File,
    workspace: Option<String>,
}
/// 归档快照缓存代次：任何档案原子写（atomic）都会递增，用于进程内缓存失效。
static SNAPSHOT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn snapshot_generation() -> u64 {
    SNAPSHOT_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn bump_snapshot_generation() {
    SNAPSHOT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

const MARK2: &str = "CCB-LOCAL-ARCHIVE-2\n";
const MARK: &[u8] = b"CCB-LOCAL-ARCHIVE-1\n";
const DRAFT: &str = "10-WP/WP材料底稿.md";
const FORMAL: &str = "10-WP/WP正式版.md";
const EXPORT_NOTE: &str = "导出范围.txt";
const PENDING: &str = ".history/pending";

fn path_of(p: &Path, n: u64) -> PathBuf {
    p.join(".history/revisions").join(format!("{n:08}"))
}
fn title_ok(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 768 && !s.chars().any(char::is_control)
}
fn checkpoint(_name: &str) {
    #[cfg(test)]
    if std::env::var("CCB_TEST_CUT").as_deref() == Ok(_name)
        && std::thread::current().name() == Some("tests::cut_child")
    {
        std::process::exit(81);
    }
}

fn genesis(path: &Path) -> Result<(Task, String)> {
    let (task, hash) = sealed_json::<Task>(&path.join("task.json"))?;
    require(
        task.schema == SCHEMA
            && valid_id(&task.id)
            && valid_id(&task.contest)
            && title_ok(&task.title)
            && title_ok(&task.category),
        "题目元数据不合法或版本不兼容",
    )?;
    require(
        fs::read_to_string(path.join(".history/genesis"))? == hash,
        "题目初始摘要不匹配",
    )?;
    Ok((task, hash))
}
fn validate_record(item: &Bundle, r: &Record) -> Result<()> {
    logs::validate(item, r)?;
    inbox::validate(item, r)?;
    excerpts::validate(item, r)?;
    if let Some(Annotation::Video { index }) = &r.annotation {
        require(
            r.sha256 == digest(&serde_json::to_vec_pretty(index)?),
            "录像定位与索引原件不一致",
        )?;
    }
    require(
        r.contest == item.task.contest
            && r.task == item.task.id
            && r.schema == SCHEMA
            && r.revision == item.records.len() as u64 + 1
            && r.previous == item.head
            && valid_id(&r.key)
            && r.sha256.len() == 64
            && r.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            && title_ok(&r.filename)
            && r.annotation
                .as_ref()
                .is_none_or(|a| a.source() == r.source && a.valid() && r.size > 0)
            && !item.records.iter().any(|e| e.key == r.key),
        "操作归属、修订链或幂等键冲突",
    )
}
fn read_history(p: &Path, verify_bytes: bool) -> Result<Bundle> {
    let (task, head) = genesis(p)?;
    let mut item = Bundle {
        task,
        head,
        records: vec![],
    };
    for d in dirs(&p.join(".history/revisions"))? {
        let rev = item.records.len() as u64 + 1;
        require(d == path_of(p, rev), "档案修订不连续")?;
        let (r, h) = sealed_json::<Record>(&d.join("record.json"))?;
        validate_record(&item, &r)?;
        require(
            h == fs::read_to_string(d.join("seal"))?,
            "修订封存记录不匹配",
        )?;
        let f = p.join(r.path());
        if verify_bytes {
            check_file(&f, &r.sha256, r.size)?;
            usage::check_entry(&f, &r)?;
        } else {
            require(
                f.is_file() && fs::metadata(&f)?.len() == r.size,
                "档案文件丢失或大小改变",
            )?;
        }
        if d.join("ack").exists() {
            require(fs::read_to_string(d.join("ack"))? == h, "确认损坏")?;
        }
        item.records.push(r);
        item.head = h;
    }
    let confirmed = p.join(".history/confirmed");
    if confirmed.try_exists()? {
        for d in dirs(&confirmed)? {
            let r = pending_record(&d)?;
            require(
                d == confirmed.join(format!("{:08}", r.revision))
                    && r.revision
                        .checked_sub(1)
                        .and_then(|i| item.records.get(i as usize))
                        == Some(&r),
                "已确认操作与封存修订冲突，保留原件待核",
            )?;
        }
    }
    if p.join("manifest.json").try_exists()? {
        let old: Bundle = json(&p.join("manifest.json"))?;
        require(
            old.task == item.task && item.records.starts_with(&old.records),
            "已有清单与历史冲突，保留原件待核",
        )?;
        if old.records.len() == item.records.len() {
            require(old == item, "已有清单摘要冲突")?;
        }
    }
    Ok(item)
}

fn verified_bundle(p: &Path, full: bool) -> Result<Bundle> {
    require(
        !p.join(PENDING).try_exists()?,
        "存在待恢复操作，请先 rebuild",
    )?;
    let item = read_history(p, full)?;
    require(
        json::<Bundle>(&p.join("manifest.json"))? == item,
        "清单不一致",
    )?;
    for r in &item.records {
        require(path_of(p, r.revision).join("ack").is_file(), "缺少确认标记")?;
    }
    Ok(item)
}

fn safe_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\\' | '[' | ']' | '!' | '\x60' | '*' | '_' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}
fn draft(item: &Bundle) -> String {
    let t = &item.task;
    let mut s = format!(
        "# {}　材料底稿\n\n赛事 {}　题号 {}　分类 {}　修订 {}\n\n此稿由档案清单生成。队员在独立的 WP正式版.md 中书写，工具记录与导入的回执文件均待人工核对。\n\n## 已保存材料\n\n",
        safe_text(&t.title),
        t.contest,
        t.id,
        safe_text(&t.category),
        item.records.len()
    );
    if item.records.is_empty() {
        s.push_str("尚无已入档材料。\n");
    }
    for r in &item.records {
        if let Some(a) = item.evidence_label(r) {
            s.push_str(&format!("\n**{}**\n\n", safe_text(&a)));
        }
        s.push_str(&format!(
            "- r{}　{}　{}　{} 字节　入档时间 {}（Unix 毫秒）\n  \n  相对题目目录路径 \x60{}\x60\n",
            r.revision,
            r.source.folder(),
            safe_text(&r.filename),
            r.size,
            r.saved_ms,
            r.path()
        ));
    }
    s.push_str("\n## 仍需队员核对\n\n");
    for src in [
        Source::Attachment,
        Source::Screenshot,
        Source::Receipt,
        Source::Video,
    ] {
        if !item
            .records
            .iter()
            .any(|r| r.source == src && !item.withdrawn(r.revision))
        {
            s.push_str(&format!(
                "- {} 未登记，按实际情况补充或说明。\n",
                src.folder()
            ));
        }
    }
    s.push_str("- 核实原始日志覆盖范围、回执来源与正式稿内容。\n");
    s
}
fn refresh(p: &Path, b: &Bundle) -> Result<()> {
    if !p.join("manifest.json").exists() || json::<Bundle>(&p.join("manifest.json"))? != *b {
        store_json(&p.join("manifest.json"), b)?;
    }
    let draft_path = p.join(DRAFT);
    let bytes = draft(b);
    if !draft_path.exists() || fs::read(&draft_path)? != bytes.as_bytes() {
        if draft_path.exists() {
            let history = p.join("10-WP/底稿历史");
            fs::create_dir_all(&history)?;
            let (h, n) = stream(&draft_path, None)?;
            let target = history.join(format!("{h}.md"));
            if target.exists() {
                check_file(&target, &h, n)?;
            } else {
                copy_checked(&draft_path, &target)?;
            }
        }
        atomic(&draft_path, bytes.as_bytes())?;
    }
    Ok(())
}

fn pending_record(dir: &Path) -> Result<Record> {
    let path = dir.join("intent.json");
    let (record, hash) = sealed_json(&path)?;
    require(
        hash == fs::read_to_string(dir.join("intent.sha256"))?,
        "待处理意图损坏",
    )?;
    Ok(record)
}
fn resume(p: &Path, b: &mut Bundle) -> Result<()> {
    let dir = p.join(PENDING);
    if !dir.try_exists()? {
        return Ok(());
    }
    let r = pending_record(&dir)?;
    if b.records.last() == Some(&r) {
        return Ok(());
    }
    validate_record(b, &r)?;
    let final_path = p.join(r.path());
    if !final_path.try_exists()? {
        let staged = dir.join("body");
        check_file(&staged, &r.sha256, r.size)?;
        fs::create_dir_all(final_path.parent().ok_or("无效目标")?)?;
        fs::rename(&staged, &final_path)?;
    }
    checkpoint("installed");
    check_file(&final_path, &r.sha256, r.size)?;
    let d = dir.join("revision");
    fs::create_dir_all(&d)?;
    let record = serde_json::to_vec_pretty(&r)?;
    let head = digest(&record);
    atomic(&d.join("record.json"), &record)?;
    atomic(&d.join("seal"), head.as_bytes())?;
    let target = path_of(p, r.revision);
    require(!target.try_exists()?, "修订目录冲突")?;
    fs::rename(d, target)?;
    checkpoint("sealed");
    b.records.push(r);
    b.head = head;
    Ok(())
}
fn ack(p: &Path, b: &Bundle) -> Result<()> {
    let dir = p.join(PENDING);
    if dir.try_exists()? {
        let r = pending_record(&dir)?;
        require(b.records.last() == Some(&r), "确认记录冲突")?;
        let end = path_of(p, r.revision).join("ack");
        if !end.exists() {
            atomic(&end, b.head.as_bytes())?;
        }
        require(fs::read_to_string(&end)? == b.head, "确认摘要不一致")?;
        checkpoint("acked");
        let private = p.join(".history/confirmed");
        fs::create_dir_all(&private)?;
        fs::rename(&dir, private.join(format!("{:08}", r.revision)))?;
    }
    Ok(())
}

impl Archive {
    pub fn init(root: &Path) -> Result<Self> {
        // A separate, empty root is mandatory. Never initialize an existing software tree.
        if !root.try_exists()? {
            fs::create_dir_all(root)?;
        }
        let root = work_path(root)?;
        require(
            fs::read_dir(&root)?.next().is_none(),
            "工作区需为空，现有目录保持不变",
        )?;
        write_new(&root.join(".lock"), b"")?;
        fs::create_dir(root.join("database"))?;
        fs::create_dir(root.join("contests"))?;
        fs::create_dir(root.join("staging"))?;
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)?;
        let id = format!("{:032x}", u128::from_le_bytes(bytes));
        write_new(&root.join(".ccb"), format!("{MARK2}{id}\n").as_bytes())?;
        let a = Self::open(&root)?;
        a.rebuild()?;
        Ok(a)
    }
    pub fn open(root: &Path) -> Result<Self> {
        let root = work_path(root)?;
        local(&root.join(".ccb"))?;
        let mark = fs::read_to_string(root.join(".ccb"))?;
        let workspace = if mark.as_bytes() == MARK {
            None
        } else {
            let id = mark
                .strip_prefix(MARK2)
                .and_then(|s| s.strip_suffix('\n'))
                .ok_or("工作区版本未知")?;
            require(
                id.len() == 32 && id.bytes().all(|v| v.is_ascii_hexdigit()),
                "工作区标识无效",
            )?;
            Some(id.to_owned())
        };
        local(&root.join(".lock"))?;
        let guard = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(root.join(".lock"))?;
        guard
            .try_lock()
            .map_err(|e| format!("工作区正被使用或不支持互斥锁: {e}"))?;
        tree(&root)?;
        let a = Self {
            search: Default::default(),
            root,
            _guard: guard,
            workspace,
        };
        for item in fs::read_dir(a.root.join("staging"))? {
            eprintln!(
                "未登记的暂存资料，不计为成功，保留待核：{}",
                item?.path().display()
            );
        }
        Ok(a)
    }
    pub fn check_root(&self) -> Result<()> {
        tree(&self.root)?;
        let id = self.workspace_id().ok_or("旧版工作区无稳定编号")?;
        require(
            fs::read_to_string(self.root.join(".ccb"))? == format!("{MARK2}{id}\n"),
            "工作区已移动或身份已改变",
        )
    }
    pub fn workspace_id(&self) -> Option<&str> {
        self.workspace.as_deref()
    }
    pub fn require_workspace(&self, expected: &str) -> Result<()> {
        require(
            self.workspace_id() == Some(expected),
            "工作区身份不匹配，请重新选择档案",
        )
    }
    fn base(&self, id: &str) -> PathBuf {
        self.root.join("contests").join(format!("c-{id}"))
    }
    fn all(&self) -> Result<Vec<PathBuf>> {
        self.paths(None)
    }
    fn paths(&self, selected: Option<(&str, &str)>) -> Result<Vec<PathBuf>> {
        self.paths_in(None, selected)
    }
    fn contest_paths(&self, contest: &str) -> Result<Vec<PathBuf>> {
        require(valid_id(contest), "赛事编号无效")?;
        self.paths_in(Some(contest), None)
    }
    fn paths_in(
        &self,
        scope: Option<&str>,
        selected: Option<(&str, &str)>,
    ) -> Result<Vec<PathBuf>> {
        let mut v = vec![];
        let mut seen = BTreeSet::new();
        for c in dirs(&self.root.join("contests"))? {
            if scope.is_some_and(|id| c != self.base(id)) {
                continue;
            }
            let meta: serde_json::Value = json(&c.join("contest.json"))?;
            let id = meta["id"].as_str().ok_or("缺赛事编号")?;
            require(
                valid_id(id)
                    && c == self.base(id)
                    && meta["schema"] == SCHEMA
                    && meta["workspace"] == serde_json::json!(self.workspace),
                "赛事身份冲突或版本错误",
            )?;
            for cat in dirs(&c.join("tasks"))? {
                for p in dirs(&cat)? {
                    let (t, _) = genesis(&p)?;
                    let include = selected.is_none_or(|(c, task)| t.contest == c && t.id == task);
                    require(
                        id == t.contest
                            && t.workspace == self.workspace
                            && c.join(t.rel()) == p
                            && seen.insert((t.contest, t.id)),
                        "工作区身份、题目路径错误或编号重复",
                    )?;
                    if include {
                        v.push(p);
                    }
                }
            }
        }
        Ok(v)
    }
    fn find(&self, id: &str, task: &str) -> Result<PathBuf> {
        self.paths(Some((id, task)))?
            .pop()
            .ok_or_else(|| "未找到题号".into())
    }
    fn new_stage(&self) -> Result<PathBuf> {
        let p = self
            .root
            .join("staging")
            .join(format!("{}-{}", now(), std::process::id()));
        fs::create_dir(&p)?;
        Ok(p)
    }
    pub fn contest(&self, id: &str, name: &str) -> Result<()> {
        require(
            valid_id(id) && title_ok(name),
            "请使用小写英文、数字、短横线、下划线组成的编号和有效名称",
        )?;
        let dst = self.base(id);
        require(!dst.try_exists()?, "赛事已存在")?;
        let s = self.new_stage()?;
        fs::create_dir(s.join("tasks"))?;
        store_json(
            &s.join("contest.json"),
            &serde_json::json!({"workspace":self.workspace,"id":id,"name":name,"schema":SCHEMA,"created_ms":now()}),
        )?;
        fs::rename(s, dst)?;
        Ok(())
    }
    fn next_contest_id(&self) -> Result<String> {
        let now_ms = now();
        let stamp = chrono::DateTime::from_timestamp_millis(now_ms as i64)
            .ok_or("无法生成赛事编号")?
            .format("%Y%m%d-%H%M%S")
            .to_string();
        let base = format!("c-{stamp}");
        for n in 0..1000 {
            let candidate = if n == 0 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            if !self.base(&candidate).try_exists()? {
                return Ok(candidate);
            }
        }
        Err("无法生成唯一赛事编号".into())
    }
    /// 新建赛事：编号由中控台生成并保证唯一；开始时间直接写入比赛计时起点。
    /// 当前进行中的赛事编号（从赛事事件账本推导 started_ms/ended_ms，不依赖 contest.json 原始字段）。
    pub fn active_contest_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(rows) = std::fs::read_dir(self.root.join("contests")) else {
            return out;
        };
        for entry in rows.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let Ok(meta) = ledger::summary(&p) else {
                continue;
            };
            let started = meta.get("started_ms").and_then(|v| v.as_u64()).is_some();
            let ended = meta.get("ended_ms").is_some_and(|v| !v.is_null());
            if started
                && !ended
                && let Some(id) = meta.get("id").and_then(|v| v.as_str())
            {
                out.push(id.to_string());
            }
        }
        out.sort();
        out
    }

    pub fn contest_create(&self, name: &str, start_ms: u64) -> Result<String> {
        let name = name.trim();
        require(title_ok(name), "请填写有效的赛事名称")?;
        require(
            (946_684_800_000..=4_102_444_800_000).contains(&start_ms),
            "开始时间无效",
        )?;
        let id = self.next_contest_id()?;
        self.contest(&id, name)?;
        if let Err(err) = self.start_at(&id, start_ms, "start", 0) {
            let _ = fs::remove_dir_all(self.base(&id));
            return Err(err);
        }
        Ok(id)
    }
    pub fn task(&self, contest: &str, id: &str, category: &str, title: &str) -> Result<PathBuf> {
        require(
            valid_id(contest) && valid_id(id) && title_ok(title) && title_ok(category),
            "题目资料不合法",
        )?;
        let paths = self.all()?;
        require(
            self.base(contest).join("contest.json").is_file(),
            "请先登记赛事",
        )?;
        for path in paths {
            let (prior, _) = genesis(&path)?;
            require(prior.contest != contest || prior.id != id, "题号已存在")?;
        }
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
        self.sync(false)?;
        Ok(dst)
    }
    // M1: replace the entire derived projection, retaining the previous one until verification.
    fn sync(&self, full: bool) -> Result<usize> {
        self.sync_reporting(full, |_, _, _| {})
    }
    pub fn rebuild_reporting(
        &self,
        progress: impl FnMut(&'static str, usize, usize),
    ) -> Result<usize> {
        self.sync_reporting(true, progress)
    }
    fn sync_reporting(
        &self,
        full: bool,
        mut progress: impl FnMut(&'static str, usize, usize),
    ) -> Result<usize> {
        progress("scan", 0, 0);
        let paths = self.all()?;
        let total = paths.len();
        progress("verify", 0, total);
        let mut items = Vec::new();
        for p in &paths {
            let mut b = read_history(p, full || p.join(PENDING).exists())?;
            resume(p, &mut b)?;
            refresh(p, &b)?;
            items.push(b);
            progress("verify", items.len(), total);
        }
        if full {
            progress("links", total, total);
            excerpts::verify_links(&paths, &items)?;
            self.verify_inboxes(&items)?;
        }
        progress("index", total, total);
        index::build(&self.root, &items)?;
        checkpoint("indexed");
        progress("confirm", 0, total);
        for (n, (p, b)) in paths.iter().zip(items.iter()).enumerate() {
            ack(p, b)?;
            // Repair only after all payloads were hashed and the index was committed.
            if full {
                for (i, r) in b.records.iter().enumerate() {
                    let end = path_of(p, r.revision).join("ack");
                    if !end.try_exists()? {
                        let hash = b.records.get(i + 1).map_or(&b.head, |next| &next.previous);
                        atomic(&end, hash.as_bytes())?;
                    }
                }
            }
            progress("confirm", n + 1, total);
        }
        progress("ready", total, total);
        Ok(items.len())
    }
    pub fn rebuild(&self) -> Result<usize> {
        self.sync(true)
    }
    pub fn list(&self) -> Result<serde_json::Value> {
        self.inspect_tasks(|_| Ok(()))
    }
    fn inspect_tasks(
        &self,
        mut inspect: impl FnMut(&Bundle) -> Result<()>,
    ) -> Result<serde_json::Value> {
        // Read-only listing. Do not replace the index, regenerate drafts or confirm pending writes.
        let rows =
            index::list(&self.root).map_err(|e| format!("无法读取索引，请核查后 rebuild: {e}"))?;
        let mut expected = vec![];
        for p in self.all()? {
            let b = verified_bundle(&p, false)?;
            inspect(&b)?;
            let t = &b.task;
            expected.push(serde_json::json!({
                "contest":t.contest,"id":t.id,"title":t.title,"category":t.category,
                "path":format!("contests/c-{}/{}",t.contest,t.rel()),
                "revision":b.records.len(),"head":b.head
            }));
        }
        expected.sort_by(|a, b| {
            (a["contest"].as_str(), a["id"].as_str())
                .cmp(&(b["contest"].as_str(), b["id"].as_str()))
        });
        require(
            rows == serde_json::Value::Array(expected),
            "索引与档案不一致，请核查后 rebuild",
        )?;
        Ok(rows)
    }
    pub fn verify(&self, c: &str, t: &str) -> Result<Bundle> {
        let p = self.find(c, t)?;
        verified_bundle(&p, true)
    }

    pub fn import(
        &self,
        c: &str,
        t: &str,
        source: Source,
        input: &Path,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        self.store(
            self.prepare_commit(c, t)?,
            (source, None),
            Material::File(input.to_owned()),
            key,
            expected,
        )
    }
    pub fn link_video(
        &self,
        c: &str,
        t: &str,
        index: ccb_domain::VideoReference,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        require(index.valid(), "录像索引或时间区间无效")?;
        let bytes = serde_json::to_vec_pretty(&index)?;
        self.store(
            self.prepare_commit(c, t)?,
            (Source::Video, Some(Annotation::Video { index })),
            Material::Inline("录像定位.json".into(), bytes),
            key,
            expected,
        )
    }
    pub fn video_index(&self, c: &str, t: &str, rev: u64) -> Result<ccb_domain::VideoReference> {
        let b = self.verify(c, t)?;
        match b
            .records
            .into_iter()
            .find(|r| r.revision == rev)
            .and_then(|r| r.annotation)
        {
            Some(Annotation::Video { index }) => Ok(index),
            _ => Err("该修订没有结构化录像定位".into()),
        }
    }
    pub fn annotate(
        &self,
        c: &str,
        t: &str,
        note: Annotation,
        input: &Path,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        require(note.valid(), "无效的记录来源、运行编号、阶段或凭证时间")?;
        require(
            !matches!(
                note,
                Annotation::Filing { .. }
                    | Annotation::Unfile { .. }
                    | Annotation::Excerpt { .. }
                    | Annotation::Withdrawal { .. }
                    | Annotation::Log { .. }
                    | Annotation::Video { .. }
                    | Annotation::Handoff { .. }
                    | Annotation::HandoffDispatch { .. }
                    | Annotation::BtflyResult { .. }
                    | Annotation::HandoffCancel { .. }
            ),
            "结构化引用须使用专用命令",
        )?;
        self.store(
            self.prepare_commit(c, t)?,
            (note.source(), Some(note)),
            Material::File(input.to_owned()),
            key,
            expected,
        )
    }
    fn prepare_commit(&self, c: &str, t: &str) -> Result<(PathBuf, Bundle)> {
        let p = self.find(c, t)?;
        if p.join(PENDING).try_exists()? {
            self.rebuild()?;
        }
        let b = verified_bundle(&p, true)?;
        require(b.task.contest == c && b.task.id == t, "题目身份已改变")?;
        Ok((p, b))
    }
    fn store(
        &self,
        (p, mut b): (PathBuf, Bundle),
        kind: (Source, Option<Annotation>),
        input: Material,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        let (source, annotation) = kind;
        require(valid_id(key), "无效操作键")?;
        let (c, t) = (b.task.contest.as_str(), b.task.id.as_str());
        let (filename, sha256, size, input) = match input {
            Material::Incoming {
                path,
                name,
                hash,
                size,
            } => (name, hash, size, Material::File(path)),
            Material::File(input) => {
                local(&input)?;
                let filename = input
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("来源文件名无效")?
                    .to_string();
                require(
                    title_ok(&filename) && !filename.contains(':'),
                    "文件名不合法",
                )?;
                let input = work_path(&input)?;
                require(!input.starts_with(&self.root), "禁止循环导入工作区自身")?;
                let (sha256, size) = stream(&input, None)?;

                (filename, sha256, size, Material::File(input))
            }
            Material::Inline(name, bytes) => (
                name.clone(),
                digest(&bytes),
                bytes.len() as u64,
                Material::Inline(name, bytes),
            ),
        };
        require(
            annotation.is_none() || size > 0,
            "必须提供非空的复核说明或回执凭证",
        )?;
        if let Some(r) = b.records.iter().find(|x| x.key == key) {
            require(
                r.annotation == annotation
                    && r.matches(source, &filename, &sha256)
                    && expected == r.revision - 1,
                "CONFLICT 同键不同请求",
            )?;
            return Ok(r.clone());
        }
        require(
            expected == b.records.len() as u64,
            "STALE 修订已过期，请重新读取",
        )?;
        let record = Record {
            schema: SCHEMA,
            contest: c.into(),
            task: t.into(),
            revision: expected + 1,
            previous: b.head.clone(),
            source,
            key: key.into(),
            filename,
            sha256,
            size,
            saved_ms: now(),
            annotation,
        };
        // Keep the next manifest readable. Reserve room for JSON indentation and delimiters.
        let intent = serde_json::to_vec_pretty(&record)?;
        let previous_len = serde_json::to_vec_pretty(&b)?.len();
        require(
            (previous_len + intent.len() * 2 + 128) as u64 <= MAX_METADATA,
            "本题清单接近容量上限，未开始写入",
        )?;
        let stage = self.new_stage()?;
        write_new(&stage.join("intent.json"), &intent)?;
        write_new(&stage.join("intent.sha256"), digest(&intent).as_bytes())?;
        let (copied, n) = match input {
            Material::Incoming { .. } => return Err("内部原件未核验".into()),
            Material::File(path) => stream(&path, Some(&stage.join("body")))?,
            Material::Inline(_, bytes) => {
                write_new(&stage.join("body"), &bytes)?;
                stream(&stage.join("body"), None)?
            }
        };
        require(
            copied == record.sha256 && n == size,
            "文件在复制期间变化，暂存隔离",
        )?;
        usage::check_entry(&stage.join("body"), &record)?;
        fs::rename(stage, p.join(PENDING))?;
        checkpoint("staged");
        resume(&p, &mut b)?;
        refresh(&p, &b)?;
        index::append(&self.root, &b)?;
        checkpoint("indexed");
        ack(&p, &b)?;
        Ok(record)
    }
    pub fn export(&self, c: &str, t: &str, target: &Path) -> Result<String> {
        let p = self.find(c, t)?;
        let b = self.verify(c, t)?;
        let out = create_outside(&self.root, target)?;
        let tmp = out.with_file_name(format!(".export-{}-{}.partial", std::process::id(), now()));
        fs::create_dir(&tmp)?;
        let mut files = vec![
            "task.json".to_string(),
            "manifest.json".into(),
            DRAFT.into(),
        ];
        if p.join(FORMAL).try_exists()? {
            files.push(FORMAL.into());
        }
        for r in &b.records {
            files.push(r.path());
        }
        let mut rows = std::collections::BTreeMap::new();
        for f in files {
            let dest = tmp.join(&f);
            copy_checked(&p.join(&f), &dest)?;
            rows.insert(f, stream(&dest, None)?);
        }
        let note = format!(
            "本机私人副本 · {} / {} · 修订 {}\r\n清单链末端 {}\r\n\r\n仅包含该题已登记的 {} 项文件、题目和清单、材料底稿以及存在时的 WP 正式稿。\r\n材料按分类与修订保存为 .bin，原文件名见 manifest.json。\r\n不追踪录像索引指向的外部原片，不包含其他题目、内部操作记录、底稿历史或未登记资料。\r\n含已撤销的历史记录。跨题摘录只附摘录副本与出处，核对全文需另查来源题。未进行整体脱敏，可能含个人资料或凭据。仅供本人复核。核验命令为 verify-export，加副本目录和另存的清单摘要。\r\n",
            b.task.contest,
            b.task.id,
            b.records.len(),
            b.head,
            b.records.len()
        );
        write_new(&tmp.join(EXPORT_NOTE), note.as_bytes())?;
        rows.insert(
            EXPORT_NOTE.to_string(),
            stream(&tmp.join(EXPORT_NOTE), None)?,
        );
        store_json(&tmp.join("checksums.json"), &rows)?;
        let checksum = stream(&tmp.join("checksums.json"), None)?.0;
        verify_export(&tmp, &checksum)?;
        require(!out.try_exists()?, "目标冲突")?;
        fs::rename(tmp, out)?;
        Ok(checksum)
    }
}

pub fn verify_export(dir: &Path, expected: &str) -> Result<usize> {
    tree(dir)?;
    let path = dir.join("checksums.json");
    require(stream(&path, None)?.0 == expected, "导出清单摘要不一致")?;
    let map: std::collections::BTreeMap<String, (String, u64)> = json(&path)?;
    let b: Bundle = json(&dir.join("manifest.json"))?;
    require(
        json::<Task>(&dir.join("task.json"))? == b.task && b.task.schema == SCHEMA,
        "题目不匹配",
    )?;
    let mut allowed =
        BTreeSet::from(["task.json".to_owned(), "manifest.json".into(), DRAFT.into()]);
    // Older local packages predate the scope note.
    if dir.join(EXPORT_NOTE).exists() {
        allowed.insert(EXPORT_NOTE.into());
    }
    if dir.join(FORMAL).exists() {
        allowed.insert(FORMAL.into());
    }
    let mut check = Bundle {
        task: b.task.clone(),
        head: stream(&dir.join("task.json"), None)?.0,
        records: vec![],
    };
    for r in &b.records {
        validate_record(&check, r)?;
        require(
            map.get(&r.path()) == Some(&(r.sha256.clone(), r.size)),
            "材料摘要与题目档案不一致",
        )?;
        usage::check_entry(&dir.join(r.path()), r)?;
        allowed.insert(r.path());
        check.head = digest(&serde_json::to_vec_pretty(r)?);
        check.records.push(r.clone());
    }
    require(
        check == b && allowed.len() == map.len(),
        "导出历史或清单异常",
    )?;
    for f in &allowed {
        let (h, n) = map.get(f).ok_or("未登记文件")?;
        check_file(&dir.join(f), h, *n)?;
    }
    fn count_files(p: &Path) -> Result<usize> {
        let mut n = 0;
        for f in fs::read_dir(p)? {
            let entry = f?;
            let path = entry.path();
            local(&path)?;
            n += if entry.file_type()?.is_dir() {
                count_files(&path)?
            } else {
                1
            };
        }
        Ok(n)
    }
    require(count_files(dir)? == map.len() + 1, "导出目录存在清单外文件")?;
    Ok(map.len())
}
#[cfg(test)]
mod tests;
