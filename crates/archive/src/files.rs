use super::*;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn require(ok: bool, msg: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(msg.to_string().into())
    }
}

pub fn local(p: &Path) -> Result<()> {
    validate_type(&fs::symlink_metadata(p)?)
}
fn validate_type(m: &fs::Metadata) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        require(m.file_attributes() & 0x400 == 0, "拒绝目录联接或重解析点")?;
    }
    require(m.is_file() || m.is_dir(), "拒绝符号链接或特殊文件")
}

pub fn tree(p: &Path) -> Result<()> {
    walk(p, fs::symlink_metadata(p)?)
}
// Windows supplies file attributes with the directory entry, including reparse flags.
fn walk(p: &Path, info: fs::Metadata) -> Result<()> {
    validate_type(&info)?;
    if info.is_dir() {
        for entry in fs::read_dir(p)? {
            let entry = entry?;
            walk(&entry.path(), entry.metadata()?)?;
        }
    }
    Ok(())
}

pub fn dirs(p: &Path) -> Result<Vec<PathBuf>> {
    let mut v = vec![];
    for f in fs::read_dir(p)? {
        let f = f?;
        let info = f.metadata()?;
        validate_type(&info)?;
        if info.is_dir() {
            v.push(f.path());
        }
    }
    v.sort();
    Ok(v)
}

pub fn write_new(p: &Path, data: &[u8]) -> Result<()> {
    let mut f = File::create_new(p)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

pub fn atomic(p: &Path, data: &[u8]) -> Result<()> {
    bump_snapshot_generation();
    let result = (|| {
        let tmp = p.with_file_name(format!(
            ".{}-{}-{}.partial",
            p.file_name().ok_or("缺失文件名")?.to_string_lossy(),
            std::process::id(),
            now()
        ));
        write_new(&tmp, data)?;
        fs::rename(tmp, p)?;
        Ok(())
    })();
    bump_snapshot_generation();
    result
}
pub const MAX_METADATA: u64 = 16 * 1024 * 1024;
pub fn store_json<T: Serialize>(p: &Path, data: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(data)?;
    require(bytes.len() as u64 <= MAX_METADATA, "元数据文件超出限制")?;
    atomic(p, &bytes)
}
pub fn json<T: DeserializeOwned>(p: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&metadata_bytes(p)?)?)
}
// Deserialize and authenticate precisely the same bounded byte sequence.
pub fn sealed_json<T: DeserializeOwned>(p: &Path) -> Result<(T, String)> {
    let bytes = metadata_bytes(p)?;
    Ok((serde_json::from_slice(&bytes)?, digest(&bytes)))
}
// File is unbuffered. Parse immutable metadata from a bounded snapshot instead
// of issuing an OS read for every byte of a growing manifest.
fn metadata_bytes(p: &Path) -> Result<Vec<u8>> {
    local(p)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1);
    }
    let f = opts.open(p)?;
    let before = f.metadata()?;
    require(
        before.is_file() && before.len() <= MAX_METADATA,
        "元数据文件非法或超出限制",
    )?;
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&f).take(MAX_METADATA + 1).read_to_end(&mut bytes)?;
    require(
        bytes.len() as u64 == before.len() && f.metadata()?.modified()? == before.modified()?,
        "元数据发生改变",
    )?;
    Ok(bytes)
}
pub fn stream(p: &Path, to: Option<&Path>) -> Result<(String, u64)> {
    local(p)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1);
    }
    let mut f = opts.open(p)?;
    let before = f.metadata()?;
    require(before.is_file(), "请选择常规文件")?;
    let mut target = to.map(File::create_new).transpose()?;
    let mut hash = Sha256::new();
    let mut count = 0;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        count += n as u64;
        if let Some(out) = &mut target {
            #[cfg(test)]
            if WRITE_LIMIT.get().is_some_and(|limit| count > limit) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::StorageFull,
                    "no space left on staging device",
                )
                .into());
            }
            out.write_all(&buf[..n])?;
        }
    }
    if let Some(out) = &target {
        out.sync_all()?;
    }
    require(
        before.len() == count && before.modified()? == f.metadata()?.modified()?,
        "来源正在变化",
    )?;
    Ok((format!("{:x}", hash.finalize()), count))
}
pub fn check_file(p: &Path, sha: &str, size: u64) -> Result<()> {
    let (actual, n) =
        stream(p, None).map_err(|e| format!("MISSING_OR_UNREADABLE {} {e}", p.display()))?;
    require(
        n == size && sha == actual,
        &format!("DIGEST_MISMATCH {}", p.display()),
    )
}
pub fn copy_checked(p: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to.parent().ok_or("缺上级目录")?)?;
    let (sha, n) = stream(p, Some(to))?;
    check_file(to, &sha, n)
}

pub fn work_path(p: &Path) -> Result<PathBuf> {
    local(p)?;
    Ok(fs::canonicalize(p)?)
}
pub fn create_outside(root: &Path, target: &Path) -> Result<PathBuf> {
    let name = target.file_name().ok_or("需要新目录名称")?;
    require(!name.to_string_lossy().contains(':'), "输出文件名不合法")?;
    let base = target.parent().ok_or("需要父目录")?;
    let base = work_path(if base.as_os_str().is_empty() {
        Path::new(".")
    } else {
        base
    })?;
    require(!base.starts_with(root), "输出必须在工作区之外")?;
    let out = base.join(name);
    require(!out.try_exists()?, "输出目录已存在，不覆盖")?;
    Ok(out)
}

#[cfg(test)]
thread_local!(static WRITE_LIMIT:std::cell::Cell<Option<u64>>=const{std::cell::Cell::new(None)});
#[cfg(test)]
pub(super) fn with_write_limit<T>(limit: u64, action: impl FnOnce() -> T) -> T {
    let old = WRITE_LIMIT.replace(Some(limit));
    let v = action();
    WRITE_LIMIT.set(old);
    v
}
