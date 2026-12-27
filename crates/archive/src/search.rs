//! Ephemeral trigram index over the same filtered text shown by the local reader.
//! No query, plaintext, or derived index is written to the archive or its backup.
use super::*;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize, Serialize, Copy, Clone)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    rev: usize,
    line: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub text: String,
    pub source: Option<Source>,
    pub head: String,
    pub revision: usize,
    pub cursor: Option<Cursor>,
}

#[derive(Default)]
pub(super) struct Index {
    bits: HashMap<String, Vec<u64>>,
    bytes: usize,
}
fn bucket(tri: &[u8], len: usize) -> (usize, u64) {
    let key = u32::from_le_bytes([
        tri[0].to_ascii_lowercase(),
        tri[1].to_ascii_lowercase(),
        tri[2].to_ascii_lowercase(),
        0,
    ]);
    let bit = (key.wrapping_mul(0x9e3779b1) >> (32 - (len * 64).trailing_zeros())) as usize;
    (bit / 64, 1 << (bit % 64))
}
impl Index {
    // False positives are harmless. Candidate lines must still match exactly.
    fn excludes(&self, id: &str, q: &str) -> bool {
        self.bits.get(id).is_some_and(|bits| {
            q.as_bytes().windows(3).any(|tri| {
                let (idx, bit) = bucket(tri, bits.len());
                bits[idx] & bit == 0
            })
        })
    }
    fn add(&mut self, id: String, text: &str) {
        if self.bits.contains_key(&id) {
            return;
        }
        let words = (text.len() / 8).clamp(16, 32768).next_power_of_two();
        let size = words * 8;
        if self.bytes + size > 16 * 1024 * 1024 || self.bits.len() >= 8192 {
            self.bits.clear();
            self.bytes = 0;
        }
        let mut bits = vec![0; words];
        for tri in text.as_bytes().windows(3) {
            let (idx, bit) = bucket(tri, words);
            bits[idx] |= bit;
        }
        self.bits.insert(id, bits);
        self.bytes += size;
    }
}
fn searchable(s: Source) -> bool {
    matches!(s, Source::Note | Source::Btfly | Source::Swarm)
}
fn context(line: &str, pos: usize, end: usize) -> (&str, &str, &str) {
    let a = line[..pos]
        .char_indices()
        .rev()
        .nth(48)
        .map_or(0, |(i, c)| i + c.len_utf8());
    let b = line[end..]
        .char_indices()
        .nth(80)
        .map_or(line.len(), |(i, _)| end + i);
    (&line[a..pos], &line[pos..end], &line[end..b])
}
impl Archive {
    pub fn search_logs(&self, c: &str, t: &str, query: Query) -> Result<Value> {
        require(
            !query.text.trim().is_empty()
                && query.text.chars().count() <= 128
                && !query.text.chars().any(char::is_control)
                && query.source.is_none_or(searchable),
            "请输入 1–128 个字符的单行关键词，来源限本地文本记录",
        )?;
        let p = self.find(c, t)?;
        let b = verified_bundle(&p, false)?;
        let bound = query.revision;
        require(
            bound <= b.records.len()
                && b.records.get(bound).map_or(&b.head, |x| &x.previous) == &query.head,
            "档案版本不匹配，请刷新后再查",
        )?;
        let cursor = query.cursor.unwrap_or(Cursor {
            rev: bound,
            line: 1,
        });
        require(
            cursor.rev <= bound && cursor.line > 0 && (cursor.rev > 0 || bound == 0),
            "搜索进度无效",
        )?;
        let needle = query.text.to_ascii_lowercase();
        let mut items = Vec::new();
        let (mut checked, mut filtered, mut unavailable, mut bytes) =
            (0usize, 0usize, 0usize, 0u64);
        let mut next = None;
        let mut index = self.search.lock().map_err(|_| "请重新连接档案后台")?;
        'records: for r in b.records[..cursor.rev].iter().rev() {
            let rev = r.revision as usize;
            if checked >= 24 || bytes >= 4 * 1024 * 1024 {
                next = Some(Cursor { rev, line: 1 });
                break;
            }
            if !searchable(r.source)
                || query.source.is_some_and(|s| s != r.source)
                || matches!(
                    r.annotation,
                    Some(Annotation::Withdrawal { .. } | Annotation::Unfile { .. })
                )
                || b.withdrawn(r.revision)
            {
                continue;
            }
            checked += 1;
            // Bind to the record seal, including its preceding history. Equal
            // bytes in different runs can have different masking contexts.
            let key = b.records.get(rev).map_or(&b.head, |x| &x.previous);
            if index.excludes(key, &needle) {
                filtered += 1;
                continue;
            }
            bytes = bytes.saturating_add(r.size);
            let Ok((text, _)) = derivatives::masked(&p, &b, r) else {
                unavailable += 1;
                continue;
            };
            index.add(key.clone(), &text);
            let skip = if rev == cursor.rev {
                cursor.line - 1
            } else {
                0
            };
            let mut start = 0;
            let mut pages = None;
            let run = match &r.annotation {
                Some(Annotation::Log { span }) => Some(&span.run),
                _ => None,
            };
            for (i, line) in text.split_inclusive('\n').enumerate() {
                let offset = start;
                start += line.len();
                if i < skip {
                    continue;
                }
                let visible = line.trim_end_matches(['\n', '\r']);
                if visible == derivatives::MASKED_LINE {
                    continue;
                }
                let Some(pos) = visible.to_ascii_lowercase().find(&needle) else {
                    continue;
                };
                if items.len() == 40 {
                    next = Some(Cursor { rev, line: i + 1 });
                    break 'records;
                }
                let boundaries = pages.get_or_insert_with(|| derivatives::page_starts(&text));
                let page = boundaries.partition_point(|&(a, _)| a <= offset + pos) - 1;
                let column = text[offset.max(boundaries[page].0)..offset + pos]
                    .encode_utf16()
                    .count();
                let (before, matched, after) = context(visible, pos, pos + needle.len());
                items.push(json!({"rev":rev,"line":i+1,"page":page,"column":column,"file":r.filename,"sha256":r.sha256,
                    "run":run,"source":r.source,"time":r.saved_ms,"before":before,"matched":matched,"after":after}));
            }
        }
        Ok(
            json!({"items":items,"next":next,"checked":checked,"filtered":filtered,"unavailable":unavailable}),
        )
    }
}
