//! Only paths explicitly selected during this process lifetime are watched.
//! The persisted cursor is separate from the live permission to poll a file.
use super::*;
use std::{path::PathBuf, time::Instant};
#[derive(Default)]
pub(super) struct Watches {
    items: Vec<Watch>,
    next: usize,
}
struct Watch {
    key: [String; 4],
    path: PathBuf,
    last: Option<(u64, std::time::SystemTime)>,
    verified: Instant,
    checked: u64,
    last_sync: Option<u64>,
    state: Value,
    due: Instant,
}
impl Watch {
    fn tick(&mut self, a: &Archive) -> Result<()> {
        self.due = Instant::now() + Duration::from_millis(450);
        let path = self.path.canonicalize()?;
        if path != self.path {
            return Err("文件位置改变，停止读取该路径".into());
        }
        let meta = std::fs::symlink_metadata(&path)?;
        let hint = (meta.len(), meta.modified()?);
        self.checked = now();
        if self.last == Some(hint) && self.verified.elapsed() < Duration::from_secs(20) {
            return Ok(());
        }
        self.verified = Instant::now();
        a.check_root()?;
        let [c, t, origin, run] = &self.key;
        self.state = a.sync_log(c, t, serde_json::from_value(json!(origin))?, run, &path)?;
        self.last_sync = Some(now());
        // A second full block is pending. Do not skip it on unchanged metadata.
        self.last = if self.state["added"] == true && self.state["pending_bytes"] != 0 {
            None
        } else {
            Some(hint)
        };
        Ok(())
    }
    fn value(&self) -> Value {
        let [c, t, origin, run] = &self.key;
        json!({"contest":c,"task":t,"source":origin,"run":run,"filename":self.path.file_name().and_then(|v|v.to_str()),"checked_ms":self.checked,"last_sync_ms":self.last_sync,"status":self.state})
    }
}
impl Watches {
    pub fn command(&mut self, a: &Archive, r: &Request) -> Result<Value> {
        match (r.command.as_str(), r.args.as_slice()) {
            ("watch", [c, t, origin, run, file]) if local(file) => {
                let path = Path::new(file).canonicalize()?;
                if !local(path.to_str().ok_or("路径编码无效")?) || path.starts_with(a.directory())
                {
                    return Err("只能选择档案外本机原件".into());
                }
                let key = [c.clone(), t.clone(), origin.clone(), run.clone()];
                if let Some(same) = self.items.iter().find(|w| w.key == key && w.path == path) {
                    return Ok(same.value());
                }
                if self.items.iter().any(|w| w.key == key || w.path == path) {
                    return Err("该来源或运行已在读取，请先断开旧关联".into());
                }
                if self.items.len() >= 32 {
                    return Err("当前已达 32 份本地文件上限".into());
                }
                let mut w = Watch {
                    key,
                    path,
                    last: None,
                    verified: Instant::now(),
                    checked: 0,
                    last_sync: None,
                    state: Value::Null,
                    due: Instant::now(),
                };
                w.tick(a)?;
                let out = w.value();
                self.items.push(w);
                Ok(out)
            }
            ("unwatch", [c, t, origin, run]) => {
                let before = self.items.len();
                self.items.retain(|w| w.key.iter().ne([c, t, origin, run]));
                Ok(json!({"detached":before!=self.items.len()}))
            }
            ("watch-status", []) => Ok(self.list()),
            _ => Err("日志命令参数不合法".into()),
        }
    }
    pub fn list(&self) -> Value {
        Value::Array(self.items.iter().map(Watch::value).collect())
    }
    pub fn tick(&mut self, a: &Archive) -> Duration {
        let n = self.items.len();
        let start = Instant::now();
        for _ in 0..n {
            self.next = (self.next + 1) % n;
            let w = &mut self.items[self.next];
            if Instant::now() >= w.due {
                if let Err(e) = w.tick(a) {
                    w.state = json!({"error":e.to_string()});
                    w.last = None;
                    w.checked = now();
                }
                if start.elapsed() >= Duration::from_millis(20) {
                    break;
                }
            }
        }
        // Offer the pipe a turn after each write. Only wait when no file is due.
        let now = Instant::now();
        self.items
            .iter()
            .map(|w| w.due.saturating_duration_since(now))
            .min()
            .unwrap_or(Duration::from_millis(80))
            .clamp(Duration::from_millis(1), Duration::from_millis(80))
    }
}
