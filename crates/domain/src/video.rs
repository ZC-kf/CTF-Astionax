use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub index: usize,
    pub file: String,
    pub start_us: u64,
    pub end_us: u64,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VideoReference {
    pub session: String,
    pub start_sha256: String,
    pub from_us: u64,
    pub to_us: u64,
    pub parts: Vec<Segment>,
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn stamp(us: u64) -> String {
    let seconds = us / 1_000_000;
    let mut value = format!(
        "{:02}:{:02}:{:02}.{:06}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        us % 1_000_000
    );
    if value.ends_with("000") {
        value.truncate(value.len() - 3)
    }
    value
}
impl VideoReference {
    pub fn valid(&self) -> bool {
        let Some((time, id)) = self
            .session
            .strip_prefix("CCB-recording-")
            .and_then(|s| s.split_once('-'))
        else {
            return false;
        };
        if !(1..=20).contains(&time.len())
            || !time.bytes().all(|b| b.is_ascii_digit())
            || !(1..=16).contains(&id.len())
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || !digest(&self.start_sha256)
            || self.from_us >= self.to_us
            || self.to_us > 172_800_000_000
            || self.parts.is_empty()
            || self.parts.len() > 32
        {
            return false;
        }
        let mut cursor = self.from_us;
        for (i, p) in self.parts.iter().enumerate() {
            if p.index > 999999
                || p.file != format!("segment-{:06}.mkv", p.index)
                || p.size == 0
                || !digest(&p.sha256)
                || p.start_us >= p.end_us
                || p.end_us > 172_800_000_000
                || p.start_us > cursor
                || p.end_us <= cursor
                || cursor >= self.to_us
                || (i > 0 && (p.index != self.parts[i - 1].index + 1 || p.start_us != cursor))
            {
                return false;
            }
            cursor = p.end_us;
        }
        cursor >= self.to_us
    }
    pub fn range(&self) -> String {
        format!("{}–{}", stamp(self.from_us), stamp(self.to_us))
    }
    pub fn positions(&self) -> impl Iterator<Item = (&str, String)> {
        self.parts.iter().map(|p| {
            (
                p.file.as_str(),
                format!(
                    "{}–{}",
                    stamp(self.from_us.saturating_sub(p.start_us)),
                    stamp(self.to_us.min(p.end_us).saturating_sub(p.start_us))
                ),
            )
        })
    }
    pub fn label(&self) -> String {
        let mut text = format!("录像定位 · {} · {}", self.session, self.range());
        for (file, range) in self.positions() {
            let _ = write!(text, "　{file} {range}");
        }
        text
    }
}
