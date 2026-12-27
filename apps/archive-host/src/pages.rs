//! Session-local continuations for approved summaries. No client-supplied offsets.
use super::*;
use std::{collections::VecDeque, time::Instant};

pub(super) const PAGE_ERROR: &str = "PAGE_RESTART";
#[derive(Default)]
pub(super) struct Pages(VecDeque<Page>);
struct Page {
    id: String,
    task: Option<String>,
    filter: String,
    limit: usize,
    offset: usize,
    version: String,
    created: Instant,
}

fn manual(row: &Value) -> bool {
    matches!(
        row["review"].as_str(),
        Some("pending" | "in-review" | "deferred")
    )
}
fn receipt(row: &Value) -> bool {
    row["needs_receipt_review"] == true
}
fn invalid() -> Box<dyn std::error::Error> {
    "invalid-page".into()
}
impl Pages {
    fn expire(&mut self, at: Instant) {
        self.0
            .retain(|p| at.duration_since(p.created) < Duration::from_secs(120));
    }
    fn remember(&mut self, mut page: Page) -> Result<String> {
        page.id = key()?;
        let id = page.id.clone();
        if self.0.len() >= 16 {
            self.0.pop_front();
        }
        self.0.push_back(page);
        Ok(id)
    }
    pub(super) fn query(&mut self, a: &Archive, c: &str, op: &str, args: &Value) -> Result<Value> {
        let fields = args.as_object().ok_or("invalid-fields")?;
        if matches!(op, "billing_summary" | "contest_status") && !fields.is_empty() {
            return Err("invalid-fields".into());
        }
        if op == "billing_summary" {
            let u = a.usage_summary(c)?;
            return Ok(
                json!({"coverage":u["coverage"],"tokens":u["tokens"],"requests":u["requests"],
                "actual_micros":u["actual_micros"],"estimated_micros":u["estimated_micros"],
                "unknown_cost":u["unknown_cost"],"unstructured":u["unstructured"],
                "conflicts":u["conflicts"].as_array().map(Vec::len),"as_of_ms":now()}),
            );
        }
        if !matches!(op, "contest_status" | "tasks_list" | "task_timeline") {
            return Err("invalid-fields".into());
        }
        let timeline = op == "task_timeline";
        if fields.keys().any(|k| {
            !matches!(k.as_str(), "cursor" | "limit")
                && k != if timeline { "task" } else { "filter" }
        }) {
            return Err("invalid-fields".into());
        }
        let task = if timeline {
            let s = args["task"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 48
                        && s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b)
                        })
                })
                .ok_or("invalid-fields")?;
            Some(s.to_owned())
        } else {
            None
        };
        self.expire(Instant::now());
        let previous = if let Some(id) = fields.get("cursor") {
            Some(
                self.0
                    .iter()
                    .find(|p| Some(p.id.as_str()) == id.as_str() && p.task == task)
                    .ok_or_else(invalid)?,
            )
        } else {
            None
        };
        let max = if timeline { 50 } else { 100 };
        let limit = match fields.get("limit") {
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=max).contains(n))
                .ok_or("invalid-fields")? as usize,
            None => previous.map_or(max as usize, |p| p.limit),
        };
        let filter = match fields.get("filter") {
            Some(v) => v
                .as_str()
                .filter(|s| matches!(*s, "all" | "receipt" | "manual"))
                .ok_or("invalid-fields")?,
            None => previous.map_or("all", |p| p.filter.as_str()),
        }
        .to_owned();
        if previous.is_some_and(|p| p.filter != filter || p.limit != limit) {
            return Err(invalid());
        }
        let offset = previous.map_or(0, |p| p.offset);
        let (total, items, version) = if let Some(t) = task.as_ref() {
            a.summary_page(c, t, offset, limit)?
        } else {
            let (clock, mut rows, head) = a.summary_index(c)?;
            if op == "contest_status" {
                return Ok(
                    json!({"contest":c,"tasks":rows.len(),"started_ms":clock["started_ms"],
                    "ended_ms":clock["ended_ms"],"manual":rows.iter().filter(|r|manual(r)).count(),
                    "receipt_review":rows.iter().filter(|r|receipt(r)).count(),
                    "coverage":"local-metadata-only","as_of_ms":now()}),
                );
            }
            rows.retain(|r| match filter.as_str() {
                "receipt" => receipt(r),
                "manual" => manual(r),
                _ => true,
            });
            (
                rows.len(),
                rows.into_iter().skip(offset).take(limit).collect(),
                head,
            )
        };
        if previous.is_some_and(|p| p.version != version) {
            return Err("stale-page".into());
        }
        let end = offset + items.len();
        let mut response = json!({"items":items,"as_of_ms":now(),"total":total,"limit":limit,"truncated":end<total,
                "coverage":"local-metadata-only","next_cursor":null});
        if timeline {
            response["task"] = json!(task);
            response["latest_only"] = json!(offset == 0);
        } else {
            response["filter"] = json!(filter)
        }
        if end < total {
            response["next_cursor"] = json!(self.remember(Page {
                id: String::new(),
                task,
                filter,
                limit,
                offset: end,
                version,
                created: Instant::now()
            })?);
        }
        Ok(response)
    }
}

#[test]
fn cursor_expiry_and_cache_bound() -> Result<()> {
    let mut pages = Pages::default();
    let created = Instant::now();
    let mut ids = vec![];
    for i in 0..17 {
        ids.push(pages.remember(Page {
            id: String::new(),
            task: None,
            filter: "all".into(),
            limit: 10,
            offset: i,
            version: "local".into(),
            created,
        })?);
    }
    pages.expire(created + Duration::from_millis(119999));
    assert_eq!(pages.0.len(), 16);
    assert_eq!(pages.0[0].id, ids[1]);
    assert_eq!(pages.0[15].id, ids[16]);
    pages.expire(created + Duration::from_secs(120));
    assert!(pages.0.is_empty());
    Ok(())
}
