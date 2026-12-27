//! Operator-triggered checks. Never rebuild or change any prior evidence.
use super::*;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::io::Write;

fn probe(dir: &Path) -> Result<()> {
    local(dir)?;
    let mut random = [0; 32];
    getrandom::fill(&mut random)?;
    let stage = dir.join(format!(".preflight-{}.partial", digest(&random)));
    // Real commits need directory creation in staging and file creation inside it.
    fs::create_dir(&stage)?;
    let result = probe_material(&stage, &random);
    fs::remove_dir(&stage)?;
    result
}
fn probe_material(dir: &Path, random: &[u8; 32]) -> Result<()> {
    local(dir)?;
    let path = dir.join("probe.bin");
    let mut f = fs::File::create_new(&path)?;
    let result = (|| -> Result<()> {
        f.write_all(random)?;
        f.sync_all()?;
        drop(f);
        check_file(&path, &digest(random), 32)
    })();
    fs::remove_file(&path)?;
    result
}
impl Archive {
    fn audit_index(
        &self,
        referenced: &mut BTreeSet<String>,
        active: &mut BTreeSet<String>,
    ) -> Result<(usize, usize)> {
        let db = Connection::open_with_flags(
            self.root.join("database/index.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let check: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        require(check == "ok", "SQLite 结构异常")?;
        let mut query=db.prepare("SELECT count(*) FROM materials WHERE contest=?1 AND task=?2 AND revision=?3 AND op_key=?4 AND source=?5 AND name=?6 AND size=?7 AND digest=?8 AND saved_ms=?9")?;
        let mut count = 0usize;
        let mut tasks = 0;
        self.inspect_tasks(|b| {
            tasks += 1;
            for r in &b.records {
                if let Some(Annotation::Filing { id, .. }) = &r.annotation {
                    referenced.insert(id.clone());
                    if !b.withdrawn(r.revision) {
                        active.insert(id.clone());
                    }
                }
                let matched: u64 = query.query_row(
                    params![
                        r.contest,
                        r.task,
                        r.revision,
                        r.key,
                        serde_json::to_value(r.source)?.as_str(),
                        r.filename,
                        r.size,
                        r.sha256,
                        r.saved_ms
                    ],
                    |row| row.get(0),
                )?;
                require(
                    matched == 1,
                    "材料索引与修订不一致，请保留原库，在副本上重建",
                )?;
                count += 1;
            }
            Ok(())
        })?;
        let actual: usize = db.query_row("SELECT count(*) FROM materials", [], |r| r.get(0))?;
        require(actual == count, "材料索引条数异常")?;
        Ok((tasks, count))
    }
    pub fn preflight(&self) -> Result<Value> {
        self.check_root()?;
        let start = now();
        let mut issues = vec![];
        let free = ccb_win_platform::available_bytes(&self.root)
            .map_err(|e| issues.push(format!("无法读取可用空间，{e}")))
            .ok();
        let staging = self.root.join("staging");
        let write_ok = probe(&staging)
            .map_err(|e| issues.push(format!("暂存读写检查失败，{e}")))
            .is_ok();
        let pending = fs::read_dir(staging)?
            .collect::<std::io::Result<Vec<_>>>()?
            .len();
        if pending != 0 {
            issues.push(format!("有 {pending} 项暂存内容待人工核对"));
        }
        let (mut referenced, mut active) = (BTreeSet::new(), BTreeSet::new());
        let index = self
            .audit_index(&mut referenced, &mut active)
            .map_err(|e| issues.push(format!("档案与索引核对失败，{e}")))
            .ok();
        let inbox = index.and_then(|_| {
            self.inbox_counts(&referenced, &active)
                .map_err(|e| issues.push(format!("收件箱核对失败，{e}")))
                .ok()
        });
        let finish = now();
        if finish < start {
            issues.push("检查时系统时间回退，请核对时钟".into());
        }
        Ok(
            json!({"checked_ms":finish,"workspace_id":self.workspace_id(),"available_bytes":free,
            "write_ok":write_ok,"staging":pending,"index_ok":index.is_some(),
            "inbox_total":inbox.map(|v|v.0),"inbox_pending":inbox.map(|v|v.1),
            "tasks":index.map(|v|v.0),"records":index.map(|v|v.1),"issues":issues,
            "scope":"本机暂存写入、档案元数据、索引。未复算所有原件内容摘要，未校准系统时间，未访问外部服务。"}),
        )
    }
}
