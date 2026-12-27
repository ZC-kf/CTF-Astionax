//! Ephemeral counts only. The session mutex may be held during recovery.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub struct Startup(Mutex<Weak<Mutex<Value>>>);
pub struct Progress(Arc<Mutex<Value>>);

impl Startup {
    pub fn start(&self) -> Progress {
        let state = Arc::new(Mutex::new(Value::Null));
        if let Ok(mut slot) = self.0.lock() {
            *slot = Arc::downgrade(&state);
        }
        Progress(state)
    }

    pub fn read(&self) -> Value {
        self.0
            .lock()
            .ok()
            .and_then(|p| p.upgrade())
            .and_then(|p| p.lock().ok().map(|v| v.clone()))
            .unwrap_or_default()
    }
}

fn parse(line: &str) -> Option<Value> {
    let mut fields = line.split_ascii_whitespace();
    let phase = fields.next()?;
    let done: u32 = fields.next()?.parse().ok()?;
    let total: u32 = fields.next()?.parse().ok()?;
    if !matches!(
        phase,
        "scan" | "verify" | "links" | "index" | "confirm" | "ready"
    ) || fields.next().is_some()
        || done > total
    {
        return None;
    }
    Some(json!({"phase":phase, "done":done, "total":total}))
}

impl Progress {
    pub fn attach(&self, pipe: std::process::ChildStdout) {
        let state = Arc::downgrade(&self.0);
        let _ = std::thread::Builder::new().spawn(move || {
            let mut input = BufReader::new(pipe);
            let mut line = String::new();
            loop {
                use std::io::Read;
                line.clear();
                if !matches!(input.by_ref().take(96).read_line(&mut line), Ok(1..))
                    || !line.ends_with('\n')
                {
                    break;
                }
                let (Some(value), Some(state)) = (parse(&line), state.upgrade()) else {
                    break;
                };
                let finished = value["phase"] == "ready";
                if let Ok(mut slot) = state.lock() {
                    *slot = value;
                }
                if finished {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_do_not_leak_across_attempts() {
        for bad in [
            "scan 1 0",
            "verify -1 3",
            "links 4 4 private",
            "custom 1 2",
            "index 1 4294967296",
        ] {
            assert!(parse(bad).is_none());
        }
        let status = Startup::default();
        let first = status.start();
        *first.0.lock().unwrap() = parse("verify 7 12\n").unwrap();
        assert_eq!(status.read(), json!({"phase":"verify","done":7,"total":12}));
        let second = status.start();
        assert!(status.read().is_null());
        *first.0.lock().unwrap() = parse("ready 12 12").unwrap();
        assert!(status.read().is_null());
        *second.0.lock().unwrap() = parse("index 2 2").unwrap();
        drop(second);
        assert!(status.read().is_null());
    }
}
