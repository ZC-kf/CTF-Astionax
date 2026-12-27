//! Cross-task notes are derived from previously sealed text within one contest.
use super::*;
use ccb_domain::Excerpt;

pub(super) const MAX_EXCERPT: u64 = 120 * 1024;

impl Bundle {
    pub(super) fn withdrawn(&self, n: u64) -> bool {
        self.records
            .iter()
            .any(|r| matches!(r.annotation,Some(Annotation::Withdrawal{revision}|Annotation::Unfile{revision}) if revision==n))
    }
    pub(super) fn record_at(&self, n: u64) -> Result<&Record> {
        n.checked_sub(1)
            .and_then(|v| self.records.get(v as usize))
            .ok_or_else(|| "未找到原修订".into())
    }
    pub(super) fn evidence_label(&self, r: &Record) -> Option<String> {
        let a = r.annotation.as_ref()?;
        if let Annotation::Filing { id, .. } = a {
            return Some(format!(
                "{} · {} · 收件编号 {}",
                a.label(),
                if self.withdrawn(r.revision) {
                    "已撤销 · 仅留档"
                } else {
                    "人工确认"
                },
                id
            ));
        }
        if let Annotation::Excerpt { reference: x } = a {
            let state = if self.withdrawn(r.revision) {
                "已撤销 · 仅留档"
            } else {
                "人工关联"
            };
            Some(format!(
                "{} · {} · 原件字节 [{}, {}) · 隐藏 {} 行 · 原件 SHA-256 {}",
                a.label(),
                state,
                x.start,
                x.end,
                x.hidden,
                x.source.sha256
            ))
        } else {
            Some(a.label())
        }
    }
}
fn withdrawal_text(revision: u64) -> String {
    format!("已撤销跨题摘录 r{revision}。保留历史，不作为当前材料。\n")
}
pub(super) fn validate(b: &Bundle, r: &Record) -> Result<()> {
    match &r.annotation {
        Some(Annotation::Excerpt { reference: x }) => require(
            x.source.task != b.task.id && r.size <= MAX_EXCERPT,
            "摘录归属或容量无效",
        ),
        Some(Annotation::Withdrawal { revision: n }) => require(
            matches!(
                b.record_at(*n)?.annotation,
                Some(Annotation::Excerpt { .. })
            ) && !b.withdrawn(*n)
                && r.sha256 == digest(withdrawal_text(*n).as_bytes()),
            "撤销对象或凭据无效",
        ),
        _ => Ok(()),
    }
}
pub(super) fn eligible(r: &Record) -> bool {
    matches!(r.source, Source::Swarm | Source::Btfly | Source::Note)
        && matches!(r.annotation, None | Some(Annotation::Log { .. }))
        && r.size > 0
        && r.size <= 32 * 1024 * 1024
}
impl Archive {
    pub fn excerpt(
        &self,
        c: &str,
        target: &str,
        sel: &ExcerptSelection,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        require(
            sel.valid() && sel.task != target,
            "请选择同场另一题和连续的 1–500 行",
        )?;
        let p = self.find(c, &sel.task)?;
        let source = verified_bundle(&p, false)?;
        let orig = source.record_at(sel.revision)?;
        require(
            source.task.contest == c
                && source.task.id == sel.task
                && orig.sha256 == sel.sha256
                && eligible(orig),
            "来源已变化或该修订不支持跨题摘录",
        )?;
        let (bytes, start, end, hidden) = derivatives::selected_lines(&p, &source, orig, sel)?;
        let reference = Excerpt {
            source: sel.clone(),
            start,
            end,
            hidden,
        };
        let name = format!(
            "摘录-{}-r{}-{}至{}.txt",
            sel.task, sel.revision, sel.first, sel.last
        );
        self.store(
            self.prepare_commit(c, target)?,
            (Source::Note, Some(Annotation::Excerpt { reference })),
            Material::Inline(name, bytes),
            key,
            expected,
        )
    }
    pub fn withdraw_excerpt(
        &self,
        c: &str,
        t: &str,
        n: u64,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        let dest = self.prepare_commit(c, t)?;
        let b = &dest.1;
        require(
            matches!(b.record_at(n)?.annotation, Some(Annotation::Excerpt { .. }))
                && (!b.withdrawn(n) || b.records.iter().any(|r| r.key == key)),
            "只能撤销当前有效的跨题摘录",
        )?;
        self.store(
            dest,
            (Source::Note, Some(Annotation::Withdrawal { revision: n })),
            Material::Inline(
                format!("撤销摘录-r{n}.txt"),
                withdrawal_text(n).into_bytes(),
            ),
            key,
            expected,
        )
    }
}

// Whole-archive checks have the source, unlike a detached single-task copy.
// Keep the v1 masking rules reproducible if a new redaction format is introduced.
pub(super) fn verify_links(paths: &[PathBuf], items: &[Bundle]) -> Result<()> {
    let by_task: std::collections::BTreeMap<_, _> = paths
        .iter()
        .zip(items)
        .map(|(path, b)| ((b.task.contest.as_str(), b.task.id.as_str()), (path, b)))
        .collect();
    require(
        by_task.len() == items.len() && paths.len() == items.len(),
        "题目身份重复或目录不完整",
    )?;
    for dest in items {
        for row in &dest.records {
            let Some(Annotation::Excerpt { reference: x }) = &row.annotation else {
                continue;
            };
            let sel = &x.source;
            let (p, b) = by_task
                .get(&(dest.task.contest.as_str(), sel.task.as_str()))
                .ok_or("跨题摘录缺少来源题")?;
            let r = b.record_at(sel.revision)?;
            require(
                b.task.workspace == dest.task.workspace && eligible(r) && sel.sha256 == r.sha256,
                "跨题摘录来源原件不符",
            )?;
            let (bytes, start, end, hidden) = derivatives::selected_lines(p, b, r, sel)?;
            require(
                (x.start, x.end, x.hidden) == (start, end, hidden) && row.sha256 == digest(&bytes),
                "跨题摘录不能从原件复现",
            )?;
        }
    }
    Ok(())
}
