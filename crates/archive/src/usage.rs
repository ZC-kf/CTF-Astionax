use super::*;
use ccb_domain::{Basis, Charge, PriceVersion, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn parse_file(path: &Path) -> Result<Annotation> {
    use std::io::Read;
    local(path)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_METADATA + 1)
        .read_to_end(&mut bytes)?;
    require(bytes.len() as u64 <= MAX_METADATA, "用量原件超过 16 MiB")?;
    let raw = std::str::from_utf8(&bytes).map_err(|_| "请使用 UTF-8 格式的用量文件")?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let validate = |e: &Usage, i: usize| {
        require(
            e.valid(),
            &format!("第 {i} 条用量的别名、请求 ID、币种、价格或 Token 合计无效"),
        )
    };
    if raw.trim_start().starts_with('[') {
        let entries: Vec<Usage> = serde_json::from_str(raw)
            .map_err(|e| format!("用量数组格式错误，第 {} 行第 {} 列", e.line(), e.column()))?;
        require(
            (1..=500).contains(&entries.len()),
            "单次请登记 1 至 500 条同题用量",
        )?;
        for (i, e) in entries.iter().enumerate() {
            validate(e, i + 1)?;
        }
        return Ok(Annotation::UsageBatch { entries });
    }
    if let Ok(entry) = serde_json::from_str::<Usage>(raw) {
        validate(&entry, 1)?;
        return Ok(Annotation::Usage { entry });
    }
    let mut entries = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        require(entries.len() < 500, "单次请登记 1 至 500 条同题用量")?;
        let entry: Usage = serde_json::from_str(line).map_err(|_| {
            format!(
                "第 {} 行格式无效，请检查单条 JSON、数组或每行一条的 JSONL",
                i + 1
            )
        })?;
        validate(&entry, i + 1)?;
        entries.push(entry)
    }
    require(!entries.is_empty(), "空用量文件")?;
    Ok(Annotation::UsageBatch { entries })
}
pub(super) fn check_entry(path: &Path, r: &Record) -> Result<()> {
    if let Some(a @ (Annotation::Usage { .. } | Annotation::UsageBatch { .. })) = &r.annotation {
        require(&parse_file(path)? == a, "用量记录与原件不一致")?;
    }
    Ok(())
}

#[derive(Default, Serialize)]
struct TokenParts {
    requests: usize,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
}
#[derive(Default, Serialize)]
struct Totals {
    requests: usize,
    tokens: Option<u64>,
    actual_micros: BTreeMap<String, u64>,
    estimated_micros: BTreeMap<String, u64>,
    #[serde(skip)]
    precise: BTreeMap<String, u128>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    estimated_exact: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    price_versions: BTreeMap<String, usize>,
    unknown_cost: usize,
    unstructured: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_parts: Option<TokenParts>,
}
pub(super) fn display_amount(
    v: &Value,
    field: &str,
    currency: &str,
    value: &Value,
) -> Option<String> {
    if field == "estimated_micros"
        && let Some(n) = v["estimated_exact"][currency].as_str()
    {
        return Some(n.to_owned());
    }
    value.as_u64().map(|n| amount(u128::from(n) * MICRO))
}
const MICRO: u128 = 1_000_000;
fn amount(n: u128) -> String {
    let unit = MICRO * MICRO;
    let mut out = format!("{}.{:012}", n / unit, n % unit);
    for _ in 0..6 {
        if out.ends_with('0') {
            out.pop();
        } else {
            break;
        }
    }
    out
}
impl Totals {
    fn estimate(&mut self, currency: &str, n: u128, priced: bool) -> Result<()> {
        let exact = self.precise.entry(currency.into()).or_default();
        *exact = exact.checked_add(n).ok_or("估算合计超出上限")?;
        require(*exact <= u128::from(u64::MAX) * MICRO, "估算合计超出上限")?;
        self.estimated_micros
            .insert(currency.into(), ((*exact + MICRO / 2) / MICRO) as u64);
        if priced || self.estimated_exact.contains_key(currency) {
            self.estimated_exact.insert(currency.into(), amount(*exact));
        }
        Ok(())
    }
    fn add(
        &mut self,
        tokens: u64,
        cost: Option<&Charge>,
        parts: Option<&[u64; 5]>,
        price: Option<(&PriceVersion, u128)>,
    ) -> Result<()> {
        self.requests += 1;
        self.tokens = Some(
            self.tokens
                .unwrap_or(0)
                .checked_add(tokens)
                .ok_or("Token 合计超出上限")?,
        );
        if let Some([input, output, read, write, reasoning]) = parts {
            // The checked sum above bounds each disjoint subset.
            let entry = self.token_parts.get_or_insert_default();
            entry.requests += 1;
            entry.input += input;
            entry.output += output;
            entry.cache_read += read;
            entry.cache_write += write;
            entry.reasoning += reasoning;
        }
        if let Some(cost) = cost {
            match cost.basis {
                Basis::Actual => {
                    let n = self.actual_micros.entry(cost.currency.clone()).or_default();
                    *n = n.checked_add(cost.micros).ok_or("费用合计超出上限")?;
                }
                Basis::Estimated => {
                    self.estimate(&cost.currency, u128::from(cost.micros) * MICRO, false)?
                }
            }
        } else if let Some((rate, n)) = price {
            self.estimate(&rate.currency, n, true)?;
            *self.price_versions.entry(rate.version.clone()).or_default() += 1;
        } else {
            self.unknown_cost += 1;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Group {
    billed: BTreeSet<u64>,
    claims: BTreeSet<(String, String, u64)>,
    parts: BTreeSet<[u64; 5]>,
    prices: BTreeSet<PriceVersion>,
    actual: BTreeSet<Charge>,
    estimated: BTreeSet<Charge>,
}
impl Archive {
    pub fn usage(
        &self,
        c: &str,
        t: &str,
        input: &Path,
        key: &str,
        expected: u64,
    ) -> Result<Record> {
        let source = work_path(input)?;
        require(
            !source.starts_with(&self.root) && source.is_file(),
            "请选择工作区之外的本地用量记录",
        )?;
        self.annotate(c, t, parse_file(&source)?, input, key, expected)
    }
    // Only a provider/account/request tuple can identify a final, attributable call.
    // Retain the observations on disk even when their attribution is disputed.
    pub fn usage_summary(&self, c: &str) -> Result<Value> {
        require(
            valid_id(c) && self.base(c).join("contest.json").is_file(),
            "赛事不存在",
        )?;
        let ledger = ledger::read(&self.base(c))?;
        let mut v = grouped(
            c,
            Some(ledger.statements()?),
            self.contest_paths(c)?
                .into_iter()
                .map(|p| verified_bundle(&p, true)),
        )?;
        let mut budgets = Vec::new();

        let incomplete =
            v["unknown_cost"] != 0 || v["unstructured"] != 0 || v["conflicts"] != json!([]);
        for (currency, limit) in ledger::billing(ledger, &mut v)? {
            let actual = v["actual_micros"][&currency]
                .as_u64()
                .map(|n| u128::from(n) * MICRO);
            let estimated = if let Some(n) = v["estimated_exact"][&currency].as_str() {
                let (whole, frac) = n.split_once('.').ok_or("估算格式无效")?;
                Some(format!("{whole}{frac:0<12}").parse::<u128>()?)
            } else {
                v["estimated_micros"][&currency]
                    .as_u64()
                    .map(|n| u128::from(n) * MICRO)
            };
            let limit = u128::from(limit) * MICRO;
            let combined = actual.unwrap_or_default() + estimated.unwrap_or_default();
            let status = if actual.is_none() && estimated.is_none() {
                "unknown"
            } else if actual.is_some_and(|a| a >= limit) {
                "reached"
            } else if combined >= limit {
                "projected"
            } else {
                "below"
            };
            let remaining = (status != "unknown").then(|| amount(limit.saturating_sub(combined)));
            budgets.push(json!({"currency":currency,"limit":amount(limit),"actual":actual.map(amount),
            "estimated":estimated.map(amount),"remaining":remaining,"status":status,"incomplete":incomplete}));
        }
        v["budgets"] = json!(budgets);
        Ok(v)
    }
}

pub(super) fn summarize(c: &str, items: impl IntoIterator<Item = Result<Bundle>>) -> Result<Value> {
    // Keep the version-1 contest export's verified JSON shape stable.
    grouped(c, None, items)
}
fn grouped(
    c: &str,
    mut book: Option<statements::Book<'_>>,
    items: impl IntoIterator<Item = Result<Bundle>>,
) -> Result<Value> {
    let detailed = book.is_some();
    let mut breakdown = BTreeMap::<(String, String, String, String), Totals>::new();
    let mut groups = BTreeMap::new();
    let mut rates = BTreeMap::new();
    let mut tasks: BTreeMap<String, Totals> = BTreeMap::new();
    let mut total = Totals::default();
    let mut conflicts = vec![];
    let mut observations = 0usize;
    for item in items {
        let b = item?;
        let id = b.task.id;
        let task = tasks.entry(id.clone()).or_default();
        for r in b.records {
            if r.source != Source::Usage {
                continue;
            }
            let entries = match r.annotation {
                Some(Annotation::Usage { entry }) => vec![entry],
                Some(Annotation::UsageBatch { entries }) => entries,
                _ => {
                    total.unstructured += 1;
                    task.unstructured += 1;
                    continue;
                }
            };
            for entry in entries {
                observations += 1;
                if let Some(p) = &entry.price {
                    rates
                        .entry((
                            entry.provider.clone(),
                            entry.account.clone(),
                            entry.model.clone(),
                            p.version.clone(),
                        ))
                        .or_insert_with(BTreeSet::new)
                        .insert(p.clone());
                }
                let key = (entry.provider, entry.account, entry.request_id);
                let group = groups.entry(key).or_insert_with(Group::default);
                if let Some(t) = entry.billed_ms {
                    group.billed.insert(t);
                }
                group.claims.insert((id.clone(), entry.model, entry.tokens));
                if let Some(detail) = entry.token_detail {
                    group.parts.insert(
                        detail
                            .normalized(entry.tokens)
                            .ok_or("Token 互斥分项与总量不符")?,
                    );
                }
                if let Some(price) = entry.price {
                    group.prices.insert(price);
                }
                if let Some(cost) = entry.cost {
                    match cost.basis {
                        Basis::Actual => group.actual.insert(cost),
                        Basis::Estimated => group.estimated.insert(cost),
                    };
                }
            }
        }
    }
    for ((provider, account, request_id), g) in groups {
        let costs = if g.actual.is_empty() {
            &g.estimated
        } else {
            &g.actual
        };
        let mismatch = g.claims.first().is_some_and(|(_, model, _)| {
            g.prices.iter().any(|p| {
                rates
                    .get(&(
                        provider.clone(),
                        account.clone(),
                        model.clone(),
                        p.version.clone(),
                    ))
                    .is_some_and(|s| s.len() > 1)
            })
        });
        let price_conflict = costs.is_empty() && (g.prices.len() > 1 || mismatch);
        let disputed =
            g.claims.len() != 1 || costs.len() > 1 || g.parts.len() > 1 || price_conflict;
        if let Some(b) = &mut book {
            b.observe(
                &provider,
                &account,
                &g.billed,
                costs.first(),
                g.prices.first().map(|p| p.currency.as_str()),
                disputed,
            )?;
        }
        if disputed {
            conflicts.push(json!({"provider":provider,"account":account,"request_id":request_id,
                    "claims":g.claims.iter().map(|(task,model,tokens)|json!({"task":task,"model":model,"tokens":tokens})).collect::<Vec<_>>(),
                    "costs":costs}));
            if price_conflict {
                let conflict = conflicts.last_mut().ok_or("冲突记录缺失")?;
                conflict["prices"] = json!(g.prices);
                conflict["reason"] = json!(if mismatch {
                    "price-version-mismatch"
                } else {
                    "multiple-prices"
                });
            }
            if g.parts.len() > 1 {
                conflicts.last_mut().ok_or("冲突记录缺失")?["token_parts"] = json!(g.parts);
            }
            continue;
        }
        let price = if let Some(p) = g.prices.first().filter(|_| costs.is_empty()) {
            Some((
                p,
                p.trillionths(g.parts.first().ok_or("计价缺少分项")?)
                    .ok_or("计价无效")?,
            ))
        } else {
            None
        };
        let parts = if detailed { g.parts.first() } else { None };
        let (task, model, tokens) = g.claims.first().ok_or("用量归属为空")?;
        if detailed {
            breakdown
                .entry((provider, account, model.clone(), task.clone()))
                .or_default()
                .add(*tokens, costs.first(), parts, price)?;
        }
        tasks
            .get_mut(task)
            .ok_or("题目缺失")?
            .add(*tokens, costs.first(), parts, price)?;
        total.add(*tokens, costs.first(), parts, price)?;
    }
    let mut output = serde_json::to_value(total)?;
    if detailed {
        output["breakdown"] =
            json!(breakdown.into_iter().map(|((provider,account,model,task),totals)|
            json!({"provider":provider,"account":account,"model":model,"task":task,"totals":totals})
        ).collect::<Vec<_>>());
    }
    if detailed && !rates.is_empty() {
        output["rates"]=json!(rates.into_iter().map(|((provider,account,model,version),prices)|
            json!({"provider":provider,"account":account,"model":model,"version":version,"prices":prices,"conflict":prices.len()>1})
        ).collect::<Vec<_>>());
    }
    if let Some(b) = book {
        b.apply(&mut output);
    }
    output["contest"] = json!(c);
    output["observations"] = json!(observations);
    output["coverage"] = json!("local-final-observations-only");
    output["tasks"] = json!(tasks);
    output["conflicts"] = json!(conflicts);
    Ok(output)
}
