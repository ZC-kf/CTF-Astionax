//! Independent local originals. All assignments are derived from task history.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Incoming {
    workspace: String,
    contest: String,
    origin: Source,
    filename: String,
    sha256: String,
    size: u64,
    saved_ms: u64,
}
fn identity(
    workspace: &str,
    c: &str,
    origin: Source,
    name: &str,
    hash: &str,
    size: u64,
) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        workspace, c, origin, name, hash, size,
    ))?))
}
impl Incoming {
    fn id(&self) -> Result<String> {
        identity(
            &self.workspace,
            &self.contest,
            self.origin,
            &self.filename,
            &self.sha256,
            self.size,
        )
    }
}
fn undo(n: u64) -> String {
    format!("撤销收件箱归档 r{n}。保留历史副本。\n")
}
impl Bundle {
    fn filing(&self, id: &str) -> bool {
        self.records.iter().any(|r| {
            matches!(&r.annotation,Some(Annotation::Filing{id:old,..}) if old==id)
                && !self.withdrawn(r.revision)
        })
    }
}
pub(super) fn validate(b: &Bundle, r: &Record) -> Result<()> {
    match &r.annotation {
        Some(Annotation::Filing { id, .. }) => require(
            *id == identity(
                b.task.workspace.as_deref().ok_or("旧工作区不支持收件箱")?,
                &b.task.contest,
                r.source,
                &r.filename,
                &r.sha256,
                r.size,
            )? && !b.filing(id),
            "收件箱归属错误或重复登记",
        ),
        Some(Annotation::Unfile { revision: n }) => require(
            matches!(b.record_at(*n)?.annotation, Some(Annotation::Filing { .. }))
                && !b.withdrawn(*n)
                && r.sha256 == digest(undo(*n).as_bytes()),
            "非有效归档或撤销凭据不符",
        ),
        _ => Ok(()),
    }
}
impl Archive {
    fn mailbox(&self, c: &str) -> Result<PathBuf> {
        require(valid_id(c), "无效赛事编号")?;
        let dir = self.base(c);
        let meta: Value = json(&dir.join("contest.json"))?;
        require(
            meta["id"] == c
                && self.workspace.is_some()
                && meta["workspace"] == json!(self.workspace)
                && meta["schema"] == SCHEMA,
            "收件箱所属工作区或赛事异常",
        )?;
        let root = dir.join("inbox");
        if root.try_exists()? {
            local(&root)?;
        }
        Ok(root)
    }
    fn received(&self, root: &Path, c: &str, id: &str, full: bool) -> Result<Incoming> {
        require(
            id.len() == 64 && id.bytes().all(|x| x.is_ascii_hexdigit()),
            "收件编号不合法",
        )?;
        let dir = root.join(id);
        local(&dir)?;
        let (m, seal) = sealed_json::<Incoming>(&dir.join("entry.json"))?;
        let p = dir.join("original.bin");
        local(&p)?;
        require(
            m.id()? == id
                && Some(&m.workspace) == self.workspace.as_ref()
                && m.contest == c
                && title_ok(&m.filename)
                && m.origin.can_receive()
                && m.size > 0
                && m.sha256.len() == 64
                && m.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && p.is_file()
                && fs::metadata(&p)?.len() == m.size
                && fs::metadata(dir.join("seal"))?.len() == 64
                && fs::read(dir.join("seal"))? == seal.as_bytes()
                && fs::read_dir(&dir)?.count() == 3,
            "收件原件或封存清单异常",
        )?;
        if full {
            check_file(&p, &m.sha256, m.size)?;
        }
        Ok(m)
    }
    pub fn receive(&self, c: &str, origin: Source, input: &Path) -> Result<Value> {
        let root = self.mailbox(c)?;
        require(origin.can_receive(), "仅支持普通材料")?;
        let name = input
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("文件名无效")?;
        require(title_ok(name) && !name.contains(':'), "名称无效")?;
        let path = work_path(input)?;
        require(!path.starts_with(&self.root), "不能把工作区自身加入收件箱")?;
        let (hash, size) = stream(&path, None)?;
        require(size > 0, "收件内容为空")?;
        let m = Incoming {
            workspace: self.workspace.clone().ok_or("缺工作区编号")?,
            contest: c.to_string(),
            origin,
            filename: name.into(),
            sha256: hash,
            size,
            saved_ms: now(),
        };
        let id = m.id()?;
        let target = root.join(&id);
        let duplicate = target.try_exists()?;
        if duplicate {
            self.received(&root, c, &id, true)?;
        } else {
            fs::create_dir_all(&root)?;
            let stage = self.new_stage()?;
            let file = stage.join("original.bin");
            require(
                stream(&path, Some(&file))? == (m.sha256.clone(), size),
                "收件期间来源改变，暂存待核",
            )?;
            check_file(&file, &m.sha256, size)?;
            let entry = stage.join("entry.json");
            store_json(&entry, &m)?;
            write_new(&stage.join("seal"), stream(&entry, None)?.0.as_bytes())?;
            fs::rename(stage, target)?;
        }
        Ok(json!({"id":id,"duplicate":duplicate,"sha256":m.sha256,"bytes":size}))
    }
    pub fn file_material(
        &self,
        c: &str,
        t: &str,
        id: &str,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        let dir = self.mailbox(c)?;
        let m = self.received(&dir, c, id, true)?;
        let dest = self.prepare_commit(c, t)?;
        require(
            !dest.1.filing(id) || dest.1.records.iter().any(|r| r.key == key),
            "此题已归档该材料",
        )?;
        self.store(
            dest,
            (
                m.origin,
                Some(Annotation::Filing {
                    id: id.into(),
                    origin: m.origin,
                }),
            ),
            Material::Incoming {
                path: dir.join(id).join("original.bin"),
                name: m.filename,
                hash: m.sha256,
                size: m.size,
            },
            key,
            expected,
        )
    }
    pub fn unfile(&self, c: &str, t: &str, n: u64, key: &str, expected: u64) -> Result<Record> {
        let dest = self.prepare_commit(c, t)?;
        let b = &dest.1;
        require(
            matches!(b.record_at(n)?.annotation, Some(Annotation::Filing { .. }))
                && (!b.withdrawn(n) || b.records.iter().any(|r| r.key == key)),
            "只可撤销已归档的收件材料",
        )?;
        self.store(
            dest,
            (Source::Note, Some(Annotation::Unfile { revision: n })),
            Material::Inline(format!("撤销归档-r{n}.txt"), undo(n).into_bytes()),
            key,
            expected,
        )
    }

    fn mailbox_items(&self, c: &str, full: bool) -> Result<BTreeMap<String, Incoming>> {
        let root = self.mailbox(c)?;
        let mut all = BTreeMap::new();
        if root.try_exists()? {
            for child in fs::read_dir(&root)? {
                let id = child?
                    .file_name()
                    .into_string()
                    .map_err(|_| "收件目录错误")?;
                let m = self.received(&root, c, &id, full)?;
                all.insert(id, m);
            }
        }
        Ok(all)
    }
    pub(super) fn inbox_counts(
        &self,
        referenced: &BTreeSet<String>,
        active: &BTreeSet<String>,
    ) -> Result<(usize, usize)> {
        let mut all = BTreeSet::new();
        for p in dirs(&self.root.join("contests"))? {
            if !p.join("inbox").try_exists()? {
                continue;
            }
            let m: Value = json(&p.join("contest.json"))?;
            let c = m["id"].as_str().ok_or("缺少赛事编号")?;
            all.extend(self.mailbox_items(c, false)?.into_keys());
        }
        require(
            referenced.is_subset(&all) && active.is_subset(&all),
            "收件原件不完整",
        )?;
        Ok((all.len(), all.len() - active.len()))
    }
    pub(super) fn verify_inboxes(&self, items: &[Bundle]) -> Result<()> {
        for p in dirs(&self.root.join("contests"))? {
            let meta: Value = json(&p.join("contest.json"))?;
            let c = meta["id"].as_str().ok_or("缺少赛事编号")?;
            if self.workspace.is_none() && !p.join("inbox").try_exists()? {
                continue;
            }
            let received = self.mailbox_items(c, true)?;
            for b in items.iter().filter(|b| b.task.contest == c) {
                for r in &b.records {
                    if let Some(Annotation::Filing { id, .. }) = &r.annotation {
                        require(received.contains_key(id), "收件箱原件缺失")?;
                    }
                }
            }
        }
        Ok(())
    }
    pub fn inbox(&self, c: &str, page: usize) -> Result<Value> {
        let received = self.mailbox_items(c, false)?;
        let mut assigned: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for p in self
            .all()?
            .into_iter()
            .filter(|p| p.starts_with(self.base(c)))
        {
            let b = verified_bundle(&p, false)?;
            for r in &b.records {
                if let Some(Annotation::Filing { id, .. }) = &r.annotation {
                    require(received.contains_key(id), "收件箱原件缺失")?;
                    if !b.withdrawn(r.revision) {
                        assigned
                            .entry(id.clone())
                            .or_default()
                            .push(json!({"task":b.task.id,"revision":r.revision}));
                    }
                }
            }
        }
        let mut entries = received.into_iter().collect::<Vec<_>>();
        entries.sort_by_key(|(id, m)| (assigned.contains_key(id), std::cmp::Reverse(m.saved_ms)));
        let total = entries.len();
        let pending = total - assigned.len();
        let pages = total.div_ceil(30).max(1);
        require(page < pages, "收件页码越界")?;
        let mut rows = vec![];
        for (id, m) in entries.into_iter().skip(page * 30).take(30) {
            let destinations = assigned.remove(&id).unwrap_or_default();
            rows.push(json!({"id":id,"filename":m.filename,"source":m.origin,"bytes":m.size,"sha256":m.sha256,
            "saved_ms":m.saved_ms,"assigned":destinations.iter().take(10).collect::<Vec<_>>(),"count":destinations.len()}));
        }
        Ok(json!({"pending":pending,"total":total,"page":page,"pages":pages,"items":rows}))
    }
}
