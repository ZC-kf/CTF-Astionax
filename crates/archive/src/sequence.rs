//! Manual JSONL audit. Evidence, cursors and event counts stay immutable.
use super::*;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

struct Number<'a>(&'a str);
impl<'de> Visitor<'de> for Number<'_> {
    type Value = u64;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("single JSON object")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<u64, M::Error> {
        use serde::de::Error;
        let mut found = None;
        while let Some(key) = map.next_key::<String>()? {
            if key != self.0 {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            if found.is_some() {
                return Err(M::Error::custom("ambiguous field"));
            }
            let v = map.next_value::<Value>()?;
            found = match v {
                Value::Number(n) => n.as_u64(),
                Value::String(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse().ok(),
                _ => None,
            };
            if found.is_none() {
                return Err(M::Error::custom("invalid counter"));
            }
        }
        found.ok_or_else(|| M::Error::custom("missing counter"))
    }
}
fn counter(row: &str, field: &str) -> Option<u64> {
    use serde::Deserializer;
    let mut decoder = serde_json::Deserializer::from_str(row);
    let n = decoder.deserialize_map(Number(field)).ok()?;
    decoder.end().ok()?;
    Some(n)
}

const MAX_ROWS: usize = 250_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const SHOW: usize = 20;

#[derive(Default)]
struct Audit {
    first: BTreeMap<u64, (u64, usize)>,
    seen: BTreeSet<(u64, [u8; 32])>,
    duplicates: usize,
    conflicts: usize,
    late: usize,
    unreadable: usize,
    masked: usize,
    examples: Vec<Value>,
}
impl Audit {
    fn observe(&mut self, row: &str, field: &str, rev: u64, line: usize) {
        if row == derivatives::MASKED_LINE {
            self.masked += 1;
            return;
        }
        let n = counter(row, field);
        let kind = if let Some(number) = n {
            if !self
                .seen
                .insert((number, Sha256::digest(row.as_bytes()).into()))
            {
                self.duplicates += 1;
                "duplicate"
            } else if self.first.contains_key(&number) {
                self.conflicts += 1;
                "conflict"
            } else {
                let late = self
                    .first
                    .last_key_value()
                    .is_some_and(|(&max, _)| number < max);
                self.first.insert(number, (rev, line));
                if !late {
                    return;
                }
                self.late += 1;
                "late"
            }
        } else {
            self.unreadable += 1;
            "unknown"
        };
        if self.examples.len() < SHOW {
            let original = n
                .and_then(|k| self.first.get(&k))
                .filter(|v| **v != (rev, line));
            self.examples.push(json!({"kind":kind,"revision":rev,"line":line,"number":n.map(|x|x.to_string()),"original":original}));
        }
    }
    fn report(self) -> Value {
        let mut prev: Option<u64> = None;
        let mut gaps = vec![];
        let mut count = 0;
        let mut missing = 0u64;
        for &n in self.first.keys() {
            if let Some(last) = prev
                && n - last > 1
            {
                count += 1;
                missing += n - last - 1;
                if gaps.len() < SHOW {
                    gaps.push(json!({"from":(last+1u64).to_string(),"to":(n-1).to_string()}));
                }
            }
            prev = Some(n);
        }
        json!({"unique":self.first.len(),"min":self.first.keys().next().map(u64::to_string),
        "max":prev.map(|n|n.to_string()),"missing":prev.map(|_|missing.to_string()),
        "gap_count":count,"gaps":gaps,"duplicates":self.duplicates,"conflicts":self.conflicts,
        "late":self.late,"masked":self.masked,"unreadable":self.unreadable,"examples":self.examples})
    }
}

impl Archive {
    pub fn sequence(&self, c: &str, t: &str, rev: u64, field: &str) -> Result<Value> {
        require(
            !field.is_empty()
                && field.len() <= 64
                && field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "请填写实际的顶层序号字段名",
        )?;
        let p = self.find(c, t)?;
        let b = verified_bundle(&p, false)?;
        let selected = b.record_at(rev)?;
        require(
            matches!(
                selected.source,
                Source::Note | Source::Swarm | Source::Btfly
            ) && !b.withdrawn(rev)
                && !matches!(
                    selected.annotation,
                    Some(Annotation::Unfile { .. } | Annotation::Withdrawal { .. })
                ),
            "仅支持有效的文本日志",
        )?;
        let span = match &selected.annotation {
            Some(Annotation::Log { span }) => Some(span),
            _ => None,
        };
        let scope = b
            .records
            .iter()
            .filter(|r| match (span, &r.annotation) {
                (Some(s), Some(Annotation::Log { span: x })) => {
                    s.run == x.run && s.origin == x.origin && s.generation == x.generation
                }
                _ => r.revision == rev,
            })
            .collect::<Vec<_>>();
        let bytes = scope
            .iter()
            .try_fold(0u64, |total, r| total.checked_add(r.size))
            .ok_or("记录过大")?;
        require(bytes <= MAX_BYTES, "本代超过 64 MiB，未生成不完整的统计")?;
        let mut audit = Audit::default();
        let mut lines = 0;
        let mut private = derivatives::inside_key(&p, &b, scope[0])?;
        for r in &scope {
            let text = derivatives::read_log(&p, r)?;
            for (i, row) in text.lines().enumerate() {
                lines += 1;
                require(lines <= MAX_ROWS, "超过 25 万行，未生成不完整的统计")?;
                let row = if i == 0 {
                    row.trim_start_matches('\u{feff}')
                } else {
                    row
                };
                if derivatives::sensitive(row, &mut private) {
                    audit.masked += 1;
                } else {
                    audit.observe(row, field, r.revision, i + 1);
                }
            }
        }
        let mut result = audit.report();
        result["first_rev"] = json!(scope[0].revision);
        result["last_rev"] = json!(scope.last().unwrap().revision);
        result["lines"] = json!(lines);
        result["sha256"] = json!(selected.sha256);
        result["revisions"] = json!(scope.len());
        result["run"] = json!(span.map(|s| &s.run));
        result["generation"] = json!(span.map(|s| s.generation));
        Ok(result)
    }
}
