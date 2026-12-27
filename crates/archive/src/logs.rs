use super::*;
use ccb_domain::LogSpan;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
const MAX: usize = 4 * 1024 * 1024;
const LINE_LIMIT: usize = 32 * 1024 * 1024;
fn cursor<'a>(b: &'a Bundle, source: Source, run: &str) -> Option<&'a LogSpan> {
    b.records.iter().rev().find_map(|r| match &r.annotation {
        Some(Annotation::Log { span }) if span.origin == source && span.run == run => Some(span),
        _ => None,
    })
}
pub(super) fn validate(b: &Bundle, r: &Record) -> Result<()> {
    let Some(Annotation::Log { span }) = &r.annotation else {
        return Ok(());
    };
    require(
        span.valid() && span.to - span.from == r.size,
        "片段长度异常",
    )?;
    let prior = cursor(b, span.origin, &span.run);
    let valid = match prior {
        None => span.generation == 1 && span.from == 0 && span.warning.is_none(),
        Some(prev) if span.warning.is_some() => {
            span.generation == prev.generation + 1 && span.from == 0
        }
        Some(prev) => {
            span.generation == prev.generation
                && span.from == prev.to
                && span.identity == prev.identity
        }
    };
    require(valid, "日志游标不连续")
}
fn prefix(file: &mut fs::File, len: u64) -> Result<Sha256> {
    file.seek(SeekFrom::Start(0))?;
    let mut h = Sha256::new();
    let n = std::io::copy(&mut file.take(len), &mut h)?;
    require(n == len, "读取时文件截短，请核对来源")?;
    Ok(h)
}
impl Archive {
    /// Read one bounded block or one longer complete line per poll. The cursor is part of the acknowledged record.
    pub fn sync_log(
        &self,
        c: &str,
        t: &str,
        origin: Source,
        run: &str,
        input: &Path,
    ) -> Result<Value> {
        require(
            valid_id(run) && matches!(origin, Source::Note | Source::Swarm | Source::Btfly),
            "来源类型或运行标识不合法",
        )?;
        let name = input
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("文件名不合法")?;
        require(title_ok(name) && !name.contains(':'), "日志文件名不合法")?;
        let input = work_path(input)?;
        require(!input.starts_with(&self.root), "禁止循环导入档案")?;
        let (p, b) = self.prepare_commit(c, t)?;
        let mut file = fs::File::open(&input)?;
        let id = digest(&serde_json::to_vec(&ccb_win_platform::file_id(&file)?)?);
        let size = file.metadata()?.len();
        let old = cursor(&b, origin, run);
        // Reuse the validated prefix state only within this read. The fresh
        // read through 'to' below still covers both old bytes and the append.
        let mut h = Sha256::new();
        let warning = if let Some(prev) = old {
            if prev.identity != id {
                Some("rotated")
            } else if prev.to > size {
                Some("truncated")
            } else {
                let prior = prefix(&mut file, prev.to)?;
                if format!("{:x}", prior.clone().finalize()) != prev.prefix {
                    Some("rewritten")
                } else {
                    h = prior;
                    None
                }
            }
        } else {
            None
        };
        let generation = old.map_or(1, |v| v.generation + u64::from(warning.is_some()));
        let from = old.filter(|_| warning.is_none()).map_or(0, |v| v.to);
        file.seek(SeekFrom::Start(from))?;
        let mut buf = vec![0; (size - from).min(MAX as u64) as usize];
        file.read_exact(&mut buf)?;
        let mut len = buf.iter().rposition(|v| *v == b'\n').map_or(0, |n| n + 1);
        // When the normal block has no delimiter, extend just this line. Never
        // advance through a partial UTF-8 sequence or consume the following row.
        if len == 0 && buf.len() == MAX {
            let limit = (size - from).min(LINE_LIMIT as u64) as usize;
            while buf.len() < limit {
                let start = buf.len();
                buf.resize((start + 64 * 1024).min(limit), 0);
                file.read_exact(&mut buf[start..])?;
                if let Some(pos) = buf[start..].iter().position(|v| *v == b'\n') {
                    len = start + pos + 1;
                    break;
                }
            }
        }
        let to = from + len as u64;
        let mut result = json!({"generation":generation,"from":from,"to":to,"pending_bytes":size-to,
            "warning":warning,"added":false,"revision":b.records.len()});
        if len == 0 {
            require(
                buf.len() != LINE_LIMIT,
                "单行达到 32 MiB 且仍未换行，未移动游标，请将完整文件单独入档",
            )?;
            return Ok(result);
        }
        buf.truncate(len);
        require(
            std::str::from_utf8(&buf).is_ok() && !buf.contains(&0),
            "不是有效 UTF-8 文本，未移动游标",
        )?;
        h.update(&buf);
        let hash = format!("{:x}", h.finalize());
        require(
            format!("{:x}", prefix(&mut file, to)?.finalize()) == hash,
            "读取期间日志改变",
        )?;
        let span = LogSpan {
            origin,
            run: run.to_owned(),
            identity: id,
            generation,
            from,
            to,
            prefix: hash,
            warning: warning.map(str::to_owned),
        };
        let key = format!("log-{}", &digest(&serde_json::to_vec(&span)?)[..40]);
        let rev = b.records.len() as u64;
        let r = self.store(
            (p, b),
            (origin, Some(Annotation::Log { span })),
            Material::Inline(name.to_owned(), buf),
            &key,
            rev,
        )?;
        result["added"] = json!(true);
        result["revision"] = json!(r.revision);
        Ok(result)
    }
}
