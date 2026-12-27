//! No file paths, titles, user text, authorization secrets or command execution on this channel.
use super::*;
use std::{collections::BTreeMap, io::Write, time::Instant};

#[derive(Default)]
pub(super) struct Access(BTreeMap<String, Client>);
struct Client {
    peer: win::Peer,
    ready: bool,
    protocol: String,
    version: String,
    code: String,
    name: String,
    contest: Option<String>,
    until: Instant,
    last: u64,
    expires: u64,
    rate: Vec<Instant>,
    throttled: bool,
    pages: pages::Pages,
}
fn audit(a: &Archive, code: &str, action: &str) -> Result<()> {
    let path = a.directory().join("audit");
    std::fs::create_dir_all(&path)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path.join("access.jsonl"))?;
    writeln!(
        file,
        "{}",
        json!({"ms":now(),"client":code,"action":action})
    )?;
    file.sync_data()?;
    Ok(())
}
/// 未授权协商会话 5 分钟内需完成本机确认。
const NEGOTIATION_TTL_SECS: u64 = 300;
const NEGOTIATION_TTL_MS: u64 = 300_000;
/// 授权后有效期为 10 年，视为不再自动过期；仅用户手动结束授权或连接断开才失效。
const GRANT_TTL_SECS: u64 = 10 * 365 * 24 * 3600;
const GRANT_TTL_MS: u64 = GRANT_TTL_SECS * 1000;
fn negotiation_window(now_ms: u64) -> (Instant, u64) {
    (
        Instant::now() + Duration::from_secs(NEGOTIATION_TTL_SECS),
        now_ms.saturating_add(NEGOTIATION_TTL_MS),
    )
}
fn grant_window(now_ms: u64) -> (Instant, u64) {
    (
        Instant::now() + Duration::from_secs(GRANT_TTL_SECS),
        now_ms.saturating_add(GRANT_TTL_MS),
    )
}
impl Access {
    pub fn handle(&mut self, a: &Archive, r: &Request, peer: Option<win::Peer>) -> Result<Value> {
        a.check_root()?;
        let mut ended = vec![];
        self.0.retain(|_, c| {
            let reason = if !c.peer.active() {
                "disconnected"
            } else if c.until <= Instant::now() || c.expires <= now() {
                "expired"
            } else {
                return true;
            };
            ended.push((c.code.clone(), reason));
            false
        });
        for (code, why) in ended {
            audit(a, &code, why)?;
        }
        if matches!(
            r.command.as_str(),
            "bridge-read" | "bridge-close" | "bridge-ready"
        ) {
            let Some(peer) = peer.as_ref() else {
                return Err("会话已失效或连接已改变".into());
            };
            if !r
                .args
                .first()
                .and_then(|s| self.0.get(s))
                .is_some_and(|c| c.peer.same(peer))
            {
                return Err("会话已失效或连接已改变".into());
            }
        }
        match (r.command.as_str(),r.args.as_slice()){
            ("bridge-register",[name,version,protocol])=>{
                let Some(peer) = peer else { return Err("不支持的资料操作".into()); };
                if self.0.len()>=12{return Err("连接已满".into())}
                let secret=key()?;
                let code=key()?[..12].to_string();
                let name=name.chars().filter(|v|v.is_alphanumeric()||" -_.".contains(*v)).take(50).collect::<String>();
                let version=version.chars().filter(|v|v.is_ascii_alphanumeric()||"-_.".contains(*v)).take(30).collect::<String>();
                if !["2025-11-25","2025-06-18","2025-03-26","2024-11-05"].contains(&protocol.as_str()){return Err("无效的协议版本".into());}
                let now_ms=now();
                let (until,expires)=negotiation_window(now_ms);
                let c=Client{peer,ready:false,protocol:protocol.clone(),version,code:code.clone(),name,contest:None,until,last:now_ms,expires,rate:vec![],throttled:false,pages:pages::Pages::default()};
                audit(a,&code,"negotiating")?;
                self.0.insert(secret.clone(),c);
                Ok(json!({"token":secret,"code":code}))
            }
            ("bridge-ready",[secret])=>{
                let c=self.0.get_mut(secret).ok_or("会话已失效")?;
                if c.ready{return Err("重复初始化".into())}
                audit(a,&c.code,"initialized")?;
                c.ready=true;c.last=now();
                Ok(json!({"ready":true}))
            }
            ("bridge-events",[])=>events(a),
            ("bridge-list",[])=>{
                Ok(Value::Array(self.0.values().map(|c|json!({"code":c.code,"name":c.name,"protocol":c.protocol,"ready":c.ready,"version":c.version,"contest":c.contest,"permanent":c.contest.is_some(),"last_ms":c.last,"expires_ms":c.expires})).collect()))
            }
            ("bridge-grant",[code,contest])=>{
                let c=self.0.values_mut().find(|c|&c.code==code&&c.ready&&c.contest.is_none()).ok_or("待授权会话不存在或已过期")?;
                a.summary_index(contest)?;
                audit(a,code,"granted-summary")?;
                let (until,expires)=grant_window(now());
                c.contest=Some(contest.clone());c.expires=expires;c.until=until;
                Ok(json!({"granted":true}))
            }
            ("bridge-revoke",[code])=>{
                let secret=self.0.iter().find(|(_,v)|&v.code==code).map(|(s,_)|s.clone()).ok_or("会话已失效")?;
                self.0.remove(&secret);
                audit(a,code,"revoked")?;
                Ok(json!({"revoked":true}))
            }
            ("bridge-close",[secret])=>{
                if let Some(c)=self.0.remove(secret){audit(a,&c.code,"closed")?;}
                Ok(json!({}))
            }
            ("bridge-read",[secret,op,args])=>{
                let c=self.0.get_mut(secret).ok_or("会话已失效")?;
                c.rate.retain(|t|t.elapsed()<Duration::from_secs(60));
                if c.rate.len()>=30{
                    if !c.throttled {audit(a,&c.code,"rate-limit")?;c.throttled=true;}
                    return Err("频率过高".into())
                }
                c.throttled=false;
                c.rate.push(Instant::now());c.last=now();
                let Some(contest)=&c.contest else{audit(a,&c.code,"denied")?;return Err("等待本机确认".into())};
                let result=c.pages.query(a,contest,op,&serde_json::from_str(args)?);
                if c.until<=Instant::now()||c.expires<=now()||!c.peer.active(){
                    audit(a,&c.code,"denied")?;
                    return Err("会话已失效".into())
                }
                let reason=match &result{
                    Ok(_)=>op,
                    Err(e)=>match e.to_string().as_str(){
                        "invalid-page"=>"invalid-page","stale-page"=>"stale-page","invalid-fields"=>"invalid-fields",_=>"denied"
                    }
                };
                audit(a,&c.code,reason)?;
                if matches!(reason,"stale-page"|"invalid-page"){return Err(pages::PAGE_ERROR.into())}
                result
            }
            _=>Err("不支持的资料操作".into())
        }
    }
}
fn events(a: &Archive) -> Result<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let path = a.directory().join("audit/access.jsonl");
    if !path.try_exists()? {
        return Ok(json!([]));
    }
    let mut f = std::fs::File::open(path)?;
    let end = f.metadata()?.len();
    let offset = end.saturating_sub(65536);
    f.seek(SeekFrom::Start(offset))?;
    let mut tail = vec![];
    f.take(end - offset).read_to_end(&mut tail)?;
    let rows = tail
        .split(|c| *c == b'\n')
        .enumerate()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter_map(|(index, row)| {
            if offset != 0 && index == 0 {
                return None;
            }
            let v: Value = serde_json::from_slice(row).ok()?;
            let action = v["action"].as_str()?;
            let code = v["client"].as_str()?;
            let ms = v["ms"].as_u64()?;
            (ms <= 8640000000000000
                && code.len() == 12
                && code.bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(
                    action,
                    "negotiating"
                        | "initialized"
                        | "closed"
                        | "disconnected"
                        | "expired"
                        | "revoked"
                        | "denied"
                        | "rate-limit"
                        | "invalid-page"
                        | "stale-page"
                        | "invalid-fields"
                        | "granted-summary"
                        | "billing_summary"
                        | "tasks_list"
                        | "task_timeline"
                        | "contest_status"
                ))
            .then(|| json!({"ms":ms,"client":code,"action":action}))
        })
        .take(50)
        .collect();
    Ok(Value::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn granted_session_does_not_auto_expire() {
        let now_ms = now();
        let (until, expires) = grant_window(now_ms);
        assert!(expires > now_ms.saturating_add(30u64 * 24 * 3600 * 1000));
        assert!(expires > now_ms.saturating_add(365u64 * 24 * 3600 * 1000));
        assert!(until > Instant::now() + Duration::from_secs(365 * 24 * 3600));
        assert_eq!(GRANT_TTL_MS, GRANT_TTL_SECS * 1000);
    }

    #[test]
    fn negotiation_session_keeps_short_window() {
        let now_ms = now();
        let (_until, expires) = negotiation_window(now_ms);
        assert_eq!(expires, now_ms.saturating_add(300_000));
        assert!(expires < now_ms.saturating_add(3600 * 1000));
    }
}
