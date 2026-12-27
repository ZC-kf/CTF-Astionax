//! A private offline reference sheet. Never execute or render imported markup.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::fmt::Write;
use summary::html;

/// 已核验稿快照：最后一次成功导出 WP 材料核对页时记录的档案修订、清单链与稿件摘要。
pub(crate) const WP_VERIFIED_FILE: &str = "10-WP/.wp-verified.json";
const WP_VERIFIED_SCHEMA: &str = "ccb-wp-verified/1";
const WP_STAMP_MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
pub(crate) struct WpFileStamp {
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub bytes: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
pub(crate) struct WpVerifiedSnapshot {
    #[serde(default)]
    pub schema: Option<String>,
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub verified_ms: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub draft: Option<WpFileStamp>,
    #[serde(default)]
    pub formal: Option<WpFileStamp>,
    /// 记录里是否显式带有 draft/formal 字段：旧档案缺字段时用于如实降级。
    #[serde(skip)]
    pub draft_recorded: bool,
    #[serde(skip)]
    pub formal_recorded: bool,
}

fn wp_hex64(text: &str) -> Option<String> {
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

fn wp_stamp_from_value(value: Option<&Value>) -> Option<WpFileStamp> {
    let obj = value?.as_object()?;
    let sha256 = obj.get("sha256").and_then(Value::as_str).and_then(wp_hex64);
    let bytes = obj.get("bytes").and_then(Value::as_u64);
    (sha256.is_some() || bytes.is_some()).then_some(WpFileStamp { sha256, bytes })
}

/// 读取已核验稿快照。缺失、损坏、未知版本或类型异常时返回 None / 忽略坏字段，不报错。
pub(crate) fn read_wp_verified(dir: &Path) -> Option<WpVerifiedSnapshot> {
    let path = dir.join(WP_VERIFIED_FILE);
    local(&path).ok()?;
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let obj = value.as_object()?;
    if let Some(schema) = obj.get("schema").and_then(Value::as_str)
        && schema != WP_VERIFIED_SCHEMA
    {
        return None;
    }
    let sha256 = obj.get("sha256").and_then(Value::as_str).and_then(wp_hex64);
    let revision = obj.get("revision").and_then(Value::as_u64);
    let verified_ms = obj.get("verified_ms").and_then(Value::as_u64);
    if sha256.is_none() && revision.is_none() && verified_ms.is_none() {
        return None;
    }
    let head = obj.get("head").and_then(Value::as_str).and_then(wp_hex64);
    Some(WpVerifiedSnapshot {
        schema: Some(WP_VERIFIED_SCHEMA.to_owned()),
        revision,
        head,
        verified_ms,
        sha256,
        bytes: obj.get("bytes").and_then(Value::as_u64),
        draft: wp_stamp_from_value(obj.get("draft")),
        formal: wp_stamp_from_value(obj.get("formal")),
        draft_recorded: obj.contains_key("draft"),
        formal_recorded: obj.contains_key("formal"),
    })
}

fn wp_file_stamp(path: &Path) -> Option<WpFileStamp> {
    local(path).ok()?;
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > WP_STAMP_MAX_BYTES {
        return None;
    }
    let (sha256, bytes) = stream(path, None).ok()?;
    Some(WpFileStamp {
        sha256: Some(sha256),
        bytes: Some(bytes),
    })
}

fn utc(ms: u64) -> String {
    i64::try_from(ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{ms} ms"),
            |v| v.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        )
}
fn is_png(data: &[u8]) -> bool {
    let decoder = png::Decoder::new(std::io::Cursor::new(data));
    let Ok(mut r) = decoder.read_info() else {
        return false;
    };
    if r.info().animation_control.is_some() || r.info().width > 10000 || r.info().height > 10000 {
        return false;
    }
    let Some(len) = r.output_buffer_size().filter(|n| *n <= 64 * 1024 * 1024) else {
        return false;
    };
    r.next_frame(&mut vec![0; len]).is_ok() && r.finish().is_ok()
}
impl Archive {
    pub fn wp_file(&self, c: &str, t: &str, expected: &str, output: &Path) -> Result<Value> {
        let dest = create_outside(&self.root, output)?;
        require(
            dest.extension().is_some_and(|s| s == "html"),
            "请另存为 .html 新文件",
        )?;
        let path = self.find(c, t)?;
        let b = verified_bundle(&path, true)?;
        require(b.head == expected, "材料已更新，请刷新后再核对")?;
        let summary = Self::verified_status(&b, &path)?;
        let unregistered = summary["unregistered"]
            .as_array()
            .ok_or("材料状态无效")?
            .iter()
            .filter_map(|s| s.as_str())
            .map(html)
            .collect::<Vec<_>>()
            .join("、");
        let mut body = String::from(
            r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';img-src data:;style-src 'unsafe-inline';base-uri 'none';form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>WP 材料核对</title>
<style>
body{max-width:900px;margin:4% auto;padding:0 4%;font:16px/1.75 "Microsoft YaHei UI",sans-serif;color:#1c1923;overflow-wrap:anywhere}
h1{margin:4px 0}small,code{color:#615d69;font-size:14px}aside{background:#f7f4fc;padding:1em;border-left:3px solid #712ca7}
article{border-bottom:1px solid #ddd;padding:1.2em 0;break-inside:avoid}
b{color:#692e9f;margin-right:.6em}img{display:block;max-width:100%;max-height:80vh;object-fit:contain;margin:1em auto}
time{font:14px monospace}footer{margin:2em 0;color:#605967}</style><body>"#,
        );
        write!(
            body,
            "<small>私人资料　/　{}　/　{}　/　{}</small><h1>{}</h1><p>修订 {}　·　导出于 {}</p>",
            html(c),
            html(&b.task.category),
            html(t),
            html(&b.task.title),
            b.records.len(),
            utc(now())
        )?;
        write!(
            body,
            "<aside>供本人撰写 WP 时核对。截图及文件名未经脱敏。时间取自入档记录，不代表实际操作时间。原件路径相对本题目录。<br>工具自报　{} 条，未计作回执　·　复核　{}　·　回执　{}<br>未登记类别　{}</aside>",
            summary["tool_report_count"],
            html(summary["review_label"].as_str().unwrap_or("未知")),
            html(summary["receipt_label"].as_str().unwrap_or("未知")),
            if unregistered.is_empty() {
                "无"
            } else {
                &unregistered
            }
        )?;
        let mut embedded = 0;
        let mut omitted = 0;
        let mut available = 32 * 1024 * 1024u64;
        for r in &b.records {
            write!(
                body,
                "<article><b>r{}　{}</b><time>{}</time><br>{}<br>",
                r.revision,
                html(r.source.folder()),
                utc(r.saved_ms),
                html(&r.filename)
            )?;
            if let Some(label) = b.evidence_label(r) {
                write!(body, "<span>{}</span><br>", html(&label))?;
            }
            if r.source == Source::Screenshot && !b.withdrawn(r.revision) {
                let mut shown = false;
                if r.size <= available && r.size <= 16 * 1024 * 1024 {
                    let data = fs::read(path.join(r.path()))?;
                    require(digest(&data) == r.sha256, "截图在导出期间改变")?;
                    if is_png(&data) {
                        write!(
                            body,
                            "<img alt=\"截图 r{}\" src=\"data:image/png;base64,",
                            r.revision
                        )?;
                        STANDARD.encode_string(&data, &mut body);
                        body.push_str("\">");
                        shown = true;
                        embedded += 1;
                        available -= r.size;
                    }
                }
                if !shown {
                    omitted += 1;
                    body.push_str(
                        "<p>未嵌入。格式不支持、图像不完整或超过容量限制，请核对原件。</p>",
                    );
                }
            }
            write!(
                body,
                "<code>{}</code><br><small>{} 字节　SHA-256 {}</small></article>",
                html(&r.path()),
                r.size,
                r.sha256
            )?;
        }
        write!(
            body,
            "<footer>嵌入 {} 张截图，另有 {} 张需查看原件。未复制日志正文、外部录像与手写正式稿。<br>清单链末端 {}</footer></body></html>",
            embedded, omitted, b.head
        )?;
        let tmp = dest.with_file_name(format!(".wp-{}-{}.partial", std::process::id(), now()));
        let sha = digest(body.as_bytes());
        write_new(&tmp, body.as_bytes())?;
        check_file(&tmp, &sha, body.len() as u64)?;
        fs::hard_link(&tmp, &dest)?;
        fs::remove_file(tmp)?;
        let snapshot = WpVerifiedSnapshot {
            schema: Some(WP_VERIFIED_SCHEMA.to_owned()),
            revision: Some(b.records.len() as u64),
            head: Some(b.head.clone()),
            verified_ms: Some(now()),
            sha256: Some(sha.clone()),
            bytes: Some(body.len() as u64),
            draft: wp_file_stamp(&path.join(DRAFT)),
            formal: wp_file_stamp(&path.join(FORMAL)),
            draft_recorded: true,
            formal_recorded: true,
        };
        // 只在核验页成功生成后落盘快照；写入失败如实返回错误，不伪造已核验状态。
        store_json(&path.join(WP_VERIFIED_FILE), &snapshot)?;
        Ok(json!({
            "path": dest,
            "sha256": sha,
            "screenshots": embedded,
            "omitted": omitted,
            "revision": snapshot.revision,
            "verified_ms": snapshot.verified_ms,
            "verified": {
                "schema": WP_VERIFIED_SCHEMA,
                "revision": snapshot.revision,
                "head": snapshot.head,
                "verified_ms": snapshot.verified_ms,
                "sha256": snapshot.sha256,
                "bytes": snapshot.bytes,
                "draft": snapshot.draft,
                "formal": snapshot.formal,
            },
        }))
    }
}
