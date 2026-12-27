//! Private whole-contest packages. A preview binds contents, not just the list of task IDs.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const ROOT_FILE: &str = "contest-package.json";
const SCOPE: &str = "private-local-contest-v1";
const LIFETIME: u64 = 300_000;
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Entry {
    revision: usize,
    head: String,
    draft: (String, u64),
    formal: Option<(String, u64)>,
    missing: Vec<Source>,
    material_bytes: u64,
    manual_review_files: usize,
}
impl Entry {
    fn of(b: &Bundle, dir: &Path) -> Result<Self> {
        let formal = dir.join(FORMAL);
        let missing = [
            Source::Attachment,
            Source::Screenshot,
            Source::Receipt,
            Source::Video,
        ]
        .into_iter()
        .filter(|src| {
            !b.records
                .iter()
                .any(|r| r.source == *src && !b.withdrawn(r.revision))
        })
        .collect();
        Ok(Self {
            revision: b.records.len(),
            head: b.head.clone(),
            draft: stream(&dir.join(DRAFT), None)?,
            formal: if formal.try_exists()? {
                Some(stream(&formal, None)?)
            } else {
                None
            },
            missing,
            material_bytes: b
                .records
                .iter()
                .try_fold(0u64, |acc, r| acc.checked_add(r.size))
                .ok_or("材料大小溢出")?,
            manual_review_files: b.records.len() + 1 + usize::from(formal.exists()),
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    scope: String,
    contest: Value,
    tasks: BTreeMap<String, Entry>,
    usage: Value,
    exclusions: String,
    sensitivity: String,
}
impl Plan {
    fn token(&self, time: u64) -> Result<String> {
        let bytes = serde_json::to_vec(&(time, self))?;
        Ok(format!("{time}.{}", digest(&bytes)))
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    snapshot: Plan,
    as_of_ms: u64,
    volume: u32,
    packages: BTreeMap<String, String>,
}
impl Archive {
    fn plan(&self, c: &str) -> Result<Plan> {
        require(valid_id(c), "无效赛事编号")?;
        let mut contest: Value = json(&self.base(c).join("contest.json"))?;
        contest["local_events"] = ledger::snapshot(&self.base(c))?;
        let mut tasks = BTreeMap::new();
        let mut usage = vec![];
        for p in self.all()? {
            if !p.starts_with(self.base(c)) {
                continue;
            }
            let b = verified_bundle(&p, true)?;
            tasks.insert(b.task.id.clone(), Entry::of(&b, &p)?);
            usage.push(Ok(b));
        }
        require(!tasks.is_empty(), "本场尚无题目")?;
        Ok(Plan{scope:SCOPE.into(),contest,tasks,usage:usage::summarize(c,usage)?,
            exclusions:"仅含已登记的单题材料、当前底稿和存在时的正式稿。排除收件箱原件、外部录像原片、未登记材料、历史底稿和内部操作记录。".into(),
            sensitivity:"未脱敏。所有原件、正式稿、回执、用量及文件名均需人工检查，仅供本机保管。".into()})
    }
    pub fn contest_preview(&self, c: &str) -> Result<Value> {
        let plan = self.plan(c)?;
        let time = now();
        Ok(json!({"preview":plan.token(time)?,"expires_ms":time+LIFETIME,"snapshot":plan}))
    }
    pub fn export_contest(&self, c: &str, out: &Path, preview: &str) -> Result<String> {
        let stamp = preview
            .split_once('.')
            .ok_or("预览无效")?
            .0
            .parse::<u64>()?;
        let time = now();
        require(
            time >= stamp && time - stamp <= LIFETIME,
            "预览过期，请重新核对",
        )?;
        let snapshot = self.plan(c)?;
        require(
            snapshot.token(stamp)? == preview,
            "范围或内容已改变，请重新预览",
        )?;
        let out = create_outside(&self.root, out)?;
        let temp = out.with_file_name(format!(".contest-{}-{}.partial", std::process::id(), time));
        fs::create_dir(&temp)?;
        let mut packages = BTreeMap::new();
        for t in snapshot.tasks.keys() {
            let sha = self.export(c, t, &temp.join(format!("t-{t}")))?;
            packages.insert(t.clone(), sha);
        }
        let root = temp.join(ROOT_FILE);
        store_json(
            &root,
            &Package {
                snapshot,
                as_of_ms: time,
                volume: 1,
                packages,
            },
        )?;
        let hash = stream(&root, None)?.0;
        verify_contest(&temp, &hash)?;
        require(!out.try_exists()?, "目标已存在")?;
        fs::rename(temp, out)?;
        Ok(hash)
    }
}

pub fn verify_contest(dir: &Path, expected: &str) -> Result<usize> {
    tree(dir)?;
    let root = dir.join(ROOT_FILE);
    require(stream(&root, None)?.0 == expected, "全场包清单摘要错误")?;
    let package: Package = json(&root)?;
    let plan = package.snapshot;
    let cid = plan.contest["id"].as_str().ok_or("缺少赛事编号")?;
    let count = fs::read_dir(dir)?
        .collect::<std::io::Result<Vec<_>>>()?
        .len();
    require(
        valid_id(cid)
            && plan.scope == SCOPE
            && package.volume == 1
            && !plan.tasks.is_empty()
            && plan.tasks.len() == package.packages.len()
            && count == plan.tasks.len() + 1,
        "全场包范围或目录异常",
    )?;
    let mut usage = vec![];
    let mut paths = vec![];
    for (id, entry) in &plan.tasks {
        require(valid_id(id), "包内题号错误")?;
        let path = dir.join(format!("t-{id}"));
        let hash = package.packages.get(id).ok_or("缺单题清单摘要")?;
        verify_export(&path, hash)?;
        let b: Bundle = json(&path.join("manifest.json"))?;
        require(
            b.task.id == *id
                && b.task.contest == cid
                && json!(b.task.workspace) == plan.contest["workspace"]
                && Entry::of(&b, &path)? == *entry,
            "快照与单题材料不一致",
        )?;
        paths.push(path);
        usage.push(b);
    }
    excerpts::verify_links(&paths, &usage)?;
    require(
        usage::summarize(cid, usage.into_iter().map(Ok))? == plan.usage,
        "用量汇总不一致",
    )?;
    Ok(plan.tasks.len())
}
