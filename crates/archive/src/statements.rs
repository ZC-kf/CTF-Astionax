//! Reconcile manual statements against deduplicated calls. Never add to usage or budgets.
use super::*;
use ccb_domain::{Basis, Charge};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Statement {
    id: String,
    source: String,
    provider: String,
    account: String,
    currency: String,
    start_ms: u64,
    end_ms: u64,
    amount: String,
    enabled: bool,
}

#[derive(Default, Serialize)]
struct Counts {
    matched_requests: usize,
    estimates: usize,
    unknown: usize,
    undated: usize,
    time_conflicts: usize,
    disputed: usize,
}
struct Line<'a> {
    statement: &'a Statement,
    saved_ms: u64,
    version: u64,
    history: Vec<Value>,
    overlap: bool,
    amount: u64,
    matched: u64,
    counts: Counts,
}
#[derive(Default)]
pub(super) struct Book<'a> {
    lines: BTreeMap<&'a str, Line<'a>>,
    index: BTreeMap<&'a str, BTreeMap<&'a str, Vec<&'a str>>>,
}
impl<'a> Book<'a> {
    pub fn push(&mut self, s: &'a Statement, at: u64) -> Result<()> {
        require(
            [&s.id, &s.provider, &s.account].iter().all(|v| {
                valid_id(v)
                    && ![
                        "sk-", "sk_", "ghp_", "bearer", "api_key", "apikey", "eyj", "akia",
                    ]
                    .iter()
                    .any(|p| v.starts_with(p))
            }),
            "只可填写账单、账户和服务商的短别名",
        )?;
        require(
            matches!(s.source.as_str(), "vendor" | "organization" | "harness")
                && s.currency.len() == 3
                && s.currency.bytes().all(|b| b.is_ascii_uppercase()),
            "来源或币种不合法",
        )?;
        require(
            s.start_ms > 0 && s.start_ms < s.end_ms && s.end_ms <= at,
            "账期结束时间须晚于开始时间，不能在未来",
        )?;
        require(
            s.amount.len() <= 24 && !s.amount.ends_with('.'),
            "请输入非负金额，最多六位小数",
        )?;
        let amount = ledger::decimal(&s.amount)?;
        let mut version = 1;
        let mut history = Vec::new();
        if let Some(old) = self.lines.remove(s.id.as_str()) {
            let prev = old.statement;
            require(
                (
                    &prev.source,
                    &prev.provider,
                    &prev.account,
                    &prev.currency,
                    prev.start_ms,
                    prev.end_ms,
                ) == (
                    &s.source,
                    &s.provider,
                    &s.account,
                    &s.currency,
                    s.start_ms,
                    s.end_ms,
                ),
                "账期和来源不可改动，请撤回原记录后另行登记",
            )?;
            require(
                prev.enabled
                    && (if s.enabled {
                        amount != old.amount
                    } else {
                        amount == old.amount
                    }),
                "已撤回、金额未变化或撤回时金额不符",
            )?;
            version = old.version + 1;
            history = old.history;
            history
                .push(json!({"version":old.version,"saved_ms":old.saved_ms,"amount":prev.amount}));
        } else {
            require(s.enabled, "无可撤回的汇总账单")?;
        }
        self.lines.insert(
            &s.id,
            Line {
                statement: s,
                saved_ms: at,
                version,
                history,
                amount,
                matched: 0,
                overlap: false,
                counts: Counts::default(),
            },
        );
        Ok(())
    }
    pub fn prepare(&mut self) {
        let mut by_currency = BTreeMap::new();
        for (&id, line) in &self.lines {
            let s = line.statement;
            if !s.enabled {
                continue;
            }
            self.index
                .entry(&s.provider)
                .or_default()
                .entry(&s.account)
                .or_default()
                .push(id);
            by_currency
                .entry((&s.provider, &s.account, &s.currency))
                .or_insert_with(Vec::new)
                .push((s.start_ms, s.end_ms, id));
        }
        for ranges in by_currency.values_mut() {
            ranges.sort_unstable();
            let mut max_end = 0;
            let mut prior = None;
            for &(start, end, id) in ranges.iter() {
                if start < max_end {
                    if let Some(previous) = prior.and_then(|k: &str| self.lines.get_mut(k)) {
                        previous.overlap = true
                    }
                    if let Some(line) = self.lines.get_mut(id) {
                        line.overlap = true
                    }
                }
                if end > max_end {
                    max_end = end;
                    prior = Some(id)
                }
            }
        }
    }
    pub fn observe(
        &mut self,
        provider: &str,
        account: &str,
        times: &BTreeSet<u64>,
        cost: Option<&Charge>,
        priced: Option<&str>,
        disputed: bool,
    ) -> Result<()> {
        let Some(ids) = self.index.get(provider).and_then(|a| a.get(account)) else {
            return Ok(());
        };
        for id in ids {
            let row = self.lines.get_mut(id).ok_or("账单索引异常")?;
            let s = row.statement;
            let n = &mut row.counts;
            if !disputed
                && cost
                    .map(|v| v.currency.as_str())
                    .or(priced)
                    .is_some_and(|v| v != s.currency)
            {
                continue;
            }
            if !times.is_empty() && times.range(s.start_ms..s.end_ms).next().is_none() {
                continue;
            }
            if disputed {
                n.disputed += 1;
                continue;
            }
            if times.is_empty() {
                n.undated += 1;
                continue;
            }
            if times.len() > 1 {
                n.time_conflicts += 1;
                continue;
            }
            match cost {
                Some(v) if v.basis == Basis::Actual => {
                    row.matched = row.matched.checked_add(v.micros).ok_or("实付金额过大")?;
                    n.matched_requests += 1;
                }
                None if priced.is_none() => n.unknown += 1,
                _ => n.estimates += 1,
            }
        }
        Ok(())
    }
    pub fn apply(self, output: &mut Value) {
        if self.lines.is_empty() {
            return;
        }
        let unstructured = output["unstructured"].as_u64().unwrap_or_default();
        let money = |v: u64| format!("{}.{:06}", v / 1000000, v % 1000000);
        output["statements"] = Value::Array(
            self.lines
                .into_values()
                .map(|r| {
                    let mut v = json!(r.counts);
                    let n = r.counts;
                    let disputed = r.overlap
                        || unstructured > 0
                        || n.estimates + n.unknown + n.undated + n.time_conflicts + n.disputed > 0;
                    let active = r.statement.enabled;
                    let state = if !active {
                        "withdrawn"
                    } else if disputed {
                        "pending"
                    } else if r.amount > r.matched {
                        "unallocated"
                    } else if r.amount < r.matched {
                        "excess"
                    } else {
                        "matched"
                    };
                    let delta = format!(
                        "{}{}",
                        if r.amount < r.matched { "-" } else { "" },
                        money(r.amount.abs_diff(r.matched))
                    );
                    v["statement"] = json!(r.statement);
                    v["version"] = json!(r.version);
                    v["history"] = Value::Array(r.history);
                    v["saved_ms"] = json!(r.saved_ms);
                    v["status"] = json!(state);
                    v["overlap"] = json!(r.overlap);
                    v["unstructured"] = json!(unstructured);
                    v["matched_amount"] = json!(active.then(|| money(r.matched)));
                    v["difference"] = json!(active.then_some(delta));
                    v
                })
                .collect(),
        );
    }
}
