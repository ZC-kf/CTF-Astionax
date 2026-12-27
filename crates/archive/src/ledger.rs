//! Contest lifecycle and manual wallet observations. A wallet is an alias, never a credential.
use super::*;
mod quota;
use quota::{Quota, Windows};
fn no(v: &bool) -> bool {
    !*v
}
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Wallet {
    #[serde(default, skip_serializing_if = "no")]
    windows_only: bool,
    wallet: String,
    aliases: BTreeSet<String>,
    currency: String,
    amount_micros: Option<u64>,
    remaining: Option<u64>,
    limit: Option<u64>,
    valid_minutes: u64,
}
pub(super) fn decimal(s: &str) -> Result<u64> {
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    require(
        !whole.is_empty()
            && frac.len() <= 6
            && whole
                .bytes()
                .chain(frac.bytes())
                .all(|b| b.is_ascii_digit()),
        "金额必须是非负十进制数，最多六位小数",
    )?;
    Ok(format!("{whole}{frac:0<6}").parse()?)
}
fn quantity(s: &str) -> Result<Option<u64>> {
    if s == "-" {
        return Ok(None);
    }
    Ok(Some(s.parse()?))
}
/// 平台地址只做拼接：http(s)、主机名或地址、可选端口与路径前缀。拒绝凭据、查询串与片段。
pub(super) fn platform_url(s: &str) -> bool {
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    if rest.is_empty() || rest.len() > 500 || rest.contains(['@', '?', '#', ' ', '\t']) {
        return false;
    }
    if rest.chars().any(char::is_control) {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((h, p)) => {
            if !p.parse::<u16>().is_ok_and(|n| n > 0) {
                return false;
            }
            h
        }
        None => authority,
    };
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
pub(super) fn bridge_path_ok(s: &str) -> bool {
    let p = Path::new(s);
    s.len() <= 512
        && !s.chars().any(char::is_control)
        && p.is_absolute()
        && p.components().next().is_some_and(|c| {
            matches!(c, std::path::Component::Prefix(d) if matches!(d.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        })
}
impl Wallet {
    fn validate(&self) -> Result<()> {
        require(
            valid_id(&self.wallet)
                && !self.aliases.is_empty()
                && self.aliases.len() <= 32
                && self
                    .aliases
                    .iter()
                    .all(|v| valid_id(v) && !v.starts_with("sk-"))
                && !self.wallet.starts_with("sk-"),
            "请填写钱包与接口的短别名，不要填密钥",
        )?;
        require(
            (1..=1440).contains(&self.valid_minutes),
            "余额有效期为 1 至 1440 分钟",
        )?;
        require(
            self.currency.len() == 3 && self.currency.bytes().all(|b| b.is_ascii_uppercase()),
            "币种需为三位大写代号",
        )?;
        require(
            self.windows_only != (self.amount_micros.is_some() || self.remaining.is_some()),
            "现金或剩余配额至少填写一项",
        )?;
        if let Some(n) = self.limit {
            require(
                n > 0 && self.remaining.is_some_and(|v| v <= n),
                "配额总量必须为正且不小于剩余额度",
            )?
        }
        Ok(())
    }
    fn summary(&self, saved: u64, at: u64) -> Value {
        let expires = saved.saturating_add(self.valid_minutes * 60_000);
        let fresh = saved <= at && at < expires;
        let low_cash = self
            .amount_micros
            .filter(|_| fresh && self.currency == "CNY")
            .map(|n| n < 5_000_000);
        let low_quota = self
            .remaining
            .zip(self.limit)
            .filter(|_| fresh)
            .map(|(n, total)| n as u128 * 10 < total as u128);
        json!({"wallet":self.wallet,"windows_only":self.windows_only,"windows":[],"aliases":self.aliases,"currency":self.currency,
            "amount":self.amount_micros.map(|n|format!("{}.{:06}",n/1000000,n%1000000)),
            "remaining":self.remaining.map(|v|v.to_string()),"limit":self.limit.map(|v|v.to_string()),
            "low_cash":low_cash,"low_quota":low_quota,"observed_ms":saved,"expires_ms":expires,"fresh":fresh,"source":"manual"})
    }
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Equipment {
    id: String,
    kind: String,
    label: String,
    owner: String,
    location: String,
    state: String,
    note: String,
}
impl Equipment {
    fn validate(&self) -> Result<()> {
        require(
            valid_id(&self.id)
                && matches!(self.kind.as_str(), "screen" | "camera" | "venue" | "other")
                && matches!(self.state.as_str(), "pending" | "checked" | "gap")
                && [&self.label, &self.owner, &self.location, &self.note]
                    .into_iter()
                    .all(|v| title_ok(v) && v.chars().count() <= 160),
            "设备信息或核验状态不合法",
        )
    }
}
// Offline billing labels. Never store a request URL, credential or arbitrary headers.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Profile {
    alias: String,
    vendor: String,
    product: String,
    protocol: String,
    provider: String,
    account: String,
    model: String,
    enabled: bool,
}
impl Profile {
    fn validate(&self) -> Result<()> {
        let safe = |s: &str| {
            let low = s.to_ascii_lowercase();
            ![
                "sk-",
                "sk_",
                "bearer",
                "ghp_",
                "github_pat_",
                "xoxb-",
                "eyj",
                "akia",
                "api_key",
                "apikey",
            ]
            .iter()
            .any(|prefix| low.starts_with(prefix))
        };
        require(
            [&self.alias, &self.provider, &self.account]
                .into_iter()
                .all(|s| valid_id(s) && safe(s)),
            "接口、服务商和账户请填写短别名，不要填写密钥",
        )?;
        require(
            !self.model.is_empty()
                && self.model.len() <= 160
                && safe(&self.model)
                && !self.model.contains("://")
                && self
                    .model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b)),
            "请使用账单中的模型标识，不要填写服务地址或凭据",
        )?;
        require(
            matches!(
                self.vendor.as_str(),
                "openai"
                    | "anthropic"
                    | "deepseek"
                    | "minimax"
                    | "glm"
                    | "openrouter"
                    | "custom"
                    | "self-hosted"
            ) && matches!(
                self.product.as_str(),
                "cash" | "quota" | "organization" | "other"
            ) && matches!(
                self.protocol.as_str(),
                "openai-chat"
                    | "responses"
                    | "anthropic-messages"
                    | "native"
                    | "custom"
                    | "unknown"
            ),
            "服务商类型、产品或协议选项无效",
        )
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct HandoffOptions {
    #[serde(default)]
    pub auto_start_btfly: bool,
    #[serde(default)]
    pub timeout_minutes: u64,
    #[serde(default)]
    pub retry_max: u32,
    #[serde(default)]
    pub retry_backoff_seconds: u64,
}

impl HandoffOptions {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn validate(&self) -> Result<()> {
        require(
            self.timeout_minutes <= 1440
                && self.retry_max <= 5
                && self.retry_backoff_seconds <= 3600,
            "交接高级选项超出范围（超时 0–1440 分钟、重试 0–5 次、退避 0–3600 秒）",
        )
    }
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Action {
    Equipment(Equipment),
    Start,
    StartAt {
        at_ms: u64,
    },
    End,
    Wallet(Wallet),
    Profile(Profile),
    Quota(Quota),
    Statement(statements::Statement),
    Budget {
        currency: String,
        limit_micros: Option<u64>,
    },
    HandoffConfig {
        bridge: String,
        platform: String,
        auto: bool,
        #[serde(default, skip_serializing_if = "HandoffOptions::is_default")]
        options: HandoffOptions,
        /// 第 9 条：旧配置（缺此字段=0）一次性迁移为默认开启；新保存写入 2。
        #[serde(default, skip_serializing_if = "is_zero_u64")]
        defaults_version: u64,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    key: String,
    saved_ms: u64,
    action: Action,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    head: String,
    events: Vec<Event>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    previous: String,
    event: Event,
    sha256: String,
}

impl Journal {
    fn validate(&self) -> Result<(Windows<'_>, statements::Book<'_>)> {
        let mut book = statements::Book::default();
        let mut windows = Windows::default();
        let mut wallets = BTreeSet::new();
        let mut started = false;
        let mut ended = false;
        let mut keys = BTreeSet::new();
        let mut last = 0;
        for e in &self.events {
            require(
                valid_id(&e.key) && keys.insert(&e.key) && e.saved_ms >= last,
                "事件编号或时间顺序异常",
            )?;
            match &e.action {
                Action::Start if !started => started = true,
                Action::StartAt { at_ms }
                    if !started && (946_684_800_000..=4_102_444_800_000).contains(at_ms) =>
                {
                    started = true
                }
                Action::End if started && !ended => ended = true,
                Action::Wallet(w) => {
                    w.validate()?;
                    wallets.insert(w.wallet.as_str());
                }
                Action::Statement(s) => book.push(s, e.saved_ms)?,
                Action::Quota(q) => windows.push(q, e.saved_ms, &wallets)?,
                Action::Profile(p) => p.validate()?,
                Action::Budget { currency, .. } => require(
                    currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_uppercase()),
                    "币种需为三位大写代号",
                )?,
                Action::Equipment(v) => v.validate()?,
                Action::HandoffConfig {
                    bridge,
                    platform,
                    options,
                    ..
                } => {
                    require(
                        platform_url(platform) && bridge_path_ok(bridge),
                        "交接配置不合法：需要 http(s) 平台地址与本机绝对目录",
                    )?;
                    options.validate()?;
                }
                _ => return Err("赛事时间状态冲突，请刷新".into()),
            }
            last = e.saved_ms;
        }
        Ok((windows, book))
    }
    pub(super) fn statements(&self) -> Result<statements::Book<'_>> {
        let (_, mut book) = self.validate()?;
        book.prepare();
        Ok(book)
    }
    // Attach current labels to already reconciled rows. Never fan out a charge
    // when several credentials or wallets share the same billing identity.
    fn link_profiles(&self, usage: &mut Value) -> Result<()> {
        let mut profiles = BTreeMap::new();
        let mut wallets = BTreeMap::new();
        for e in &self.events {
            match &e.action {
                Action::Profile(p) => {
                    profiles.insert(p.alias.as_str(), p);
                }
                Action::Wallet(w) => {
                    wallets.insert(w.wallet.as_str(), w);
                }
                _ => {}
            }
        }
        if profiles.is_empty() {
            return Ok(());
        }
        let mut index = BTreeMap::<_, Vec<&str>>::new();
        for (alias, p) in profiles {
            if p.enabled {
                index
                    .entry((p.provider.as_str(), p.account.as_str(), p.model.as_str()))
                    .or_default()
                    .push(alias);
            }
        }
        let mut linked = BTreeMap::<_, BTreeSet<_>>::new();
        for (name, w) in wallets {
            for alias in &w.aliases {
                linked.entry(alias.as_str()).or_default().insert(name);
            }
        }
        for row in usage["breakdown"].as_array_mut().ok_or("缺少账单明细")? {
            let key = (
                row["provider"].as_str().ok_or("缺少服务商")?,
                row["account"].as_str().ok_or("缺少账户")?,
                row["model"].as_str().ok_or("缺少模型")?,
            );
            let aliases = index.get(&key).map_or(&[][..], Vec::as_slice);
            let mut missing = false;
            let mut candidates = BTreeSet::new();
            for alias in aliases {
                if let Some(names) = linked.get(alias) {
                    candidates.extend(names.iter().copied());
                } else {
                    missing = true
                }
            }
            let state = if aliases.is_empty() {
                "unmatched"
            } else if candidates.len() > 1 {
                "ambiguous"
            } else if missing {
                "unbound"
            } else {
                "linked"
            };
            let wallet = candidates.first().filter(|_| state == "linked");
            row["link"] = json!({"state":state,"aliases":aliases,"wallet":wallet});
        }
        usage["profile_revision"] = json!(self.events.len());
        Ok(())
    }
    fn summarize(&self, meta: &mut Value, at: u64) -> Result<()> {
        let mut wallets = BTreeMap::new();
        let mut profiles = BTreeMap::new();
        let mut devices = BTreeMap::new();
        for e in &self.events {
            match &e.action {
                Action::Budget { .. } | Action::Quota(_) | Action::Statement(_) => (),
                Action::Profile(p) => {
                    profiles.insert(p.alias.as_str(), json!({"saved_ms":e.saved_ms,"profile":p}));
                }
                Action::Start => meta["started_ms"] = json!(e.saved_ms),
                Action::StartAt { at_ms } => meta["started_ms"] = json!(at_ms),
                Action::End => meta["ended_ms"] = json!(e.saved_ms),
                Action::Equipment(v) => {
                    let row = devices
                        .entry(v.id.as_str())
                        .or_insert((0usize, 0usize, 0u64, v));
                    row.0 += 1;
                    row.1 += usize::from(v.state == "gap");
                    row.2 = e.saved_ms;
                    row.3 = v;
                }
                Action::Wallet(w) => {
                    wallets.insert(w.wallet.as_str(), w.summary(e.saved_ms, at));
                }
                Action::HandoffConfig {
                    bridge,
                    platform,
                    auto,
                    options,
                    defaults_version,
                } => {
                    meta["handoff_config"] = json!({
                        "bridge": bridge,
                        "platform": platform,
                        "auto": auto,
                        "auto_start_btfly": options.auto_start_btfly,
                        "timeout_minutes": options.timeout_minutes,
                        "retry_max": options.retry_max,
                        "retry_backoff_seconds": options.retry_backoff_seconds,
                        "defaults_version": defaults_version,
                        "event_revision": self.events.len()
                    });
                }
            }
        }
        meta["equipment"] = json!(devices.into_values().map(|(checks,gap_reports,saved_ms,v)|
            json!({"checks":checks,"gap_reports":gap_reports,"saved_ms":saved_ms,"observation":v})
        ).collect::<Vec<_>>());
        meta["profiles"] = json!(profiles.into_values().collect::<Vec<_>>());
        meta["event_revision"] = json!(self.events.len());
        for row in self.validate()?.0.rows(at) {
            if let Some(w) = wallets.get_mut(row["wallet"].as_str().ok_or("缺少钱包")?) {
                w["windows"].as_array_mut().ok_or("缺少窗口列表")?.push(row);
            }
        }
        meta["wallets"] = json!(wallets.into_values().collect::<Vec<_>>());
        Ok(())
    }
}
pub(super) fn read(dir: &Path) -> Result<Journal> {
    let contest_digest = stream(&dir.join("contest.json"), None)?.0;
    let history = dir.join("events");
    let mut j = Journal {
        head: contest_digest,
        events: vec![],
    };
    if history.try_exists()? {
        for entry in dirs(&history)? {
            require(
                entry == history.join(format!("{:08}", j.events.len() + 1)),
                "赛事事件序号异常",
            )?;
            let s: Sealed = json(&entry.join("event.json"))?;
            require(
                s.previous == j.head
                    && digest(&serde_json::to_vec(&(&s.previous, &s.event))?) == s.sha256,
                "赛事事件归属或摘要错误",
            )?;
            j.head = s.sha256;
            j.events.push(s.event);
        }
    }
    j.validate()?;
    Ok(j)
}
pub(super) fn summary(dir: &Path) -> Result<Value> {
    let mut meta: Value = json(&dir.join("contest.json"))?;
    read(dir)?.summarize(&mut meta, now())?;
    Ok(meta)
}
pub(super) fn quota_rows(dir: &Path, at: u64) -> Result<Vec<Value>> {
    Ok(read(dir)?.validate()?.0.rows(at))
}
pub(super) fn billing(ledger: Journal, usage: &mut Value) -> Result<BTreeMap<String, u64>> {
    let mut limits = BTreeMap::new();
    ledger.link_profiles(usage)?;
    for e in ledger.events {
        if let Action::Budget {
            currency,
            limit_micros,
        } = e.action
        {
            if let Some(limit) = limit_micros {
                limits.insert(currency, limit);
            } else {
                limits.remove(&currency);
            }
        }
    }
    Ok(limits)
}
pub(super) fn snapshot(dir: &Path) -> Result<Value> {
    Ok(json!(read(dir)?))
}
impl Archive {
    fn event(&self, c: &str, key: &str, expected: u64, action: Action) -> Result<Value> {
        require(valid_id(c) && valid_id(key), "无效赛事或操作编号")?;
        let base = self.base(c);
        let meta: Value = json(&base.join("contest.json"))?;
        require(
            meta["id"] == c
                && meta["workspace"] == json!(self.workspace_id())
                && meta["schema"] == SCHEMA,
            "赛事身份不匹配",
        )?;
        let mut j = read(&base)?;
        if let Some((n, prior)) = j.events.iter().enumerate().find(|(_, v)| v.key == key) {
            require(
                prior.action == action && expected == n as u64,
                "CONFLICT 赛事同键不同请求",
            )?;
            return Ok(json!({"revision":n+1,"saved_ms":prior.saved_ms}));
        }
        require(expected == j.events.len() as u64, "STALE 赛事已更新")?;
        let saved_ms = now();
        j.events.push(Event {
            action,
            saved_ms,
            key: key.to_owned(),
        });
        j.validate()?;
        let event = j.events.pop().ok_or("缺失事件")?;
        let sha256 = digest(&serde_json::to_vec(&(&j.head, &event))?);
        let history = base.join("events");
        fs::create_dir_all(&history)?;
        let stage = self.new_stage()?;
        store_json(
            &stage.join("event.json"),
            &Sealed {
                previous: j.head,
                event,
                sha256,
            },
        )?;
        fs::rename(stage, history.join(format!("{:08}", expected + 1)))?;
        Ok(json!({"revision":expected+1,"saved_ms":saved_ms}))
    }
    pub fn equipment(&self, c: &str, fields: &[String], key: &str, expected: u64) -> Result<Value> {
        let [id, kind, label, owner, location, state, note] = fields else {
            return Err("请补全人工核验记录".into());
        };
        let observation = Equipment {
            id: id.clone(),
            kind: kind.clone(),
            label: label.clone(),
            owner: owner.clone(),
            location: location.clone(),
            state: state.clone(),
            note: note.clone(),
        };
        self.event(c, key, expected, Action::Equipment(observation))
    }
    pub fn clock(&self, c: &str, action: &str, key: &str, expected: u64) -> Result<Value> {
        self.event(
            c,
            key,
            expected,
            match action {
                "start" => Action::Start,
                "end" => Action::End,
                _ => return Err("无效计时动作".into()),
            },
        )
    }
    pub fn start_at(&self, c: &str, at_ms: u64, key: &str, expected: u64) -> Result<Value> {
        require(
            (946_684_800_000..=4_102_444_800_000).contains(&at_ms),
            "开始时间无效",
        )?;
        self.event(c, key, expected, Action::StartAt { at_ms })
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handoff_config_event(
        &self,
        c: &str,
        bridge: String,
        platform: String,
        auto: bool,
        options: HandoffOptions,
        key: &str,
        expected: u64,
    ) -> Result<Value> {
        options.validate()?;
        self.event(
            c,
            key,
            expected,
            Action::HandoffConfig {
                bridge,
                platform,
                auto,
                options,
                defaults_version: 2,
            },
        )
    }
    pub fn budget(
        &self,
        c: &str,
        currency: &str,
        amount: &str,
        key: &str,
        expected: u64,
    ) -> Result<Value> {
        let limit_micros = if amount == "-" {
            None
        } else {
            Some(decimal(amount)?)
        };
        self.event(
            c,
            key,
            expected,
            Action::Budget {
                currency: currency.into(),
                limit_micros,
            },
        )
    }
    pub fn statement(&self, c: &str, data: &str, key: &str, expected: u64) -> Result<Value> {
        require(data.len() <= 1536, "汇总账单字段过长")?;
        let item = serde_json::from_str(data).map_err(|_| "请核对账单字段，不要包含凭据或网址")?;
        self.event(c, key, expected, Action::Statement(item))
    }
    pub fn profile(&self, c: &str, data: &str, key: &str, expected: u64) -> Result<Value> {
        require(data.len() <= 2048, "接口档案字段过长")?;
        let p: Profile = serde_json::from_str(data)
            .map_err(|_| "接口档案字段不合法，只允许本地别名和已知选项")?;
        self.event(c, key, expected, Action::Profile(p))
    }
    pub fn wallet(&self, c: &str, fields: &[String], key: &str, expected: u64) -> Result<Value> {
        let [name, aliases, currency, amount, remain, total, minutes] = fields else {
            return Err("余额字段不完整".into());
        };
        let w = Wallet {
            windows_only: amount == "windows",
            wallet: name.clone(),
            aliases: aliases.split(',').map(|s| s.trim().to_owned()).collect(),
            currency: currency.clone(),
            amount_micros: if amount == "-" || amount == "windows" {
                None
            } else {
                Some(decimal(amount)?)
            },
            remaining: quantity(remain)?,
            limit: quantity(total)?,
            valid_minutes: minutes.parse()?,
        };
        self.event(c, key, expected, Action::Wallet(w))
    }
}

#[test]
fn unknown_and_expiry() {
    let w = Wallet {
        windows_only: false,
        wallet: "team".into(),
        aliases: BTreeSet::from(["api".into()]),
        currency: "CNY".into(),
        amount_micros: Some(1),
        remaining: Some(1),
        limit: None,
        valid_minutes: 1,
    };
    assert!(w.summary(100, 100)["low_quota"].is_null());
    assert_eq!(w.summary(100, 60099)["low_cash"], true);
    assert!(w.summary(100, 60100)["low_cash"].is_null());
    assert!(w.summary(100, 99)["low_cash"].is_null());
    assert_eq!(decimal("4.99").unwrap(), 4990000);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_handoff_config_event_defaults_options() {
        let raw = r#"{"head":"x","events":[{"key":"k","saved_ms":1,"action":{"handoff-config":{"bridge":"D:\\b","platform":"https://ctf.example.com","auto":true}}}]}"#;
        let journal: Journal = serde_json::from_str(raw).unwrap();
        match &journal.events[0].action {
            Action::HandoffConfig { options, auto, .. } => {
                assert!(*auto);
                assert!(options.is_default());
                assert_eq!(
                    (
                        options.timeout_minutes,
                        options.retry_max,
                        options.retry_backoff_seconds
                    ),
                    (0, 0, 0)
                );
            }
            _ => panic!("expected handoff config event"),
        }
        let with = r#"{"head":"x","events":[{"key":"k","saved_ms":1,"action":{"handoff-config":{"bridge":"D:\\b","platform":"https://ctf.example.com","auto":true,"options":{"timeout_minutes":30,"retry_max":2,"retry_backoff_seconds":15}}}}]}"#;
        let journal: Journal = serde_json::from_str(with).unwrap();
        match &journal.events[0].action {
            Action::HandoffConfig { options, .. } => {
                assert!(!options.auto_start_btfly);
                assert_eq!(options.timeout_minutes, 30);
                assert_eq!(options.retry_max, 2);
                assert_eq!(options.retry_backoff_seconds, 15);
            }
            _ => panic!("expected handoff config event"),
        }
    }
}
