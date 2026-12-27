//! A local review set contains only previewed text derivatives. No filenames or raw copies.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;

const NAME: &str = "review-package.json";
const SCOPE: &str = "local-text-review-v1";
const LIMIT: usize = 96 * 1024;
const MAX_INPUT: u64 = 32 * 1024 * 1024;
const MASK: &str = "[已隐藏]";
const EXPLANATION: &str = "仅供人工复核。按原件行号选择，逐行隐藏常见敏感标记及手工指定行。非完整归档，未包含原件、原文件名、工作区路径、手写正式稿及外部录像。可能仍含个人资料。";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    head: String,
    items: Vec<Pick>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pick {
    revision: u64,
    first: Option<u64>,
    last: Option<u64>,
    #[serde(default)]
    hide: Vec<u64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    revision: u64,
    source: Source,
    saved_ms: u64,
    original_sha256: String,
    original_bytes: u64,
    first: u64,
    last: u64,
    lines: u64,
    automatic: u64,
    manual: u64,
    sha256: String,
    bytes: u64,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
enum Reason {
    Unselected,
    Restricted,
    Withdrawn,
    NotText,
    TooLarge,
    Hidden,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Omission {
    revision: Option<u64>,
    source: Source,
    count: u64,
    reason: Reason,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    scope: String,
    notice: String,
    volume: u32,
    contest: String,
    task: String,
    head: String,
    revision: u64,
    as_of_ms: u64,
    included: Vec<Item>,
    excluded: Vec<Omission>,
}
struct Plan {
    manifest: Manifest,
    texts: BTreeMap<u64, String>,
}
impl Plan {
    fn code(&self) -> Result<String> {
        Ok(format!(
            "{}.{}",
            self.manifest.as_of_ms,
            digest(&serde_json::to_vec(&self.manifest)?)
        ))
    }
}
fn permitted(source: Source) -> bool {
    matches!(
        source,
        Source::Attachment
            | Source::Swarm
            | Source::Btfly
            | Source::Note
            | Source::Artifact
            | Source::Report
    )
}
fn unsafe_line(line: &str, private: &mut bool) -> bool {
    let lower = line.to_ascii_lowercase();
    derivatives::sensitive(line, private)
        || line.contains('@')
        || [
            "\\users\\",
            "/users/",
            "/home/",
            "token",
            "sessionid",
            "session_id",
            "credential",
            "private key",
            "手机号",
            "身份证",
            "邮箱",
            "用户名",
            "账号",
            "令牌",
            "签名密钥",
        ]
        .iter()
        .any(|v| lower.contains(v))
        || line
            .split(|c: char| !c.is_ascii_digit())
            .any(|s| s.len() >= 11)
}
fn invalid_char(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200b}'..='\u{200f}'|'\u{2028}'|'\u{2029}'|'\u{feff}')
}
fn filename(n: u64) -> String {
    format!("r{n:08}.txt")
}
fn extract(
    path: &Path,
    b: &Bundle,
    r: &Record,
    pick: &Pick,
) -> Result<std::result::Result<(Item, String), Reason>> {
    let p = path.join(r.path());
    local(&p)?;
    let mut data = Vec::new();
    fs::File::open(p)?.take(r.size + 1).read_to_end(&mut data)?;
    require(
        data.len() as u64 == r.size && digest(&data) == r.sha256,
        "所选原件已改变",
    )?;
    let Ok(text) = std::str::from_utf8(&data) else {
        return Ok(Err(Reason::NotText));
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.is_empty() || text.chars().any(invalid_char) || text.lines().any(|s| s.contains('\r')) {
        return Ok(Err(Reason::NotText));
    }
    let lines = text.lines().count() as u64;
    let first = pick.first.unwrap_or(1);
    let last = pick.last.unwrap_or(lines);
    require(
        first > 0 && first <= last && last <= lines,
        "请选择原件内有效的起止行",
    )?;
    let hide: BTreeSet<_> = pick.hide.iter().copied().collect();
    require(
        hide.len() == pick.hide.len() && hide.iter().all(|v| (first..=last).contains(v)),
        "手工隐藏行有重复或超出所选范围",
    )?;
    let mut private = derivatives::inside_key(path, b, r)?;
    let mut result = String::new();
    let (mut automatic, mut manual) = (0, 0);
    let mut visible = false;
    for (index, line) in text.lines().enumerate() {
        let n = index as u64 + 1;
        if n > last {
            break;
        }
        let block = unsafe_line(line, &mut private);
        if n < first {
            continue;
        }
        if block || hide.contains(&n) {
            if block {
                automatic += 1;
            } else {
                manual += 1;
            }
            result.push_str(MASK);
        } else {
            visible |= !line.trim().is_empty();
            result.push_str(line)
        }
        result.push('\n');
        require(result.len() <= LIMIT, "复核文字超过 96 KiB，请缩小行号范围")?;
    }
    if !visible {
        return Ok(Err(Reason::Hidden));
    }
    let row = Item {
        revision: r.revision,
        source: r.source,
        saved_ms: r.saved_ms,
        original_sha256: r.sha256.clone(),
        original_bytes: r.size,
        first,
        last,
        lines,
        automatic,
        manual,
        sha256: digest(result.as_bytes()),
        bytes: result.len() as u64,
    };
    Ok(Ok((row, result)))
}
impl Archive {
    fn review_plan(&self, c: &str, t: &str, request: &str, at: u64) -> Result<Plan> {
        require(request.len() <= 65536, "选项过长，请分批核对")?;
        let req: Request = serde_json::from_str(request).map_err(|_| "材料选择格式不正确")?;
        require(
            (1..=100).contains(&req.items.len()),
            "请选择 1 至 100 项材料",
        )?;
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, false)?;
        require(
            b.task.id == t && b.task.contest == c && b.head == req.head,
            "题目已更新，请刷新并重新预览",
        )?;
        let mut picks = BTreeMap::new();
        for pick in req.items {
            require(
                pick.revision > 0
                    && pick.revision <= b.records.len() as u64
                    && picks.insert(pick.revision, pick).is_none(),
                "选择重复或修订无效",
            )?;
        }
        let mut plan = Plan {
            manifest: Manifest {
                scope: SCOPE.into(),
                notice: EXPLANATION.into(),
                volume: 1,
                contest: c.into(),
                task: t.into(),
                head: b.head.clone(),
                revision: b.records.len() as u64,
                as_of_ms: at,
                included: vec![],
                excluded: vec![],
            },
            texts: BTreeMap::new(),
        };
        let mut total = 0;
        let mut inputs = 0;
        let withdrawn: BTreeSet<_> = b
            .records
            .iter()
            .filter_map(|r| match r.annotation {
                Some(Annotation::Unfile { revision } | Annotation::Withdrawal { revision }) => {
                    Some(revision)
                }
                _ => None,
            })
            .collect();
        for r in &b.records {
            let blocked = if withdrawn.contains(&r.revision)
                || matches!(
                    r.annotation,
                    Some(Annotation::Withdrawal { .. } | Annotation::Unfile { .. })
                ) {
                Some(Reason::Withdrawn)
            } else if !permitted(r.source) {
                Some(Reason::Restricted)
            } else if r.size > MAX_INPUT {
                Some(Reason::TooLarge)
            } else {
                None
            };
            let Some(pick) = picks.get(&r.revision) else {
                let excluded = &mut plan.manifest.excluded;
                let reason = blocked.unwrap_or(Reason::Unselected);
                if let Some(group) = excluded
                    .iter_mut()
                    .find(|g| g.revision.is_none() && g.source == r.source && g.reason == reason)
                {
                    group.count += 1;
                } else {
                    excluded.push(Omission {
                        revision: None,
                        source: r.source,
                        count: 1,
                        reason,
                    });
                }
                continue;
            };
            let reason = if let Some(reason) = blocked {
                reason
            } else {
                inputs += r.size;
                require(
                    inputs <= MAX_INPUT,
                    "所选文本原件合计超过 32 MiB，请分批导出",
                )?;
                match extract(&path, &b, r, pick)? {
                    Err(reason) => reason,
                    Ok((row, text)) => {
                        total += text.len();
                        require(total <= LIMIT, "复核文字合计超过 96 KiB，请减少所选内容")?;
                        plan.manifest.included.push(row);
                        plan.texts.insert(r.revision, text);
                        continue;
                    }
                }
            };
            plan.manifest.excluded.push(Omission {
                revision: Some(r.revision),
                source: r.source,
                count: 1,
                reason,
            });
        }
        Ok(plan)
    }
    pub fn review_preview(&self, c: &str, t: &str, request: &str) -> Result<Value> {
        let plan = self.review_plan(c, t, request, now())?;
        Ok(
            json!({"preview":plan.code()?,"expires_ms":plan.manifest.as_of_ms+300000,"manifest":plan.manifest,"texts":plan.texts}),
        )
    }
    pub fn export_review(
        &self,
        c: &str,
        t: &str,
        request: &str,
        code: &str,
        out: &Path,
    ) -> Result<String> {
        let at = code.split_once('.').ok_or("无效预览")?.0.parse::<u64>()?;
        let valid = || {
            require(
                now().checked_sub(at).is_some_and(|n| n <= 300000),
                "预览已过期，请重新核对",
            )
        };
        valid()?;
        let plan = self.review_plan(c, t, request, at)?;
        require(
            plan.code()? == code && !plan.texts.is_empty(),
            "没有可保存内容或预览已变化",
        )?;
        valid()?;
        let out = create_outside(&self.root, out)?;
        let tmp = out.with_file_name(format!(".review-{}-{}.partial", std::process::id(), now()));
        fs::create_dir(&tmp)?;
        for (n, text) in plan.texts {
            write_new(&tmp.join(filename(n)), text.as_bytes())?;
        }
        let data = serde_json::to_vec_pretty(&plan.manifest)?;
        let hash = digest(&data);
        write_new(&tmp.join(NAME), &data)?;
        verify_review(&tmp, &hash)?;
        require(!out.try_exists()?, "输出目录已存在")?;
        fs::rename(tmp, out)?;
        Ok(hash)
    }
}
pub fn verify_review(dir: &Path, expected: &str) -> Result<usize> {
    fn sha(s: &str) -> bool {
        s.len() == 64 && s.bytes().all(|v| v.is_ascii_hexdigit())
    }
    local(dir)?;
    let (manifest, actual) = sealed_json::<Manifest>(&dir.join(NAME))?;
    require(actual == expected, "选择性导出清单摘要不符")?;
    require(
        manifest.scope == SCOPE
            && manifest.notice == EXPLANATION
            && manifest.volume == 1
            && manifest.as_of_ms > 0
            && valid_id(&manifest.contest)
            && valid_id(&manifest.task)
            && sha(&manifest.head)
            && (1..=100).contains(&manifest.included.len())
            && manifest.excluded.len() <= 130,
        "复核清单无效",
    )?;
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::from([NAME.to_owned()]);
    let mut total = 0;
    for item in &manifest.included {
        require(
            (1..=manifest.revision).contains(&item.revision)
                && ids.insert(item.revision)
                && permitted(item.source)
                && sha(&item.original_sha256)
                && (1..=MAX_INPUT).contains(&item.original_bytes)
                && item.first > 0
                && item.first <= item.last
                && item.last <= item.lines
                && item.lines <= item.original_bytes
                && item
                    .automatic
                    .checked_add(item.manual)
                    .is_some_and(|n| n <= item.last - item.first)
                && (1..=LIMIT as u64).contains(&item.bytes),
            "复核材料范围无效",
        )?;
        total += item.bytes;
        require(total <= LIMIT as u64, "复核材料超限")?;
        let name = filename(item.revision);
        let path = dir.join(&name);
        names.insert(name);
        local(&path)?;
        let mut text = String::new();
        fs::File::open(path)?
            .take(item.bytes + 1)
            .read_to_string(&mut text)?;
        require(
            digest(text.as_bytes()) == item.sha256
                && text.len() as u64 == item.bytes
                && text.ends_with('\n')
                && !text.contains('\r')
                && !text.chars().any(invalid_char)
                && text.lines().count() as u64 == item.last - item.first + 1,
            "复核材料内容或行数不符",
        )?;
        let mut private = false;
        require(
            !text.lines().any(|line| unsafe_line(line, &mut private))
                && text.lines().filter(|s| *s == MASK).count() as u64
                    >= item.automatic + item.manual,
            "复核材料隐藏标记不符",
        )?;
    }
    let mut count = manifest.included.len() as u64;
    let mut groups = BTreeSet::new();
    for skipped in manifest.excluded {
        if let Some(n) = skipped.revision {
            require(
                (1..=manifest.revision).contains(&n)
                    && ids.insert(n)
                    && skipped.count == 1
                    && skipped.reason != Reason::Unselected
                    && (skipped.reason == Reason::Withdrawn
                        || (skipped.reason == Reason::Restricted) != permitted(skipped.source)),
                "隔离项无效",
            )?;
        } else {
            require(
                (match skipped.reason {
                    Reason::Restricted => !permitted(skipped.source),
                    Reason::Withdrawn => true,
                    Reason::Unselected | Reason::TooLarge => permitted(skipped.source),
                    _ => false,
                }) && skipped.count > 0
                    && groups.insert((skipped.source.folder(), skipped.reason)),
                "排除项无效",
            )?;
        }
        count = count.checked_add(skipped.count).ok_or("排除项溢出")?;
    }
    require(
        count == manifest.revision && ids.len() <= 100,
        "清单覆盖范围不一致",
    )?;
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        require(
            e.file_type()?.is_file() && e.file_name().to_str().is_some_and(|v| names.remove(v)),
            "出现清单外文件或目录",
        )?;
    }
    require(names.is_empty(), "复核副本缺文件")?;
    Ok(manifest.included.len())
}
