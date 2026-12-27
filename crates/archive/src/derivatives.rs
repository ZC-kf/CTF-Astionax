//! Explicit, single-task derivatives for human review. Never overwrite raw evidence.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogItem {
    origin: Source,
    revision: u64,
    original_sha256: String,
    sha256: String,
    bytes: u64,
    hidden: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogPackage {
    version: u32,
    contest: String,
    task: String,
    head: String,
    as_of_ms: u64,
    items: Vec<LogItem>,
    scope: String,
}
struct Review {
    package: LogPackage,
    contents: BTreeMap<u64, String>,
}
pub(super) fn read_log(p: &Path, r: &Record) -> Result<String> {
    require(
        matches!(r.source, Source::Note | Source::Btfly | Source::Swarm)
            && r.size <= 32 * 1024 * 1024,
        "仅可查看 32 MiB 以内的文本记录",
    )?;
    use std::io::Read;
    let path = p.join(r.path());
    local(&path)?;
    let mut text = String::with_capacity(r.size as usize);
    fs::File::open(path)?
        .take(r.size + 1)
        .read_to_string(&mut text)?;
    require(text.len() as u64 == r.size, "原件长度发生变化")?;
    require(
        !text.contains('\0') && digest(text.as_bytes()) == r.sha256,
        "原件变化或非纯文本",
    )?;
    Ok(text)
}
// A selection can begin inside a multi-line private key. Recover its state from
// earlier, verified chunks in the same run without returning those chunks.
pub(super) fn inside_key(p: &Path, b: &Bundle, r: &Record) -> Result<bool> {
    let Some(Annotation::Log { span }) = &r.annotation else {
        return Ok(false);
    };
    for old in b.records[..r.revision as usize - 1].iter().rev() {
        let Some(Annotation::Log { span: other }) = &old.annotation else {
            continue;
        };
        if span.origin != other.origin || span.run != other.run {
            continue;
        }
        let prior = read_log(p, old)?;
        for line in prior.lines().rev() {
            let line = line.to_ascii_lowercase();
            if line.contains("private key") {
                if line.contains("-----end") {
                    return Ok(false);
                }
                if line.contains("-----begin") {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
pub(super) fn masked(p: &Path, b: &Bundle, r: &Record) -> Result<(String, usize)> {
    let original = read_log(p, r)?;
    Ok(sanitize(&original, inside_key(p, b, r)?))
}
pub(super) fn selected_lines(
    p: &Path,
    b: &Bundle,
    r: &Record,
    sel: &ExcerptSelection,
) -> Result<(Vec<u8>, u64, u64, u64)> {
    let original = read_log(p, r)?;
    let mut lines = original.split_inclusive('\n');
    let mut start = 0usize;
    for _ in 1..sel.first {
        start += lines.next().ok_or("起始行不存在")?.len();
    }
    let mut end = start;
    for _ in sel.first..=sel.last {
        end += lines.next().ok_or("结束行不存在")?.len();
    }
    let mut private = inside_key(p, b, r)?;
    // A selection may begin in a protected block that started before its first line.
    for line in original[..start].lines().rev() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("private key")
            && (lower.contains("-----end") || lower.contains("-----begin"))
        {
            private = !lower.contains("-----end");
            break;
        }
    }
    let (copy, hidden) = sanitize(&original[start..end], private);
    require(
        copy.len() as u64 <= excerpts::MAX_EXCERPT,
        "摘录超过 120 KiB，请缩小行号范围",
    )?;
    Ok((copy.into_bytes(), start as u64, end as u64, hidden as u64))
}
pub(super) const MASKED_LINE: &str = "[该行可能含敏感信息，复核副本已隐藏]";
pub(super) fn sensitive(line: &str, private: &mut bool) -> bool {
    let lower = line.to_lowercase();
    if lower.contains("-----begin") && lower.contains("private key") {
        *private = true
    }
    let flagged = *private
        || (lower.contains("-----end") && lower.contains("private key"))
        || [
            "authorization",
            "cookie",
            "api_key",
            "apikey",
            "api-key",
            "password",
            "passwd",
            "access_token",
            "refresh_token",
            "secret",
            "bearer ",
            "sk-",
            "flag{",
            "密钥",
            "口令",
            "密码",
        ]
        .iter()
        .any(|v| lower.contains(v));
    if lower.contains("-----end") && lower.contains("private key") {
        *private = false
    }
    flagged
}
fn sanitize(s: &str, mut private: bool) -> (String, usize) {
    let mut text = String::new();
    let mut hidden = 0;
    for line in s.split_inclusive('\n') {
        if sensitive(line, &mut private) {
            hidden += 1;
            text.push_str(MASKED_LINE);
            if line.ends_with('\n') {
                text.push('\n')
            }
        } else {
            text.push_str(line)
        }
    }
    (text, hidden)
}
fn filename(n: u64) -> String {
    format!("r{n:08}.txt")
}
impl Review {
    fn code(&self) -> Result<String> {
        Ok(format!(
            "{}.{}",
            self.package.as_of_ms,
            digest(&serde_json::to_vec(&self.package)?)
        ))
    }
}
pub(super) fn page_starts(text: &str) -> Vec<(usize, usize)> {
    // Stay below 1 MiB even if each byte requires a JSON Unicode escape.
    const MAX: usize = 120 * 1024;
    let mut boundaries = vec![(0usize, 1usize)];
    let mut offset = 0;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let (start, first) = *boundaries.last().unwrap();
        if offset != start && (offset - start + line.len() > MAX || index + 1 - first >= 500) {
            boundaries.push((offset, index + 1));
        }
        let mut rest = line;
        while rest.len() > MAX {
            let mut cut = MAX;
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            offset += cut;
            rest = &rest[cut..];
            boundaries.push((offset, index + 1));
        }
        offset += rest.len();
    }

    boundaries
}
impl Archive {
    pub fn log_page(&self, c: &str, t: &str, rev: u64, page: usize) -> Result<Value> {
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, false)?;
        let r = rev
            .checked_sub(1)
            .and_then(|n| b.records.get(n as usize))
            .ok_or("修订不存在")?;
        let (text, hidden) = masked(&path, &b, r)?;
        let boundaries = page_starts(&text);
        let &(start, first) = boundaries.get(page).ok_or("页码超出范围")?;
        let end = boundaries.get(page + 1).map_or(text.len(), |v| v.0);
        Ok(
            json!({"text":&text[start..end],"first":first,"pages":boundaries.len(),"page":page,
            "withdrawn":b.withdrawn(rev),"can_excerpt":excerpts::eligible(r),"partial_end":end<text.len() && end>0 && text.as_bytes()[end-1]!=b'\n',
            "hidden":hidden,"sha256":r.sha256,"continued":start>0 && text.as_bytes()[start-1]!=b'\n'}),
        )
    }
    fn log_review(&self, c: &str, t: &str, selected: &str, time: u64) -> Result<Review> {
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, true)?;
        let mut items = vec![];
        let mut contents = BTreeMap::new();
        let mut total = 0u64;
        for rev in selected.split(',') {
            let n = rev.parse::<u64>()?;
            require(
                n > 0 && !contents.contains_key(&n) && items.len() < 200,
                "请选择 1–200 个不重复的修订号",
            )?;
            let r = b.records.get((n - 1) as usize).ok_or("未找到所选修订")?;
            require(
                matches!(r.source, Source::Note | Source::Btfly | Source::Swarm)
                    && !b.withdrawn(n)
                    && !matches!(
                        r.annotation,
                        Some(Annotation::Withdrawal { .. } | Annotation::Unfile { .. })
                    ),
                "仅可选择有效的人工记录、蜂群或 BTFly 文本",
            )?;
            total = total.checked_add(r.size).ok_or("大小溢出")?;
            require(
                total <= 32 * 1024 * 1024,
                "本次选中的原件超过 32 MiB，请分批复核",
            )?;
            let (text, hidden) = masked(&path, &b, r)?;
            items.push(LogItem {
                origin: r.source,
                revision: n,
                original_sha256: r.sha256.clone(),
                sha256: digest(text.as_bytes()),
                bytes: text.len() as u64,
                hidden,
            });
            contents.insert(n, text);
        }
        Ok(Review{package:LogPackage{version:1,contest:c.into(),task:t.into(),head:b.head,as_of_ms:time,items,
            scope:"仅限所选修订。逐行隐藏常见凭据和敏感标记，未覆盖所有身份资料。需要本人检查后另行决定用途。此为衍生件，不能替代原件。".into()},contents})
    }
    pub fn logs_preview(&self, c: &str, t: &str, selected: &str) -> Result<Value> {
        let review = self.log_review(c, t, selected, now())?;
        Ok(
            json!({"preview":review.code()?,"lines_hidden":review.package.items.iter().map(|r|r.hidden).sum::<usize>(),"count":review.package.items.len(),"expires_ms":review.package.as_of_ms+300000,"scope":review.package.scope}),
        )
    }
    pub fn export_logs(
        &self,
        c: &str,
        t: &str,
        selected: &str,
        code: &str,
        out: &Path,
    ) -> Result<String> {
        let stamp = code.split_once('.').ok_or("无效预览")?.0.parse::<u64>()?;
        let time = now();
        require(
            time >= stamp && time - stamp <= 300000,
            "预览过期，请重新核对",
        )?;
        let review = self.log_review(c, t, selected, stamp)?;
        require(review.code()? == code, "选中范围或内容变化，请重新预览")?;
        let out = create_outside(&self.root, out)?;
        let tmp = out.with_file_name(format!(".logs-{}-{time}.partial", std::process::id()));
        fs::create_dir(&tmp)?;
        for (n, text) in review.contents {
            write_new(&tmp.join(filename(n)), text.as_bytes())?;
        }
        let manifest = tmp.join("review.json");
        store_json(&manifest, &review.package)?;
        let hash = stream(&manifest, None)?.0;
        verify_logs(&tmp, &hash)?;
        require(!out.try_exists()?, "输出目录冲突")?;
        fs::rename(tmp, out)?;
        Ok(hash)
    }
}
pub fn verify_logs(dir: &Path, expected: &str) -> Result<usize> {
    tree(dir)?;
    let file = dir.join("review.json");
    require(stream(&file, None)?.0 == expected, "复核清单摘要错误")?;
    let p: LogPackage = json(&file)?;
    require(
        p.version == 1
            && valid_id(&p.task)
            && valid_id(&p.contest)
            && !p.items.is_empty()
            && p.items.len() <= 200,
        "无效清单",
    )?;
    let mut ids = BTreeSet::new();
    for r in &p.items {
        require(r.revision != 0 && ids.insert(r.revision), "重复或无效修订")?;
        check_file(&dir.join(filename(r.revision)), &r.sha256, r.bytes)?;
    }
    require(
        fs::read_dir(dir)?
            .collect::<std::io::Result<Vec<_>>>()?
            .len()
            == ids.len() + 1,
        "存在清单外文件",
    )?;
    Ok(ids.len())
}
