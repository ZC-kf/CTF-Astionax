//! 模型联网搜索（无第三方依赖：经系统 `curl` 抓取公开搜索页并解析）。
//!
//! 提供 [`search_web`] 与 `local-request` 的 `web-search` 入口 [`request`]。
//! 依次尝试：必应 RSS（`bing.com/search?format=rss`）→ DuckDuckGo HTML →
//! 必应中国 HTML；任何失败都返回 `ok=false` 与明确错误，不伪造结果、不 panic。
use crate::Result;
use serde_json::{Value, json};
use std::{
    io::Read,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const DEFAULT_LIMIT: usize = 5;
const MIN_LIMIT: usize = 1;
const MAX_LIMIT: usize = 8;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const PER_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const TOTAL_BUDGET: Duration = Duration::from_secs(14);
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const TITLE_MAX_CHARS: usize = 200;
const SNIPPET_MAX_CHARS: usize = 400;
const BING_RSS_URL: &str = "https://www.bing.com/search?format=rss&q=";
const DDG_HTML_URL: &str = "https://html.duckduckgo.com/html/?q=";
const BING_CN_HTML_URL: &str = "https://cn.bing.com/search?q=";

/// `local-request` 入口：`web-search` args = `[query, limit?]`。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    match op {
        "web-search" => {
            let (query, limit) = parse_request_args(args)?;
            search_web(&query, limit)
        }
        _ => Err("无此联网搜索命令".into()),
    }
}

fn parse_request_args(args: &[String]) -> Result<(String, usize)> {
    if args.is_empty() || args.len() > 2 {
        return Err("web-search 参数数量错误".into());
    }
    let query = args[0].trim().to_string();
    let limit = match args.get(1).map(|s| s.trim()) {
        None | Some("") => DEFAULT_LIMIT,
        Some(raw) => raw
            .parse::<i64>()
            .map_err(|_| "limit 参数无效".to_string())?
            .clamp(MIN_LIMIT as i64, MAX_LIMIT as i64) as usize,
    };
    Ok((query, limit))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebResult {
    title: String,
    url: String,
    snippet: String,
}

/// 联网搜索：返回 `{ok, query, provider, count, results:[{title,url,snippet}], error?}`。
///
/// `limit` 夹在 `1..=8`；空查询返回 `ok=false` 与明确错误；所有网络/解析失败也返回
/// `ok=false`（不返回 `Err`、不伪造结果），仅当 `curl` 不存在或未拿到任何有效结果时附 `error`。
pub fn search_web(query: &str, limit: usize) -> Result<Value> {
    let query = query.trim();
    let limit = limit.clamp(MIN_LIMIT, MAX_LIMIT);
    if query.is_empty() {
        return Ok(failure("", "查询内容不能为空"));
    }
    let encoded = percent_encode(query);
    type SearchBackend = (&'static str, String, fn(&str) -> Vec<WebResult>);
    let planned: [SearchBackend; 3] = [
        (
            "bing-rss",
            format!("{BING_RSS_URL}{encoded}"),
            parse_bing_rss,
        ),
        (
            "duckduckgo-html",
            format!("{DDG_HTML_URL}{encoded}"),
            parse_ddg_html,
        ),
        (
            "bing-cn-html",
            format!("{BING_CN_HTML_URL}{encoded}"),
            parse_bing_cn_html,
        ),
    ];
    let started = Instant::now();
    let mut errors: Vec<String> = Vec::new();
    for (provider, url, parser) in planned {
        let remaining = TOTAL_BUDGET.saturating_sub(started.elapsed());
        if remaining < Duration::from_secs(1) {
            errors.push(format!("{provider}：总耗时接近上限，已跳过"));
            continue;
        }
        let timeout = PER_REQUEST_TIMEOUT.min(remaining).as_secs().max(1);
        match fetch_url(&url, timeout) {
            Ok(body) => {
                let mut results = parser(&body);
                sanitize_results(&mut results, limit);
                if !results.is_empty() {
                    return Ok(success(query, provider, &results));
                }
                errors.push(format!("{provider}：未解析到结果"));
            }
            Err(err) => {
                let missing_curl = err.contains("未找到 curl");
                errors.push(format!("{provider}：{err}"));
                if missing_curl {
                    break;
                }
            }
        }
    }
    Ok(failure(
        query,
        format!("联网搜索失败：{}", errors.join("；")),
    ))
}

fn failure(query: &str, error: impl Into<String>) -> Value {
    json!({
        "ok": false,
        "query": query,
        "provider": Value::Null,
        "count": 0,
        "results": [],
        "error": error.into(),
    })
}

fn success(query: &str, provider: &str, results: &[WebResult]) -> Value {
    let rows: Vec<Value> = results
        .iter()
        .map(|item| {
            json!({
                "title": item.title.clone(),
                "url": item.url.clone(),
                "snippet": item.snippet.clone(),
            })
        })
        .collect();
    let count = rows.len();
    json!({
        "ok": true,
        "query": query,
        "provider": provider,
        "count": count,
        "results": rows,
    })
}

fn sanitize_results(results: &mut Vec<WebResult>, limit: usize) {
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut kept: Vec<WebResult> = Vec::new();
    for mut item in results.drain(..) {
        item.title = collapse_ws(&item.title);
        item.snippet = collapse_ws(&item.snippet);
        item.url = item.url.trim().to_string();
        let lower = item.url.to_ascii_lowercase();
        let scheme_ok = lower.starts_with("http://") || lower.starts_with("https://");
        if !scheme_ok || item.title.is_empty() {
            continue;
        }
        if !seen.insert(item.url.clone()) {
            continue;
        }
        item.title = clip_chars(&item.title, TITLE_MAX_CHARS);
        item.snippet = clip_chars(&item.snippet, SNIPPET_MAX_CHARS);
        kept.push(item);
        if kept.len() >= limit {
            break;
        }
    }
    *results = kept;
}

// ---------------------------------------------------------------------------
// curl 抓取
// ---------------------------------------------------------------------------

fn fetch_url(url: &str, timeout_secs: u64) -> std::result::Result<String, String> {
    let timeout_secs = timeout_secs.max(1);
    let mut command = Command::new("curl");
    command
        .arg("-sS")
        .arg("-L")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("-A")
        .arg(USER_AGENT)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "未找到 curl 命令（Windows 自带的 System32\\curl.exe 应在 PATH 中）".to_string()
        }
        _ => format!("无法启动 curl：{e}"),
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_reader = thread::spawn(move || read_limited(stdout, MAX_BODY_BYTES));
    let err_reader = thread::spawn(move || read_limited(stderr, MAX_STDERR_BYTES));
    let deadline = Instant::now() + Duration::from_secs(timeout_secs + 3);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("请求超时（{timeout_secs} 秒）"));
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 curl 失败：{e}"));
            }
        }
    };
    let body = out_reader.join().unwrap_or_default();
    let stderr_bytes = err_reader.join().unwrap_or_default();
    if !status.success() {
        let code = status.code().unwrap_or(-1);
        let detail = collapse_ws(&String::from_utf8_lossy(&stderr_bytes));
        let detail = clip_chars(&detail, 160);
        let mut message = format!("{}（curl 退出码 {code}）", curl_error(code));
        if !detail.is_empty() {
            message.push('：');
            message.push_str(&detail);
        }
        return Err(message);
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    if text.trim().is_empty() {
        return Err("响应内容为空".to_string());
    }
    Ok(text)
}

fn curl_error(code: i32) -> &'static str {
    match code {
        6 => "无法解析主机",
        7 => "无法连接服务器",
        28 => "请求超时",
        35 | 60 => "TLS 证书校验失败",
        47 => "重定向过多",
        52 => "服务器未返回数据",
        56 => "接收数据失败",
        _ => "网络请求失败",
    }
}

fn read_limited<R: Read>(pipe: Option<R>, max: usize) -> Vec<u8> {
    let Some(mut pipe) = pipe else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < max {
                    let take = (max - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
            }
            Err(_) => break,
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 纯解析函数（便于离线单测）
// ---------------------------------------------------------------------------

fn parse_bing_rss(xml: &str) -> Vec<WebResult> {
    let mut out = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let mut cursor = 0usize;
    while cursor < lower.len() {
        let Some(rel) = lower[cursor..].find("<item>") else {
            break;
        };
        let body_start = cursor + rel + "<item>".len();
        let (item, next) = match lower[body_start..].find("</item>") {
            Some(i) => (
                &xml[body_start..body_start + i],
                body_start + i + "</item>".len(),
            ),
            None => (&xml[body_start..], xml.len()),
        };
        let title = tag_inner(item, "title")
            .map(|raw| clean_text(&raw))
            .unwrap_or_default();
        let link = tag_inner(item, "link")
            .map(|raw| clean_text(&raw))
            .unwrap_or_default();
        let description = tag_inner(item, "description")
            .map(|raw| clean_text(&raw))
            .unwrap_or_default();
        if !link.is_empty() {
            out.push(WebResult {
                title,
                url: link,
                snippet: description,
            });
        }
        cursor = next.max(body_start);
    }
    out
}

fn tag_inner(block: &str, tag: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find(&open) {
        let start = from + rel;
        let after_name = start + open.len();
        match lower.as_bytes().get(after_name).copied() {
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(b'/') => {}
            _ => {
                from = after_name;
                continue;
            }
        }
        let open_rel = lower[after_name..].find('>')?;
        let content_start = after_name + open_rel + 1;
        let close_rel = lower[content_start..].find(&close)?;
        return Some(block[content_start..content_start + close_rel].to_string());
    }
    None
}

fn parse_ddg_html(html: &str) -> Vec<WebResult> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("result__a") {
        let marker = from + rel;
        let Some(open_lt) = lower[..marker].rfind('<') else {
            from = marker + "result__a".len();
            continue;
        };
        let Some(open_rel) = lower[marker..].find('>') else {
            break;
        };
        let open_end = marker + open_rel;
        let tag = &html[open_lt..=open_end];
        let after = open_end + 1;
        let Some(close_rel) = lower[after..].find("</a>") else {
            break;
        };
        let title_raw = &html[after..after + close_rel];
        let after_title = after + close_rel + "</a>".len();
        let url = resolve_ddg_url(&attr_href(tag).unwrap_or_default());
        let snippet = extract_ddg_snippet(html, &lower, after_title);
        let title = clean_text(title_raw);
        if !title.is_empty() || !url.is_empty() {
            out.push(WebResult {
                title,
                url,
                snippet,
            });
        }
        from = after_title.max(marker + "result__a".len());
    }
    out
}

fn extract_ddg_snippet(html: &str, lower: &str, from: usize) -> String {
    if from >= lower.len() {
        return String::new();
    }
    let window_end = (from + 8000).min(lower.len());
    let Some(rel) = lower[from..window_end].find("result__snippet") else {
        return String::new();
    };
    let marker = from + rel;
    let Some(gt) = lower[marker..].find('>') else {
        return String::new();
    };
    let content_start = marker + gt + 1;
    let slice_end = (content_start + 8000).min(lower.len());
    let end_a = lower[content_start..]
        .find("</a>")
        .map(|i| content_start + i);
    let end_div = lower[content_start..]
        .find("</div>")
        .map(|i| content_start + i);
    let next_marker = lower[content_start..slice_end]
        .find("result__a")
        .map(|i| content_start + i);
    let end = [end_a, end_div, next_marker]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(slice_end.min(content_start + 600));
    clean_text(&html[content_start..end])
}

fn resolve_ddg_url(raw: &str) -> String {
    let url = html_unescape(raw.trim());
    let lower = url.to_ascii_lowercase();
    if let Some(pos) = lower.find("uddg=") {
        let rest = &url[pos + "uddg=".len()..];
        let end = rest.find('&').unwrap_or(rest.len());
        let decoded = percent_decode(&rest[..end], true);
        let decoded_lower = decoded.to_ascii_lowercase();
        if decoded_lower.starts_with("http://") || decoded_lower.starts_with("https://") {
            return decoded;
        }
    }
    if let Some(rest) = url.strip_prefix("//") {
        return format!("https://{rest}");
    }
    url
}

fn parse_bing_cn_html(html: &str) -> Vec<WebResult> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("b_algo") {
        let marker = from + rel;
        let next = lower[marker + "b_algo".len()..]
            .find("b_algo")
            .map(|i| marker + "b_algo".len() + i)
            .unwrap_or(lower.len());
        let block = &html[marker..next];
        let block_lower = &lower[marker..next];
        if let Some(item) = extract_bing_block(block, block_lower) {
            out.push(item);
        }
        from = next.max(marker + "b_algo".len());
        if from >= lower.len() {
            break;
        }
    }
    out
}

fn extract_bing_block(block: &str, block_lower: &str) -> Option<WebResult> {
    let h2_rel = block_lower.find("<h2")?;
    let h2_end = block_lower[h2_rel..]
        .find("</h2>")
        .map(|i| h2_rel + i)
        .unwrap_or(block.len());
    let h2 = &block[h2_rel..h2_end];
    let h2_lower = &block_lower[h2_rel..h2_end];
    let a_rel = h2_lower.find("<a")?;
    let a_tag_end = h2[a_rel..].find('>').map(|i| a_rel + i)?;
    let href = attr_href(&h2[a_rel..=a_tag_end])?;
    let title_start = a_tag_end + 1;
    let title_end = h2[title_start..]
        .find("</a>")
        .map(|i| title_start + i)
        .unwrap_or(h2.len());
    let title = clean_text(&h2[title_start..title_end]);
    if href.trim().is_empty() || title.is_empty() {
        return None;
    }
    let snippet = extract_bing_snippet(block, block_lower, h2_end);
    Some(WebResult {
        title,
        url: html_unescape(href.trim()),
        snippet,
    })
}

fn extract_bing_snippet(block: &str, block_lower: &str, from: usize) -> String {
    if from >= block_lower.len() {
        return String::new();
    }
    let window_end = (from + 8000).min(block_lower.len());
    let Some(rel) = block_lower[from..window_end].find("<p") else {
        return String::new();
    };
    let p_start = from + rel;
    let Some(gt) = block_lower[p_start..].find('>') else {
        return String::new();
    };
    let content_start = p_start + gt + 1;
    let end = block_lower[content_start..]
        .find("</p>")
        .map(|i| content_start + i)
        .unwrap_or((content_start + 600).min(block.len()));
    clean_text(&block[content_start..end])
}

fn attr_href(tag: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("href") {
        let pos = from + rel;
        let prev = pos.checked_sub(1).map(|i| bytes[i]);
        let prev_ok = match prev {
            None => true,
            Some(b) => !b.is_ascii_alphanumeric() && b != b'-' && b != b'_',
        };
        if !prev_ok {
            from = pos + 4;
            continue;
        }
        let mut i = pos + 4;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            from = pos + 4;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let quote = bytes[i];
        if quote == b'"' || quote == b'\'' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            return Some(html_unescape(&tag[start..i.min(tag.len())]));
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
            i += 1;
        }
        return Some(html_unescape(&tag[start..i]));
    }
    None
}

// ---------------------------------------------------------------------------
// 文本与 URL 工具
// ---------------------------------------------------------------------------

fn clean_text(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(inner) = text.strip_prefix("<![CDATA[") {
        text = inner;
    }
    if let Some(inner) = text.strip_suffix("]]>") {
        text = inner;
    }
    let unescaped = html_unescape(&strip_tags(text));
    let stripped = strip_tags(&unescaped);
    collapse_ws(&stripped)
}

fn strip_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for c in input.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip_chars(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max).collect();
    out.push('…');
    out
}

fn html_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        match decode_entity(after) {
            Some((text, consumed)) => {
                out.push_str(&text);
                rest = &after[consumed..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(s: &str) -> Option<(String, usize)> {
    let semi_rel = s[1..].find(';')?;
    if semi_rel == 0 || semi_rel > 12 {
        return None;
    }
    let name = &s[1..1 + semi_rel];
    let consumed = semi_rel + 2;
    if let Some(rest) = name.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            rest.parse::<u32>().ok()
        };
        return code
            .and_then(char::from_u32)
            .map(|c| (c.to_string(), consumed));
    }
    let text = match name.to_ascii_lowercase().as_str() {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "middot" => "·",
        "laquo" => "«",
        "raquo" => "»",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "ensp" | "emsp" | "thinsp" => " ",
        _ => return None,
    };
    Some((text.to_string(), consumed))
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push((hi << 4) | lo);
                    i += 3;
                }
                _ => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_bing_rss_items() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0"><channel><title>Bing: rust</title>
<item>
  <title>Rust Programming Language</title>
  <link>https://www.rust-lang.org/</link>
  <description>Rust &lt;b&gt;memory&lt;/b&gt; safety &amp; speed</description>
</item>
<item>
  <title>Second &amp; Result</title>
  <link>https://example.com/a?b=1&amp;c=2</link>
  <description><![CDATA[Some <b>bold</b> text &amp; more]]></description>
</item>
</channel></rss>"#;
        let items = parse_bing_rss(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Rust Programming Language");
        assert_eq!(items[0].url, "https://www.rust-lang.org/");
        assert_eq!(items[0].snippet, "Rust memory safety & speed");
        assert_eq!(items[1].title, "Second & Result");
        assert_eq!(items[1].url, "https://example.com/a?b=1&c=2");
        assert_eq!(items[1].snippet, "Some bold text & more");

        // 无 item / 畸形输入不应 panic，返回空。
        assert!(parse_bing_rss("").is_empty());
        assert!(parse_bing_rss("<rss></rss>").is_empty());
        assert!(parse_bing_rss("<item><title>broken").is_empty());
    }

    #[test]
    fn parses_duckduckgo_html_results() {
        let html = r#"<html><body>
<div class="result results_links">
  <h2 class="result__title">
    <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fpage%3Fa%3D1%26b%3D2&amp;rut=abc">Example <b>Page</b></a>
  </h2>
  <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fpage">First <b>snippet</b> text &amp; more</a>
</div>
<div class="result results_links">
  <h2 class="result__title"><a class="result__a" href="https://direct.example.org/x">Direct Result</a></h2>
  <div class="result__snippet">Second snippet only</div>
</div>
</body></html>"#;
        let items = parse_ddg_html(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Example Page");
        assert_eq!(items[0].url, "https://example.com/page?a=1&b=2");
        assert_eq!(items[0].snippet, "First snippet text & more");
        assert_eq!(items[1].title, "Direct Result");
        assert_eq!(items[1].url, "https://direct.example.org/x");
        assert_eq!(items[1].snippet, "Second snippet only");
        assert!(parse_ddg_html("").is_empty());
        assert!(parse_ddg_html("<div>no results</div>").is_empty());
    }

    #[test]
    fn parses_bing_cn_html_results() {
        let html = r#"<html><body><ol id="b_results">
<li class="b_algo" data-id="1"><h2><a href="https://www.rust-lang.org/" h="ID=1">Rust <strong>Language</strong></a></h2>
<div class="b_caption"><p class="b_lineclamp2">A language empowering everyone &amp; more.</p></div></li>
<li class="b_algo"><h2><a href="https://example.com/second">Second Result</a></h2>
<div class="b_caption"><p>Second snippet</p></div></li>
</ol></body></html>"#;
        let items = parse_bing_cn_html(html);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Rust Language");
        assert_eq!(items[0].url, "https://www.rust-lang.org/");
        assert_eq!(items[0].snippet, "A language empowering everyone & more.");
        assert_eq!(items[1].title, "Second Result");
        assert_eq!(items[1].url, "https://example.com/second");
        assert_eq!(items[1].snippet, "Second snippet");
        assert!(parse_bing_cn_html("").is_empty());
        assert!(parse_bing_cn_html("<ol></ol>").is_empty());
    }

    #[test]
    fn encodes_queries_and_decodes_entities() {
        assert_eq!(
            percent_encode("堆溢出 test&x=1"),
            "%E5%A0%86%E6%BA%A2%E5%87%BA%20test%26x%3D1"
        );
        assert_eq!(percent_encode("aZ0-_.~"), "aZ0-_.~");
        assert_eq!(percent_decode("%E5%A0%86%E6%BA%A2+%32", true), "堆溢 2");
        assert_eq!(percent_decode("bad%zz", false), "bad%zz");

        assert_eq!(
            html_unescape("&lt;a&gt; &amp; &quot;b&quot; &#39;c&#39; &#x4E2D; &nbsp;x &unknown;"),
            "<a> & \"b\" 'c' 中  x &unknown;"
        );
        assert_eq!(html_unescape("plain"), "plain");
        assert_eq!(html_unescape("&"), "&");
        assert_eq!(html_unescape("a & b"), "a & b");

        assert_eq!(strip_tags("a <b>bold</b> c"), "a  bold  c");
        assert_eq!(collapse_ws("  a \n\t b  "), "a b");
        assert_eq!(
            clean_text("<![CDATA[Some <b>bold</b> &amp; more]]>"),
            "Some bold & more"
        );
    }

    #[test]
    fn resolves_ddg_redirects() {
        assert_eq!(
            resolve_ddg_url(
                "//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fp%3Fq%3D1%26r%3D2&amp;rut=zz"
            ),
            "https://example.com/p?q=1&r=2"
        );
        assert_eq!(
            resolve_ddg_url("https://direct.example.com/a"),
            "https://direct.example.com/a"
        );
        assert_eq!(
            resolve_ddg_url("//cdn.example.com/x"),
            "https://cdn.example.com/x"
        );
    }

    #[test]
    fn request_validates_args_without_network() {
        assert!(request("web-nope", &[]).is_err());
        assert!(request("web-search", &[]).is_err());
        assert!(request("web-search", &args(&["q", "1", "extra"])).is_err());
        assert!(request("web-search", &args(&["q", "abc"])).is_err());
        // 空查询不触网，返回 ok=false 与明确错误。
        let empty = request("web-search", &args(&["   "])).unwrap();
        assert_eq!(empty["ok"], false);
        assert_eq!(empty["query"], "");
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["results"], json!([]));
        assert!(empty["provider"].is_null());
        assert!(empty["error"].as_str().unwrap().contains("不能为空"));
        let direct = search_web("", 99).unwrap();
        assert_eq!(direct["ok"], false);
        assert!(direct["error"].as_str().unwrap().contains("不能为空"));
    }

    #[test]
    fn request_args_parse_limit_and_clamp() {
        assert_eq!(
            parse_request_args(&args(&[" rust "])).unwrap(),
            ("rust".to_string(), DEFAULT_LIMIT)
        );
        assert_eq!(
            parse_request_args(&args(&["rust", ""])).unwrap(),
            ("rust".to_string(), DEFAULT_LIMIT)
        );
        assert_eq!(
            parse_request_args(&args(&["rust", "3"])).unwrap(),
            ("rust".to_string(), 3)
        );
        assert_eq!(
            parse_request_args(&args(&["rust", "0"])).unwrap(),
            ("rust".to_string(), MIN_LIMIT)
        );
        assert_eq!(
            parse_request_args(&args(&["rust", "999"])).unwrap(),
            ("rust".to_string(), MAX_LIMIT)
        );
        assert_eq!(
            parse_request_args(&args(&["rust", "-5"])).unwrap(),
            ("rust".to_string(), MIN_LIMIT)
        );
        assert!(parse_request_args(&args(&["rust", "x"])).is_err());
        assert!(parse_request_args(&args(&["rust", "1", "2"])).is_err());
    }

    #[test]
    fn sanitizes_results_dedupes_and_clamps() {
        let mut results = vec![
            WebResult {
                title: "  A \n title ".into(),
                url: "https://a.example/1".into(),
                snippet: " s1 ".into(),
            },
            WebResult {
                title: "dup".into(),
                url: "https://a.example/1".into(),
                snippet: "dup".into(),
            },
            WebResult {
                title: "bad".into(),
                url: "javascript:alert(1)".into(),
                snippet: "".into(),
            },
            WebResult {
                title: "".into(),
                url: "https://empty-title.example/".into(),
                snippet: "".into(),
            },
            WebResult {
                title: "B".into(),
                url: "http://b.example/2".into(),
                snippet: "x".repeat(500),
            },
            WebResult {
                title: "C".into(),
                url: "https://c.example/3".into(),
                snippet: "c".into(),
            },
        ];
        sanitize_results(&mut results, 2);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "A title");
        assert_eq!(results[0].url, "https://a.example/1");
        assert_eq!(results[1].title, "B");
        assert!(results[1].snippet.chars().count() <= SNIPPET_MAX_CHARS + 1);
    }

    /// 真实网络冒烟（需手动运行）：`cargo test ... live_web_search_smoke -- --ignored --nocapture`。
    #[test]
    #[ignore = "需要真实网络与系统 curl，手动运行"]
    fn live_web_search_smoke() {
        for (query, limit) in [("rust programming language", 3), ("堆溢出 返回地址", 3)] {
            let started = Instant::now();
            let value = search_web(query, limit).expect("search_web 不应返回 Err");
            println!(
                "query={query:?} elapsed={}ms value={}",
                started.elapsed().as_millis(),
                serde_json::to_string(&value).unwrap_or_default()
            );
            assert_eq!(value["ok"], true, "query={query} value={value}");
            assert!(value["count"].as_u64().unwrap_or(0) >= 1);
            assert!(value["count"].as_u64().unwrap_or(0) <= MAX_LIMIT as u64);
        }
    }
}
