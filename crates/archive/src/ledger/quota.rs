//! Manually observed concurrent quotas. Keep ingestion and observation times separate.
use super::*;
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Quota {
    wallet: String,
    window: String,
    // A required field. A missing or malformed reading must never silently close a window.
    #[serde(deserialize_with = "required_reading")]
    reading: Option<Reading>,
}
fn required_reading<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Reading>, D::Error> {
    Option::<Reading>::deserialize(d)
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Reading {
    observed_ms: u64,
    reset_ms: Option<u64>,
    unit: String,
    remaining: String,
    limit: Option<String>,
    valid_minutes: u64,
}

fn count(s: &str) -> Result<u64> {
    require(
        !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()),
        "配额必须是非负整数",
    )?;
    s.parse().map_err(|_| "配额超出整数范围".into())
}

impl Reading {
    fn validate(&self, saved: u64) -> Result<()> {
        require(
            (1..=saved).contains(&self.observed_ms)
                && self
                    .reset_ms
                    .is_none_or(|t| t > self.observed_ms && t <= 253402300799999),
            "观测时间不能在未来，重置时间需晚于观测时间",
        )?;
        require(
            (1..=1440).contains(&self.valid_minutes)
                && matches!(self.unit.as_str(), "requests" | "tokens" | "credits"),
            "请使用有效的配额单位和 1 至 1440 分钟有效期",
        )?;
        let n = count(&self.remaining)?;
        if let Some(limit) = &self.limit {
            let total = count(limit)?;
            require(total > 0 && n <= total, "配额总量必须为正且不小于剩余额度")?;
        }
        Ok(())
    }

    fn summary(&self, at: u64) -> Value {
        let expires = self
            .observed_ms
            .saturating_add(self.valid_minutes * 60000)
            .min(self.reset_ms.unwrap_or(u64::MAX));
        let state = if self.observed_ms > at {
            "future"
        } else if self.reset_ms.is_some_and(|r| at >= r) {
            "reset"
        } else if at >= expires {
            "expired"
        } else if self.limit.is_none() {
            "unknown"
        } else {
            "fresh"
        };
        let low = if state == "fresh" {
            self.limit.as_deref().and_then(|v| {
                Some(u128::from(count(&self.remaining).ok()?) * 10 < u128::from(count(v).ok()?))
            })
        } else {
            None
        };
        let mut row = json!(self);
        row["state"] = json!(state);
        row["expires_ms"] = json!(expires);
        row["low"] = json!(low);
        row
    }
}

#[derive(Default)]
struct Slot<'a> {
    latest: Option<&'a Reading>,
    saved: u64,
    late_count: u64,
}
#[derive(Default)]
pub(super) struct Windows<'a>(BTreeMap<(&'a str, &'a str), Slot<'a>>);
impl<'a> Windows<'a> {
    pub(super) fn push(
        &mut self,
        q: &'a Quota,
        saved: u64,
        wallets: &BTreeSet<&str>,
    ) -> Result<()> {
        require(wallets.contains(q.wallet.as_str()), "请先登记所属钱包")?;
        require(
            valid_id(&q.window) && !q.window.starts_with("sk-"),
            "窗口请填写短别名，不要填写凭据",
        )?;
        let slot = self.0.entry((&q.wallet, &q.window)).or_default();
        let Some(r) = &q.reading else {
            require(slot.latest.is_some(), "窗口尚未登记或已停用")?;
            slot.latest = None;
            slot.saved = saved;
            slot.late_count = 0;
            return Ok(());
        };
        r.validate(saved)?;
        let prior = slot.latest.map_or(slot.saved, |p| p.observed_ms);
        if r.observed_ms < prior || (slot.latest.is_none() && r.observed_ms == prior) {
            slot.late_count += 1;
            return Ok(());
        }
        if let Some(old) = slot.latest {
            require(
                old.unit == r.unit,
                "同一窗口不能切换单位，请使用另一个窗口别名",
            )?;
            require(
                r.observed_ms != prior || r == old,
                "同一观测时刻已有不同读数，请核对原始时间",
            )?;
        }
        slot.latest = Some(r);
        slot.saved = saved;
        Ok(())
    }
    pub(super) fn rows(&self, at: u64) -> Vec<Value> {
        self.0
            .iter()
            .filter_map(|(&(wallet, window), slot)| {
                let mut row = slot.latest?.summary(at);
                row["wallet"] = json!(wallet);
                row["window"] = json!(window);
                row["saved_ms"] = json!(slot.saved);
                row["late_count"] = json!(slot.late_count);
                Some(row)
            })
            .collect()
    }
}

impl Archive {
    pub fn quota(&self, c: &str, data: &str, key: &str, expected: u64) -> Result<Value> {
        require(data.len() <= 1536, "配额字段过长")?;
        let q: Quota =
            serde_json::from_str(data).map_err(|_| "配额字段不合法，请仅填写窗口读数")?;
        self.event(c, key, expected, Action::Quota(q))
    }
}

#[test]
fn quota_boundaries() {
    let mut r = Reading {
        observed_ms: 1000,
        reset_ms: Some(2000),
        unit: "tokens".into(),
        remaining: "0".into(),
        limit: Some("300".into()),
        valid_minutes: 1,
    };
    assert_eq!(r.summary(999)["state"], "future");
    assert_eq!(r.summary(1000)["low"], true);
    assert_eq!(r.summary(1999)["low"], true);
    assert_eq!(r.summary(2000)["state"], "reset");
    assert!(r.summary(2000)["low"].is_null());
    r.reset_ms = None;
    assert_eq!(r.summary(60999)["low"], true);
    assert_eq!(r.summary(61000)["state"], "expired");
    assert!(r.summary(61000)["low"].is_null());
    assert!(serde_json::from_str::<Quota>(r#"{"wallet":"pool","window":"day"}"#).is_err());
}
