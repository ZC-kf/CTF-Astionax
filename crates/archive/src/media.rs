//! A private task copy plus the original, uncut segments for its structured references.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const TASK: &str = "单题";
const MEDIA: &str = "录像原片";
const MANIFEST: &str = "media-package.json";
const WINDOW: u64 = 300_000;
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Scope {
    contest: String,
    task: String,
    head: String,
    revision: usize,
    draft: String,
    formal: Option<String>,
    references: usize,
    unlinked: usize,
    bytes: u64,
    files: BTreeMap<String, (String, u64)>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    task_sha256: String,
    saved_ms: u64,
    scope: Scope,
    note: String,
}
impl Scope {
    fn new(b: &Bundle, dir: &Path) -> Result<Self> {
        let mut files = BTreeMap::new();
        let (mut references, mut unlinked) = (0, 0);
        for r in &b.records {
            if let Some(Annotation::Video { index }) = &r.annotation {
                require(index.valid(), "无效的录像索引")?;
                references += 1;
                for part in &index.parts {
                    let path = format!("{}/{}", index.session, part.file);
                    let facts = (part.sha256.clone(), part.size);
                    if let Some(prev) = files.insert(path, facts.clone()) {
                        require(prev == facts, "相同录像位置登记了不同原片，需先复核")?;
                    }
                }
            } else if r.source == Source::Video {
                unlinked += 1;
            }
        }
        require(
            !files.is_empty(),
            "尚未关联录像区间。手工导入的文件不会被解析为外部路径。",
        )?;
        let bytes = files
            .values()
            .try_fold(0u64, |sum, (_, n)| sum.checked_add(*n))
            .ok_or("片段总大小异常")?;
        let formal = dir.join(FORMAL);
        Ok(Self {
            contest: b.task.contest.clone(),
            task: b.task.id.clone(),
            head: b.head.clone(),
            revision: b.records.len(),
            draft: stream(&dir.join(DRAFT), None)?.0,
            formal: if formal.try_exists()? {
                Some(stream(&formal, None)?.0)
            } else {
                None
            },
            references,
            unlinked,
            bytes,
            files,
        })
    }
    fn token(&self, time: u64) -> Result<String> {
        Ok(format!(
            "{time}.{}",
            digest(&serde_json::to_vec(&("video-v1", time, self))?)
        ))
    }
    fn confirm(&self, token: &str) -> Result<()> {
        let (time, _) = token.split_once('.').ok_or("缺少原片范围预览")?;
        let time = time.parse::<u64>()?;
        require(
            now().checked_sub(time).is_some_and(|v| v < WINDOW) && self.token(time)? == token,
            "预览已过期或本题已更新，请重新预览",
        )
    }
}
impl Archive {
    fn media_scope(&self, c: &str, t: &str) -> Result<Scope> {
        Scope::new(&self.verify(c, t)?, &self.find(c, t)?)
    }
    pub fn preview_media(&self, c: &str, t: &str) -> Result<Value> {
        let plan = self.media_scope(c, t)?;
        let time = now();
        Ok(
            json!({"preview":plan.token(time)?,"expires_ms":time+WINDOW,"revision":plan.revision,
            "references":plan.references,"unlinked":plan.unlinked,"bytes":plan.bytes,
            "files":plan.files.iter().map(|(p,(_,n))|json!({"file":p,"size":n})).collect::<Vec<_>>() }),
        )
    }
    // The host takes only a normal local task snapshot. Raw video I/O is outside the writer.
    pub fn stage_media(&self, c: &str, t: &str, parent: &Path, token: &str) -> Result<Value> {
        let snapshot = self.media_scope(c, t)?;
        snapshot.confirm(token)?;
        let parent = on_disk(parent)?;
        check_space(&parent, snapshot.bytes)?;
        let mut random = [0; 8];
        getrandom::fill(&mut random)?;
        let stage = create_outside(
            &self.root,
            &parent.join(format!(
                ".ccb-video-{}-{:016x}.partial",
                now(),
                u64::from_le_bytes(random)
            )),
        )?;
        fs::create_dir(&stage)?;
        let copy = stage.join(TASK);
        let hash = self.export(c, t, &copy)?;
        Scope::new(&json(&copy.join("manifest.json"))?, &copy)?.confirm(token)?;
        Ok(json!({"stage":stage,"task_sha256":hash}))
    }
}
fn on_disk(input: &Path) -> Result<PathBuf> {
    let dir = work_path(input)?;
    require(
        dir.is_dir()
            && matches!(dir.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_))),
        "请选择本机磁盘目录",
    )?;
    Ok(dir)
}
fn task_scope(stage: &Path, hash: &str) -> Result<Scope> {
    let copy = stage.join(TASK);
    verify_export(&copy, hash)?;
    Scope::new(&json(&copy.join("manifest.json"))?, &copy)
}
fn exact(dir: &Path, expected: &BTreeSet<String>) -> Result<()> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        local(&entry.path())?;
        found.insert(
            entry
                .file_name()
                .into_string()
                .map_err(|_| "文件名编码无效")?,
        );
    }
    require(found == *expected, "录像副本存在遗漏或清单外内容")
}
fn check_space(dir: &Path, bytes: u64) -> Result<()> {
    let available = ccb_win_platform::available_bytes(dir)?;
    require(
        available >= bytes.saturating_add(512 * 1024 * 1024),
        "副本空间不足，请为封段保留至少 512 MiB",
    )
}
pub fn verify_media(dir: &Path, expected: &str) -> Result<Value> {
    require(
        !dir.extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("partial")),
        "临时目录未完成发布，不能标记为成功",
    )?;
    verify_contents(dir, expected)
}
fn verify_contents(dir: &Path, expected: &str) -> Result<Value> {
    let dir = on_disk(dir)?;
    exact(
        &dir,
        &BTreeSet::from([TASK.into(), MEDIA.into(), MANIFEST.into()]),
    )?;
    let (m, hash) = sealed_json::<Manifest>(&dir.join(MANIFEST))?;
    require(hash == expected && m.format == 1, "含原片副本清单不符")?;
    let scope = task_scope(&dir, &m.task_sha256)?;
    require(scope == m.scope, "录像范围与题目索引不一致")?;
    let base = dir.join(MEDIA);
    let mut sessions = BTreeMap::<String, BTreeSet<String>>::new();
    for file in scope.files.keys() {
        let (session, name) = file.split_once('/').ok_or("录像定位无效")?;
        sessions
            .entry(session.into())
            .or_default()
            .insert(name.into());
    }
    exact(&base, &sessions.keys().cloned().collect())?;
    for (name, set) in sessions {
        exact(&base.join(name), &set)?
    }
    for (file, (sha, size)) in &scope.files {
        check_file(&base.join(file), sha, *size)?
    }
    Ok(
        json!({"verified_segments":scope.files.len(),"references":scope.references,"bytes":scope.bytes,"unlinked":scope.unlinked}),
    )
}
pub fn finish_media(stage: &Path, task_sha: &str, source: &Path, token: &str) -> Result<Value> {
    let stage = on_disk(stage)?;
    let source = on_disk(source)?;
    let id = stage
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_prefix(".ccb-video-"))
        .and_then(|s| s.strip_suffix(".partial"))
        .ok_or("需要本次创建的临时副本")?;
    let (stamp, nonce) = id.split_once('-').ok_or("临时副本名称错误")?;
    require(
        stamp.parse::<u64>().is_ok()
            && nonce.len() == 16
            && nonce.bytes().all(|v| v.is_ascii_hexdigit()),
        "临时副本标识无效",
    )?;
    let out = stage.with_file_name(format!("CCB-video-{id}"));
    require(
        !out.try_exists()? && !source.starts_with(&stage),
        "保存位置冲突",
    )?;
    exact(&stage, &BTreeSet::from([TASK.into()]))?;
    let scope = task_scope(&stage, task_sha)?;
    scope.confirm(token)?;
    let dir = stage.join(MEDIA);
    check_space(&stage, scope.bytes)?;
    fs::create_dir(&dir)?;
    for (file, (sha, size)) in &scope.files {
        check_space(&dir, *size)?;
        let input = source.join(file);
        local(input.parent().ok_or("原片目录无效")?)?;
        local(&input)?;
        require(fs::metadata(&input)?.len() == *size, "原片长度已变更")?;
        let target = dir.join(file);
        fs::create_dir_all(target.parent().ok_or("目标目录无效")?)?;
        let (actual, n) = stream(&input, Some(&target))?;
        require(
            &actual == sha && n == *size,
            "录像片段与题目索引的摘要不一致",
        )?;
    }
    let manifest=Manifest{format:1,task_sha256:task_sha.into(),saved_ms:now(),scope,
        note:"本人私有。单题目录含普通材料副本，录像原片目录仅含结构化定位引用的完整片段，可能包含其他题目或私人信息。未复制未关联原片、录像会话日志或未登记材料。未脱敏，需人工复核。".into()};
    let path = stage.join(MANIFEST);
    store_json(&path, &manifest)?;
    let hash = stream(&path, None)?.0;
    let verified = verify_contents(&stage, &hash)?;
    require(!out.try_exists()?, "目标已存在")?;
    fs::rename(&stage, &out)?;
    Ok(json!({"path":out,"manifest_sha256":hash,"verified_segments":verified["verified_segments"]}))
}
