//! Cold private backups, independent of the mutable SQLite projection.
//! Always enumerate real entries. Never build a filesystem path from manifest text.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
type Inventory = BTreeMap<String, Option<(String, u64)>>;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    workspace: String,
    created_ms: u64,
    entries: Inventory,
}
fn inventory(source: &Path, destination: Option<&Path>, skip_lock: bool) -> Result<Inventory> {
    fn visit(
        base: &Path,
        dir: &Path,
        to: Option<&Path>,
        skip: bool,
        entries: &mut Inventory,
    ) -> Result<()> {
        local(dir)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            local(&path)?;
            if skip && path == base.join(".lock") {
                require(
                    entry.metadata()?.is_file() && entry.metadata()?.len() == 0,
                    "工作区锁文件异常",
                )?;
                continue;
            }
            let name = entry.file_name();
            let component = name.to_str().ok_or("文件名不是 UTF-8")?;
            require(
                !component.contains([':', '/', '\\']) && !component.ends_with([' ', '.']),
                "存在无法安全迁移的文件名",
            )?;
            let rel = path
                .strip_prefix(base)?
                .to_str()
                .ok_or("无法迁移此路径")?
                .replace('\\', "/");
            let dst = to.map(|d| d.join(&name));
            let content = if entry.file_type()?.is_dir() {
                if let Some(out) = &dst {
                    fs::create_dir(out)?;
                }
                visit(base, &path, dst.as_deref(), false, entries)?;
                None
            } else {
                Some(stream(&path, dst.as_deref())?)
            };
            require(entries.insert(rel, content).is_none(), "重复路径")?;
        }
        Ok(())
    }
    let mut entries = BTreeMap::new();
    visit(source, source, destination, skip_lock, &mut entries)?;
    Ok(entries)
}
fn stage(source: &Path, dst: &Path) -> Result<(PathBuf, PathBuf)> {
    let out = create_outside(source, dst)?;
    for parent in out.ancestors().skip(1) {
        require(
            !parent.join(".ccb").try_exists()? && !parent.join("backup.json").try_exists()?,
            "请选择现有工作区及备份以外的目录",
        )?;
    }
    let tmp = out.with_file_name(format!(
        ".ccb-migrate-{}-{}.partial",
        std::process::id(),
        now()
    ));
    fs::create_dir(&tmp)?;
    Ok((tmp, out))
}
impl Archive {
    pub fn backup(&self, dst: &Path) -> Result<Value> {
        self.check_root()?;
        let (tmp, out) = stage(&self.root, dst)?;
        let folder = tmp.join("archive");
        fs::create_dir(&folder)?;
        let entries = inventory(&self.root, Some(&folder), true)?;
        require(
            inventory(&self.root, None, true)? == entries,
            "备份期间原件发生变化，保留暂存目录，关闭编辑器后重试",
        )?;
        let m = Manifest {
            version: 1,
            workspace: self.workspace_id().ok_or("仅支持带编号的工作区")?.into(),
            created_ms: now(),
            entries,
        };
        let file = tmp.join("backup.json");
        store_json(&file, &m)?;
        let hash = stream(&file, None)?.0;
        let mut result = verify_backup(&tmp, &hash)?;
        fs::rename(tmp, &out)?;
        result["path"] = json!(out);
        result["manifest_sha256"] = json!(hash);
        Ok(result)
    }
}
fn verified(dir: &Path, expected: &str) -> Result<Manifest> {
    tree(dir)?;
    require(
        fs::read_dir(dir)?
            .collect::<std::io::Result<Vec<_>>>()?
            .len()
            == 2,
        "备份存在额外或缺失条目",
    )?;
    let file = dir.join("backup.json");
    require(
        expected.len() == 64 && stream(&file, None)?.0 == expected,
        "请核对独立保存的备份摘要",
    )?;
    let m: Manifest = json(&file)?;
    let root = dir.join("archive");
    require(
        m.version == 1
            && !root.join(".lock").try_exists()?
            && fs::read_to_string(root.join(".ccb"))? == format!("{MARK2}{}\n", m.workspace),
        "备份版本或身份不符",
    )?;
    require(
        inventory(&root, None, false)? == m.entries,
        "备份文件、目录或内容与清单不一致",
    )?;
    Ok(m)
}
pub fn verify_backup(dir: &Path, expected: &str) -> Result<Value> {
    let m = verified(&work_path(dir)?, expected)?;
    Ok(
        json!({"workspace_id":m.workspace,"verified_files":m.entries.values().flatten().count(),"created_ms":m.created_ms}),
    )
}
pub fn restore_backup(dir: &Path, expected: &str, dst: &Path) -> Result<Value> {
    let dir = work_path(dir)?;
    let m = verified(&dir, expected)?;
    let (tmp, out) = stage(&dir, dst)?;
    require(
        inventory(&dir.join("archive"), Some(&tmp), false)? == m.entries
            && inventory(&tmp, None, false)? == m.entries,
        "恢复时文件发生变化",
    )?;
    write_new(&tmp.join(".lock"), b"")?;
    let a = Archive::open(&tmp)?;
    a.require_workspace(&m.workspace)?;
    let count = a.rebuild()?;
    a.list()?;
    a.snapshot()?;
    let staging = fs::read_dir(tmp.join("staging"))?.count();
    drop(a);
    fs::rename(tmp, &out)?;
    Ok(json!({"workspace_id":m.workspace,"rebuilt_tasks":count,"staging":staging,"path":out}))
}
