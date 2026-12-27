//! 内置 CTF 知识库查询（只读安装目录下 `04-Setup/knowledge/ctf/main-原理版`）。
//!
//! - [`status`]：知识库可用性、节点数与原理族统计；
//! - [`search`]：中英文分词 + 字段加权检索（标题/别名/摘要/条件/观察/不变量/失效/适用）；
//! - [`read_node`]：读取单个原理节点（编号严格白名单，超长内容 64KB 截断并标注）；
//! - [`request`]：`local-request` 的 `knowledge-status` / `knowledge-search` / `knowledge-read` 入口。
//!
//! 安全边界：只读取布局安装根下的知识库目录，不接受任意用户路径；所有节点正文只来自
//! `CORE-NODES.jsonl`，节点编号只允许 `[A-Za-z0-9_-]`，不写任何文件。
use crate::Result;
use ccb_domain::layout::Layout;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};

const KNOWLEDGE_DIRS: [&str; 4] = ["04-Setup", "knowledge", "ctf", "main-原理版"];
const PRINCIPLES_DIR: &str = "principles";
const INDEX_FILE: &str = "RETRIEVAL-INDEX.json";
const NODES_FILE: &str = "CORE-NODES.jsonl";
const DEFAULT_LIMIT: usize = 8;
const MIN_LIMIT: usize = 1;
const MAX_LIMIT: usize = 20;
const MAX_CONTENT_BYTES: usize = 64 * 1024;
const MAX_ID_LEN: usize = 80;
const MAX_QUERY_CHARS: usize = 1024;
const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_NODES_BYTES: u64 = 128 * 1024 * 1024;
const SUMMARY_MAX_CHARS: usize = 300;
const TAGS_MAX: usize = 6;
const TRUNCATED_MARK: &str = "\n\n…（内容过长，仅显示前 64KB，已截断）";

const STOP_WORDS: &[&str] = &[
    "案例",
    "范围",
    "成立",
    "条件",
    "原理",
    "证据",
    "推导",
    "适用",
    "输入",
    "处理",
    "结果",
    "机制",
    "关系",
    "状态",
    "可以",
    "需要",
    "通过",
    "进行",
    "这个",
    "那个",
    "以及",
    "如果",
    "否则",
    "其中",
    "之后",
    "然后",
    "一个",
    "具体",
    "参数",
    "固定值",
    "材料",
    "题目",
    "构造",
    "什么",
    "如何",
    "怎么",
    "怎样",
    "为什么",
    "哪些",
    "是否",
    "关于",
    "介绍",
    "一下",
    "请问",
    "帮我",
    "查找",
    "搜索",
    "知识库",
    "我们",
    "使用",
    "the",
    "and",
    "with",
    "from",
    "into",
    "this",
    "that",
    "using",
    "source",
    "payload",
    "wp",
    "for",
    "are",
    "was",
    "were",
    "you",
    "your",
    "how",
    "what",
    "why",
    "when",
    "which",
    "can",
    "not",
    "but",
    "its",
    "about",
    "have",
    "has",
    "had",
    "will",
    "would",
    "should",
    "could",
    "there",
    "their",
    "than",
    "then",
    "also",
    "such",
    "all",
    "any",
    "one",
    "two",
    "use",
    "used",
];

/// `local-request` 入口：生产路径按当前可执行文件解析布局。
pub fn request(op: &str, args: &[String]) -> Result<Value> {
    let exe = std::env::current_exe().unwrap_or_default();
    let layout = Layout::resolve(&exe);
    request_at(&layout, op, args)
}

/// 按 op 分发；布局由调用方注入，测试不触碰真实安装目录。
pub fn request_at(layout: &Layout, op: &str, args: &[String]) -> Result<Value> {
    match op {
        "knowledge-status" => {
            if !args.is_empty() {
                return Err("knowledge-status 参数数量错误".into());
            }
            status(layout)
        }
        "knowledge-search" => {
            if args.is_empty() || args.len() > 3 {
                return Err("knowledge-search 参数数量错误".into());
            }
            let query = args[0].as_str();
            let family = args.get(1).map(String::as_str).unwrap_or("");
            let limit = parse_limit(args.get(2).map(String::as_str))?;
            search(layout, query, family, limit)
        }
        "knowledge-read" => {
            if args.len() != 1 {
                return Err("knowledge-read 参数数量错误".into());
            }
            read_node(layout, &args[0])
        }
        _ => Err("无此知识库命令".into()),
    }
}

fn parse_limit(raw: Option<&str>) -> Result<usize> {
    match raw.map(str::trim) {
        None | Some("") => Ok(DEFAULT_LIMIT),
        Some(text) => {
            let value: i64 = text.parse().map_err(|_| "limit 参数无效".to_string())?;
            Ok(value.clamp(MIN_LIMIT as i64, MAX_LIMIT as i64) as usize)
        }
    }
}

/// 知识库目录：`<install_root>/04-Setup/knowledge/ctf/main-原理版`。
fn knowledge_root(layout: &Layout) -> PathBuf {
    let mut root = layout.install_root().to_path_buf();
    for part in KNOWLEDGE_DIRS {
        root.push(part);
    }
    root
}

struct Library {
    root: PathBuf,
    index_path: PathBuf,
    nodes_path: PathBuf,
}

fn library(layout: &Layout) -> std::result::Result<Library, String> {
    let root = knowledge_root(layout);
    let principles = root.join(PRINCIPLES_DIR);
    let index_path = principles.join(INDEX_FILE);
    let nodes_path = principles.join(NODES_FILE);
    if !index_path.is_file() || !nodes_path.is_file() {
        return Err(format!(
            "未找到内置知识库（缺少 {PRINCIPLES_DIR}/{INDEX_FILE} 或 {PRINCIPLES_DIR}/{NODES_FILE}）：{}",
            root.display()
        ));
    }
    Ok(Library {
        root,
        index_path,
        nodes_path,
    })
}

/// 知识库可用性、节点数与原理族统计。缺库或索引损坏时返回 `available=false` 与 `error`。
pub fn status(layout: &Layout) -> Result<Value> {
    let root = knowledge_root(layout);
    let root_text = root.to_string_lossy().to_string();
    let lib = match library(layout) {
        Ok(lib) => lib,
        Err(error) => {
            return Ok(json!({
                "available": false,
                "root": root_text,
                "node_count": 0,
                "family_count": 0,
                "families": [],
                "error": error,
            }));
        }
    };
    match load_index(&lib.root, &lib.index_path) {
        Ok(index) => {
            let mut families: Vec<(&str, usize)> = index
                .families
                .iter()
                .map(|(name, ids)| (name.as_str(), ids.len()))
                .collect();
            families.sort_by(|a, b| a.0.cmp(b.0));
            let rows: Vec<Value> = families
                .iter()
                .map(|(name, count)| json!({"name": name, "count": count}))
                .collect();
            Ok(json!({
                "available": true,
                "root": root_text,
                "node_count": index.nodes.len(),
                "family_count": index.families.len(),
                "families": rows,
                "retrieval_mode": index.retrieval_mode.clone(),
                "schema_version": index.schema_version,
            }))
        }
        Err(err) => Ok(json!({
            "available": false,
            "root": root_text,
            "node_count": 0,
            "family_count": 0,
            "families": [],
            "error": err.to_string(),
        })),
    }
}

/// 检索原理节点：中英文分词后在标题/别名/摘要/条件/观察/不变量/失效/适用等字段加权打分。
///
/// `family` 非空时按原理族过滤；`limit` 夹在 `1..=20`；空 query 返回可用性与空结果，不报错。
pub fn search(layout: &Layout, query: &str, family: &str, limit: usize) -> Result<Value> {
    let query = query.trim();
    let family = family.trim();
    let limit = limit.clamp(MIN_LIMIT, MAX_LIMIT);
    let lib = match library(layout) {
        Ok(lib) => lib,
        Err(error) => {
            return Ok(json!({
                "available": false,
                "query": query,
                "count": 0,
                "results": [],
                "error": error,
            }));
        }
    };
    if query.is_empty() {
        return Ok(json!({
            "available": true,
            "query": query,
            "count": 0,
            "results": [],
        }));
    }
    let trimmed_query: String = query.chars().take(MAX_QUERY_CHARS).collect();
    let tokens = tokenize(&trimmed_query);
    if tokens.is_empty() {
        return Ok(json!({
            "available": true,
            "query": query,
            "count": 0,
            "results": [],
        }));
    }
    let index = match load_index(&lib.root, &lib.index_path) {
        Ok(index) => index,
        Err(err) => {
            return Ok(json!({
                "available": false,
                "query": query,
                "count": 0,
                "results": [],
                "error": err.to_string(),
            }));
        }
    };
    let results = search_index(&index, query, &tokens, family, limit);
    let count = results.len();
    Ok(json!({
        "available": true,
        "query": query,
        "count": count,
        "results": results,
    }))
}

/// 读取单个原理节点正文（只读 `CORE-NODES.jsonl`）。
///
/// 编号仅允许 `[A-Za-z0-9_-]`，否则返回“节点编号无效”；找不到返回“未找到知识库节点”。
/// 正文超过 64KB 时截断并在 `meta.truncated` 标注。
pub fn read_node(layout: &Layout, id: &str) -> Result<Value> {
    let id = id.trim();
    if !valid_node_id(id) {
        return Err("知识库节点编号无效".into());
    }
    let lib = library(layout)?;
    let file_meta =
        fs::metadata(&lib.nodes_path).map_err(|e| format!("无法读取知识库节点文件信息：{e}"))?;
    if file_meta.len() > MAX_NODES_BYTES {
        return Err("知识库节点文件过大，已拒绝读取".into());
    }
    let text =
        fs::read_to_string(&lib.nodes_path).map_err(|e| format!("无法读取知识库节点文件：{e}"))?;
    let needle = format!("\"{id}\"");
    let mut found: Option<Value> = None;
    for line in text.lines() {
        if !line.contains(&needle) || !line.contains("\"node_id\"") {
            continue;
        }
        let Ok(node) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if node.get("node_id").and_then(Value::as_str) == Some(id) {
            found = Some(node);
            break;
        }
    }
    let node = found.ok_or_else(|| format!("未找到知识库节点：{id}"))?;
    let title = node
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let family = node
        .get("family")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let rendered = render_node(&node, id, &title, &family);
    let bytes = rendered.len();
    let (content, truncated) = cap_content(&rendered);
    let mut fields: Vec<String> = node
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    fields.sort();
    let meta = json!({
        "node_id": id,
        "title": title.clone(),
        "family": family.clone(),
        "confidence": node.get("confidence").cloned().unwrap_or(Value::Null),
        "support": node.get("support").cloned().unwrap_or(Value::Null),
        "ontology": node.get("ontology").cloned().unwrap_or(Value::Null),
        "fields": fields,
        "truncated": truncated,
        "bytes": bytes,
    });
    Ok(json!({
        "available": true,
        "id": id,
        "title": title,
        "family": family,
        "content": content,
        "meta": meta,
    }))
}

fn valid_node_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && id.chars().any(|c| c.is_ascii_alphanumeric())
}

// ---------------------------------------------------------------------------
// 索引加载与缓存
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct IndexFile {
    #[serde(default)]
    schema_version: Option<u32>,
    #[serde(default)]
    retrieval_mode: String,
    #[serde(default)]
    ranking: BTreeMap<String, f64>,
    #[serde(default)]
    nodes: BTreeMap<String, IndexNode>,
    #[serde(default)]
    families: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    terms: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize, Default)]
struct IndexNode {
    #[serde(default)]
    title: String,
    #[serde(default)]
    family: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    retrieval_summary: String,
    #[serde(default)]
    field_terms: BTreeMap<String, Vec<String>>,
}

struct CachedIndex {
    root: PathBuf,
    len: u64,
    mtime_nanos: u128,
    index: Arc<IndexFile>,
}

fn file_stamp(path: &Path) -> Result<(u64, u128)> {
    let meta = fs::metadata(path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

/// 进程内缓存解析后的索引；索引文件大小或修改时间变化时自动重载。
fn load_index(root: &Path, path: &Path) -> Result<Arc<IndexFile>> {
    let (len, mtime_nanos) = file_stamp(path)?;
    if len > MAX_INDEX_BYTES {
        return Err("知识库索引文件过大，已拒绝读取".into());
    }
    static CACHE: OnceLock<Mutex<Option<CachedIndex>>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.root == root
            && cached.len == len
            && cached.mtime_nanos == mtime_nanos
        {
            return Ok(cached.index.clone());
        }
    }
    let text = fs::read_to_string(path).map_err(|e| format!("无法读取知识库索引：{e}"))?;
    let index: IndexFile =
        serde_json::from_str(&text).map_err(|e| format!("知识库索引解析失败：{e}"))?;
    if index.nodes.is_empty() {
        return Err("知识库索引为空".into());
    }
    let index = Arc::new(index);
    {
        let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(CachedIndex {
            root: root.to_path_buf(),
            len,
            mtime_nanos,
            index: index.clone(),
        });
    }
    Ok(index)
}

// ---------------------------------------------------------------------------
// 分词与检索打分
// ---------------------------------------------------------------------------

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn stop_word(token: &str) -> bool {
    STOP_WORDS.contains(&token)
}

/// 中英文分词：英文按字母开头的单词（含 `_+#.-`），中文按连续汉字段整体（≤6 字）与二元组切分；去停用词。
fn tokenize(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || matches!(chars[i], '_' | '+' | '#' | '.' | '-'))
            {
                i += 1;
            }
            let mut begin = start;
            while begin < i && chars[begin] == '_' {
                begin += 1;
            }
            let mut end = i;
            while end > begin + 1 && matches!(chars[end - 1], '.' | '-' | '+' | '#') {
                end -= 1;
            }
            if end > begin {
                let token: String = chars[begin..end].iter().collect();
                if token.chars().count() >= 2 && !stop_word(&token) {
                    out.insert(token);
                }
            }
        } else if is_cjk(c) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let seg = &chars[start..i];
            if seg.len() >= 2 && seg.len() <= 6 {
                let whole: String = seg.iter().collect();
                if !stop_word(&whole) {
                    out.insert(whole);
                }
            }
            for window in seg.windows(2) {
                let bigram: String = window.iter().collect();
                if !stop_word(&bigram) {
                    out.insert(bigram);
                }
            }
        } else if c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '_' | '.' | '-'))
            {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            if token.chars().count() >= 2 && !stop_word(&token) {
                out.insert(token);
            }
        } else {
            i += 1;
        }
    }
    out.into_iter().collect()
}

fn phrase(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    ',' | '，'
                        | '。'
                        | '；'
                        | ';'
                        | '：'
                        | ':'
                        | '、'
                        | '/'
                        | '\\'
                        | '|'
                        | '('
                        | ')'
                        | '（'
                        | '）'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '【'
                        | '】'
                        | '「'
                        | '」'
                        | '《'
                        | '》'
                        | '"'
                        | '\''
                )
        })
        .collect::<String>()
        .to_lowercase()
}

fn family_matches(selected: &str, node_family: &str) -> bool {
    if selected.is_empty() || selected == "*" || selected.eq_ignore_ascii_case("all") {
        return true;
    }
    node_family.eq_ignore_ascii_case(selected)
}

fn field_weight(index: &IndexFile, field: &str) -> f64 {
    if let Some(weight) = index.ranking.get(field) {
        return *weight;
    }
    match field {
        "title" => 5.0,
        "aliases" => 3.5,
        "summary" => 4.0,
        "observables" => 3.0,
        "invariants" => 2.8,
        "conditions" => 2.0,
        "failure_modes" => 1.7,
        "applicability" => 1.2,
        _ => 0.8,
    }
}

fn derive_field_terms(node: &IndexNode) -> BTreeMap<String, Vec<String>> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), tokenize(&node.title));
    map.insert("aliases".to_string(), tokenize(&node.aliases.join(" ")));
    let mut summary = tokenize(&node.retrieval_summary);
    for token in tokenize(&node.keywords.join(" ")) {
        if !summary.contains(&token) {
            summary.push(token);
        }
    }
    map.insert("summary".to_string(), summary);
    map
}

fn round3(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (value * 1000.0).round() / 1000.0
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

fn node_tags(node: &IndexNode) -> Vec<String> {
    let title = node.title.trim();
    let family = node.family.trim();
    let mut out: Vec<String> = Vec::new();
    for source in [&node.aliases, &node.keywords] {
        for raw in source {
            let tag = raw.trim();
            if tag.is_empty()
                || tag == title
                || tag == family
                || tag.chars().count() > 40
                || out.iter().any(|t| t == tag)
            {
                continue;
            }
            out.push(tag.to_string());
            if out.len() >= TAGS_MAX {
                return out;
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

fn search_index(
    index: &IndexFile,
    query: &str,
    tokens: &[String],
    family: &str,
    limit: usize,
) -> Vec<Value> {
    let token_set: BTreeSet<&str> = tokens.iter().map(String::as_str).collect();
    let lower_query = query.to_lowercase();
    let q_phrase = phrase(query);
    let phrase_chars = q_phrase.chars().count();
    let mut candidates: BTreeSet<&str> = BTreeSet::new();
    for token in tokens {
        if let Some(ids) = index.terms.get(token) {
            for id in ids {
                if index.nodes.contains_key(id.as_str()) {
                    candidates.insert(id.as_str());
                }
            }
        }
    }
    let mut scored: Vec<(f64, &str)> = Vec::new();
    if candidates.is_empty() {
        // 子串回退：索引未收录查询词时，按标题/摘要/别名/关键词是否包含查询串打分。
        for (id, node) in &index.nodes {
            if !family_matches(family, &node.family) {
                continue;
            }
            let title = node.title.to_lowercase();
            let summary = node.retrieval_summary.to_lowercase();
            let aliases = node.aliases.join(" ").to_lowercase();
            let keywords = node.keywords.join(" ").to_lowercase();
            let mut score = 0.0;
            if !title.is_empty() && title.contains(&lower_query) {
                score += 5.0;
            }
            if !summary.is_empty() && summary.contains(&lower_query) {
                score += 3.0;
            }
            if aliases.contains(&lower_query) {
                score += 2.5;
            }
            if keywords.contains(&lower_query) {
                score += 1.5;
            }
            if score == 0.0 {
                let mut hit = 0usize;
                for token in tokens {
                    let needle = token.as_str();
                    if title.contains(needle)
                        || summary.contains(needle)
                        || aliases.contains(needle)
                        || keywords.contains(needle)
                    {
                        hit += 1;
                    }
                }
                if hit > 0 {
                    score = hit as f64 * 1.5;
                }
            }
            if score > 0.0 {
                scored.push((score, id.as_str()));
            }
        }
    } else {
        for id in candidates {
            let Some(node) = index.nodes.get(id) else {
                continue;
            };
            if !family_matches(family, &node.family) {
                continue;
            }
            let derived;
            let field_terms: &BTreeMap<String, Vec<String>> = if node.field_terms.is_empty() {
                derived = derive_field_terms(node);
                &derived
            } else {
                &node.field_terms
            };
            let mut score = 0.0f64;
            let mut matched: BTreeSet<&str> = BTreeSet::new();
            for (field, terms) in field_terms {
                let mut hits: BTreeSet<&str> = BTreeSet::new();
                for term in terms {
                    if token_set.contains(term.as_str()) {
                        hits.insert(term.as_str());
                    }
                }
                if hits.is_empty() {
                    continue;
                }
                score += hits.len() as f64 * field_weight(index, field);
                matched.extend(hits);
            }
            if matched.is_empty() {
                continue;
            }
            let coverage = matched.len() as f64 / token_set.len().max(1) as f64;
            score += coverage * 2.5;
            if phrase_chars >= 3 {
                let mut phrase_fields = 0usize;
                if phrase(&node.title).contains(&q_phrase) {
                    phrase_fields += 1;
                }
                if phrase(&node.retrieval_summary).contains(&q_phrase) {
                    phrase_fields += 1;
                }
                if !node.aliases.is_empty() && phrase(&node.aliases.join(" ")).contains(&q_phrase) {
                    phrase_fields += 1;
                }
                if !node.keywords.is_empty() && phrase(&node.keywords.join(" ")).contains(&q_phrase)
                {
                    phrase_fields += 1;
                }
                if phrase_fields > 0 {
                    score += 4.0 + (phrase_fields as f64 * 0.5).min(2.0);
                }
            }
            if node.title.trim().to_lowercase() == lower_query {
                score += 5.0;
            }
            if score > 0.0 {
                scored.push((score, id));
            }
        }
    }
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(b.1))
    });
    scored.truncate(limit);
    scored
        .into_iter()
        .map(|(score, id)| {
            let node = &index.nodes[id];
            let mut item = json!({
                "id": id,
                "title": node.title.clone(),
                "family": node.family.clone(),
                "summary": clip_chars(&node.retrieval_summary, SUMMARY_MAX_CHARS),
                "score": round3(score),
            });
            let tags = node_tags(node);
            if !tags.is_empty() {
                item["tags"] = json!(tags);
            }
            item
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 节点正文渲染与截断
// ---------------------------------------------------------------------------

const NODE_SECTIONS: &[(&str, &str)] = &[
    ("scope", "适用范围"),
    ("retrieval_summary", "检索摘要"),
    ("conditions", "成立条件"),
    ("mechanism", "机制"),
    ("explanation", "机制说明"),
    ("observables", "观察信号"),
    ("invariants", "必须保持的不变量"),
    ("failure_modes", "失效模式"),
    ("preconditions", "前置条件"),
    ("applicable_when", "适用场景"),
    ("not_applicable_when", "不适用场景"),
    ("applicability", "边界与适用性"),
    ("derivation", "推导"),
    ("derivation_steps", "推导步骤"),
    ("evidence", "证据"),
    ("content", "节点正文"),
    ("body", "节点正文"),
];

fn render_node(node: &Value, id: &str, title: &str, family: &str) -> String {
    let mut out = String::new();
    let heading = if title.is_empty() { id } else { title };
    out.push_str(&format!("# {heading}\n\n"));
    let mut meta_parts = vec![format!("节点：{id}")];
    if !family.is_empty() {
        meta_parts.push(format!("族：{family}"));
    }
    if let Some(confidence) = node.get("confidence").and_then(Value::as_str)
        && !confidence.trim().is_empty()
    {
        meta_parts.push(format!("置信：{}", confidence.trim()));
    }
    if let Some(support) = node.get("support")
        && support.is_number()
    {
        meta_parts.push(format!("支持度：{support}"));
    }
    out.push_str(&meta_parts.join("　"));
    out.push('\n');
    for (key, label) in NODE_SECTIONS {
        let Some(value) = node.get(*key) else {
            continue;
        };
        if let Some(section) = render_section(value) {
            out.push_str("\n## ");
            out.push_str(label);
            out.push('\n');
            out.push_str(&section);
            out.push('\n');
        }
    }
    out
}

fn render_section(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Array(items) => {
            let lines: Vec<String> = items
                .iter()
                .filter_map(|item| match item {
                    Value::String(text) => {
                        let trimmed = text.trim();
                        (!trimmed.is_empty()).then(|| format!("- {trimmed}"))
                    }
                    Value::Number(number) => Some(format!("- {number}")),
                    Value::Bool(flag) => Some(format!("- {flag}")),
                    Value::Object(_) => serde_json::to_string(item).ok().map(|s| format!("- {s}")),
                    _ => None,
                })
                .collect();
            if lines.is_empty() {
                None
            } else {
                Some(lines.join("\n"))
            }
        }
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Object(map) => {
            if map.is_empty() {
                None
            } else {
                serde_json::to_string_pretty(value).ok()
            }
        }
        Value::Null => None,
    }
}

fn cap_content(text: &str) -> (String, bool) {
    if text.len() <= MAX_CONTENT_BYTES {
        return (text.to_string(), false);
    }
    let budget = MAX_CONTENT_BYTES.saturating_sub(TRUNCATED_MARK.len());
    let mut end = budget.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + TRUNCATED_MARK.len());
    out.push_str(&text[..end]);
    out.push_str(TRUNCATED_MARK);
    (out, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
    };

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "ccb-knowledge-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ccb-knowledge-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn layout_for(root: &Path) -> Layout {
        Layout::resolve_with(&root.join("app").join("ccb-desktop.exe"), None)
    }

    fn write(path: &Path, data: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, data).unwrap();
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn fixture_index() -> Value {
        json!({
            "schema_version": 4,
            "retrieval_mode": "field-aware-lexical",
            "ranking": {
                "title": 5.0,
                "aliases": 3.5,
                "summary": 4.0,
                "conditions": 2.0,
            },
            "count": 3,
            "fields": ["node_id", "title", "family", "retrieval_summary"],
            "nodes": {
                "principle-0001": {
                    "line": 1,
                    "title": "堆溢出覆盖返回地址",
                    "family": "binary.stack",
                    "keywords": ["堆溢出", "返回地址"],
                    "aliases": ["堆溢出", "heap overflow"],
                    "retrieval_summary": "binary.stack｜堆溢出覆盖返回地址｜前提：存在堆溢出",
                    "field_terms": {
                        "title": ["堆溢", "溢出", "堆溢出", "返回", "地址", "返回地址"],
                        "aliases": ["heap", "overflow"],
                        "summary": ["堆溢", "溢出", "堆溢出"],
                        "conditions": ["堆溢", "溢出"]
                    }
                },
                "principle-0002": {
                    "line": 2,
                    "title": "AES 密钥恢复",
                    "family": "crypto.aes",
                    "keywords": ["aes", "密钥"],
                    "aliases": ["AES 密钥恢复", "轮密钥复用"],
                    "retrieval_summary": "crypto.aes｜AES 密钥恢复｜前提：轮密钥复用",
                    "field_terms": {
                        "title": ["aes", "密钥", "恢复"],
                        "summary": ["密钥", "轮密钥", "复用"]
                    }
                },
                "principle-0003": {
                    "line": 3,
                    "title": "格式化字符串泄漏",
                    "family": "binary.fmt",
                    "keywords": ["格式化字符串", "泄漏"],
                    "aliases": ["格式化字符串"],
                    "retrieval_summary": "binary.fmt｜格式化字符串泄漏",
                    "field_terms": {
                        "title": ["格式", "式化", "化字", "字符", "符串", "格式化字符串"],
                        "summary": ["泄漏"]
                    }
                }
            },
            "families": {
                "binary.stack": ["principle-0001"],
                "crypto.aes": ["principle-0002"],
                "binary.fmt": ["principle-0003"]
            },
            "terms": {
                "堆溢": ["principle-0001"],
                "溢出": ["principle-0001"],
                "堆溢出": ["principle-0001"],
                "返回": ["principle-0001"],
                "地址": ["principle-0001"],
                "返回地址": ["principle-0001"],
                "heap": ["principle-0001"],
                "overflow": ["principle-0001"],
                "aes": ["principle-0002"],
                "密钥": ["principle-0002"],
                "轮密钥": ["principle-0002"],
                "复用": ["principle-0002"],
                "恢复": ["principle-0002"],
                "格式": ["principle-0003"],
                "式化": ["principle-0003"],
                "化字": ["principle-0003"],
                "字符": ["principle-0003"],
                "符串": ["principle-0003"],
                "格式化字符串": ["principle-0003"],
                "泄漏": ["principle-0003"]
            }
        })
    }

    fn fixture_nodes() -> String {
        let big = "长".repeat(200_000);
        let rows = [
            json!({
                "node_id": "principle-0001",
                "title": "堆溢出覆盖返回地址",
                "family": "binary.stack",
                "scope": "二进制对象、内存与控制流",
                "conditions": ["存在堆溢出", "返回地址位于堆块之后"],
                "explanation": "堆溢出可覆盖返回地址。",
                "evidence": "观察返回地址被覆盖。",
                "derivation": "先定位偏移再写入地址。",
                "applicability": "适用于无保护堆。",
                "support": 9,
                "confidence": "curated",
                "ontology": {"domain": "binary", "family": "binary.stack"},
                "preconditions": ["堆块可写"],
                "observables": ["返回地址变化"],
                "invariants": ["堆块大小一致"],
                "mechanism": "覆盖返回地址控制流",
                "derivation_steps": ["定位偏移", "写入地址"],
                "failure_modes": ["Canary 触发"],
                "applicable_when": ["存在溢出"],
                "not_applicable_when": ["全保护开启"],
                "retrieval_summary": "binary.stack｜堆溢出覆盖返回地址｜前提：存在堆溢出"
            }),
            json!({
                "node_id": "principle-0002",
                "title": "AES 密钥恢复",
                "family": "crypto.aes",
                "conditions": ["轮密钥复用"],
                "explanation": "AES 轮密钥复用可恢复主密钥。",
                "support": 7,
                "confidence": "curated"
            }),
            json!({
                "node_id": "principle-big",
                "title": "超长节点",
                "family": "binary.stack",
                "content": big
            }),
        ];
        let mut text = String::new();
        for row in rows {
            text.push_str(&serde_json::to_string(&row).unwrap());
            text.push('\n');
        }
        text
    }

    fn fixture() -> Temp {
        let temp = Temp::new();
        let dir = temp
            .path()
            .join("04-Setup")
            .join("knowledge")
            .join("ctf")
            .join("main-原理版")
            .join("principles");
        write(
            &dir.join("RETRIEVAL-INDEX.json"),
            &serde_json::to_string_pretty(&fixture_index()).unwrap(),
        );
        write(&dir.join("CORE-NODES.jsonl"), &fixture_nodes());
        temp
    }

    #[test]
    fn status_reports_counts_and_families() -> Result<()> {
        let temp = fixture();
        let layout = layout_for(temp.path());
        let value = status(&layout)?;
        assert_eq!(value["available"], true);
        assert_eq!(value["node_count"], 3);
        assert_eq!(value["family_count"], 3);
        assert_eq!(value["retrieval_mode"], "field-aware-lexical");
        let root = value["root"].as_str().unwrap();
        assert!(root.ends_with("main-原理版"), "root={root}");
        let families = value["families"].as_array().unwrap();
        assert_eq!(families.len(), 3);
        let stack = families
            .iter()
            .find(|row| row["name"] == "binary.stack")
            .unwrap();
        assert_eq!(stack["count"], 1);
        // 按名称排序，输出稳定。
        let names: Vec<&str> = families
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["binary.fmt", "binary.stack", "crypto.aes"]);
        Ok(())
    }

    #[test]
    fn search_ranks_and_filters_results() -> Result<()> {
        let temp = fixture();
        let layout = layout_for(temp.path());
        let value = search(&layout, "堆溢出", "", 5)?;
        assert_eq!(value["available"], true);
        assert_eq!(value["query"], "堆溢出");
        assert_eq!(value["count"], 1);
        let first = &value["results"][0];
        assert_eq!(first["id"], "principle-0001");
        assert_eq!(first["title"], "堆溢出覆盖返回地址");
        assert_eq!(first["family"], "binary.stack");
        assert!(first["summary"].as_str().unwrap().contains("堆溢出"));
        assert!(first["score"].as_f64().unwrap() > 0.0);
        let tags: Vec<&str> = first["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(tags.contains(&"heap overflow"), "tags={tags:?}");
        assert!(!tags.contains(&"堆溢出覆盖返回地址"), "标题不进标签");

        // 英文分词（大小写不敏感）命中同一节点。
        let english = search(&layout, "HEAP overflow", "", 5)?;
        assert_eq!(english["results"][0]["id"], "principle-0001");

        // 中文连续查询按二元组命中格式化字符串节点。
        let fmt = search(&layout, "格式化字符串", "", 5)?;
        assert_eq!(fmt["results"][0]["id"], "principle-0003");

        // 多词查询同时返回两个节点，按 limit 截断并夹到 1..=20。
        let both = search(&layout, "堆溢出 aes", "", 5)?;
        assert_eq!(both["count"], 2);
        let clamped = search(&layout, "堆溢出 aes", "", 0)?;
        assert_eq!(clamped["count"], 1, "limit 0 夹到 1");
        let capped = search(&layout, "堆溢出 aes", "", 999)?;
        assert_eq!(capped["count"], 2, "limit 上限不影响少量结果");

        // family 过滤：不匹配则为 0；匹配则保留；all/* 视为不过滤。
        let wrong = search(&layout, "aes 密钥", "binary.stack", 5)?;
        assert_eq!(wrong["count"], 0);
        assert_eq!(wrong["available"], true);
        let right = search(&layout, "堆溢出", "binary.stack", 5)?;
        assert_eq!(right["count"], 1);
        let all = search(&layout, "堆溢出", "all", 5)?;
        assert_eq!(all["count"], 1);

        // 空 query 与纯停用词/标点：可用但不报错、无结果。
        let empty = search(&layout, "   ", "", 5)?;
        assert_eq!(empty["available"], true);
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["results"], json!([]));
        let stop = search(&layout, "原理 条件 ？？", "", 5)?;
        assert_eq!(stop["available"], true);
        assert_eq!(stop["count"], 0);

        // 路径穿越样式的查询只是普通文本，不读写任何路径。
        let traversal = search(&layout, "../../RETRIEVAL-INDEX.json", "", 5)?;
        assert_eq!(traversal["available"], true);
        assert!(traversal["results"].as_array().is_some());

        // 子串回退：索引词表里没有的新词仍可按标题/摘要包含关系命中。
        let fallback = search(&layout, "格式化字符串泄漏", "", 5)?;
        assert!(fallback["count"].as_u64().unwrap() >= 1);
        let unknown = search(&layout, "zzzz-not-exists", "", 5)?;
        assert_eq!(unknown["count"], 0);
        Ok(())
    }

    #[test]
    fn read_node_returns_content_meta_and_caps_size() -> Result<()> {
        let temp = fixture();
        let layout = layout_for(temp.path());
        let value = read_node(&layout, "principle-0001")?;
        assert_eq!(value["available"], true);
        assert_eq!(value["id"], "principle-0001");
        assert_eq!(value["title"], "堆溢出覆盖返回地址");
        assert_eq!(value["family"], "binary.stack");
        let content = value["content"].as_str().unwrap();
        assert!(content.starts_with("# 堆溢出覆盖返回地址"), "{content}");
        assert!(content.contains("## 成立条件"));
        assert!(content.contains("- 存在堆溢出"));
        assert!(content.contains("堆溢出可覆盖返回地址。"));
        assert!(content.contains("## 必须保持的不变量"));
        assert!(content.contains("## 观察信号"));
        assert_eq!(value["meta"]["truncated"], false);
        assert_eq!(value["meta"]["confidence"], "curated");
        assert_eq!(value["meta"]["support"], 9);
        assert_eq!(value["meta"]["ontology"]["domain"], "binary");
        let fields: Vec<&str> = value["meta"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(fields.contains(&"explanation"));
        assert!(fields.contains(&"conditions"));

        // 超长正文按 64KB 截断并标注。
        let big = read_node(&layout, "principle-big")?;
        let big_content = big["content"].as_str().unwrap();
        assert_eq!(big["meta"]["truncated"], true);
        assert!(
            big_content.len() <= MAX_CONTENT_BYTES,
            "len={}",
            big_content.len()
        );
        assert!(big_content.ends_with("已截断）"));
        assert!(big["meta"]["bytes"].as_u64().unwrap() > MAX_CONTENT_BYTES as u64);

        // 不存在的节点返回明确错误。
        let missing = read_node(&layout, "principle-9999").unwrap_err();
        assert!(
            missing.to_string().contains("未找到知识库节点"),
            "{missing}"
        );

        // 路径穿越与非法编号一律拒绝（白名单字符）。
        for bad in [
            "",
            " ",
            "..",
            "../RETRIEVAL-INDEX",
            "principle-0001/../x",
            "principle-0001\\x",
            "principle 0001",
            "principle.0001",
            "principle/0001",
            "../../CORE-NODES",
            "节点-1",
            &"a".repeat(MAX_ID_LEN + 1),
        ] {
            let err = read_node(&layout, bad).unwrap_err();
            assert!(
                err.to_string().contains("编号无效"),
                "bad={bad:?} err={err}"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_library_reports_unavailable_or_clear_error() -> Result<()> {
        let temp = Temp::new();
        let layout = layout_for(temp.path());
        let value = status(&layout)?;
        assert_eq!(value["available"], false);
        assert_eq!(value["node_count"], 0);
        assert_eq!(value["family_count"], 0);
        assert_eq!(value["families"], json!([]));
        let error = value["error"].as_str().unwrap();
        assert!(error.contains("未找到内置知识库"), "{error}");
        assert!(value["root"].as_str().unwrap().ends_with("main-原理版"));

        let searched = search(&layout, "堆溢出", "", 5)?;
        assert_eq!(searched["available"], false);
        assert_eq!(searched["count"], 0);
        assert_eq!(searched["results"], json!([]));
        assert!(
            searched["error"]
                .as_str()
                .unwrap()
                .contains("未找到内置知识库")
        );

        let read = read_node(&layout, "principle-0001").unwrap_err();
        assert!(read.to_string().contains("未找到内置知识库"), "{read}");

        // 只有节点文件、缺索引文件也视为不可用。
        let dir = temp
            .path()
            .join("04-Setup")
            .join("knowledge")
            .join("ctf")
            .join("main-原理版")
            .join("principles");
        write(&dir.join("CORE-NODES.jsonl"), "");
        let value = status(&layout)?;
        assert_eq!(value["available"], false);
        assert!(
            value["error"]
                .as_str()
                .unwrap()
                .contains("RETRIEVAL-INDEX.json")
        );
        Ok(())
    }

    #[test]
    fn corrupt_index_reports_error_without_panic() -> Result<()> {
        let temp = Temp::new();
        let dir = temp
            .path()
            .join("04-Setup")
            .join("knowledge")
            .join("ctf")
            .join("main-原理版")
            .join("principles");
        write(&dir.join("RETRIEVAL-INDEX.json"), "{not json");
        write(&dir.join("CORE-NODES.jsonl"), "");
        let layout = layout_for(temp.path());
        let value = status(&layout)?;
        assert_eq!(value["available"], false);
        assert!(value["error"].as_str().unwrap().contains("解析失败"));
        let searched = search(&layout, "堆溢出", "", 5)?;
        assert_eq!(searched["available"], false);
        assert!(searched["error"].as_str().unwrap().contains("解析失败"));
        Ok(())
    }

    #[test]
    fn request_routes_ops_and_validates_args() -> Result<()> {
        let temp = fixture();
        let layout = layout_for(temp.path());

        let st = request_at(&layout, "knowledge-status", &[])?;
        assert_eq!(st["available"], true);
        assert!(request_at(&layout, "knowledge-status", &args(&["1"])).is_err());

        let one = request_at(&layout, "knowledge-search", &args(&["堆溢出"]))?;
        assert_eq!(one["count"], 1);
        let two = request_at(
            &layout,
            "knowledge-search",
            &args(&["堆溢出", "binary.stack"]),
        )?;
        assert_eq!(two["count"], 1);
        let three = request_at(
            &layout,
            "knowledge-search",
            &args(&["堆溢出 aes", "", "10"]),
        )?;
        assert_eq!(three["count"], 2);
        let empty_query = request_at(&layout, "knowledge-search", &args(&[""]))?;
        assert_eq!(empty_query["available"], true);
        assert_eq!(empty_query["count"], 0);

        // 参数数量与 limit 校验。
        assert!(request_at(&layout, "knowledge-search", &[]).is_err());
        assert!(
            request_at(
                &layout,
                "knowledge-search",
                &args(&["a", "b", "1", "extra"])
            )
            .is_err()
        );
        let bad_limit = request_at(&layout, "knowledge-search", &args(&["堆溢出", "", "x"]));
        assert!(bad_limit.unwrap_err().to_string().contains("limit"));

        let read = request_at(&layout, "knowledge-read", &args(&["principle-0002"]))?;
        assert_eq!(read["id"], "principle-0002");
        assert!(request_at(&layout, "knowledge-read", &[]).is_err());
        assert!(request_at(&layout, "knowledge-read", &args(&["a", "b"])).is_err());
        assert!(request_at(&layout, "knowledge-unknown", &[]).is_err());
        Ok(())
    }

    #[test]
    fn tokenizer_handles_chinese_and_english() {
        let tokens = tokenize("堆溢出 overflow the RETURN address？");
        assert!(tokens.contains(&"堆溢".to_string()));
        assert!(tokens.contains(&"溢出".to_string()));
        assert!(tokens.contains(&"堆溢出".to_string()));
        assert!(tokens.contains(&"overflow".to_string()));
        assert!(tokens.contains(&"return".to_string()));
        assert!(tokens.contains(&"address".to_string()));
        assert!(!tokens.contains(&"the".to_string()), "停用词被过滤");
        assert!(!tokens.contains(&"堆".to_string()), "单字不入选");
        // 长中文段只取二元组，不再保留整段。
        let long = tokenize("分配器元数据与对象布局不一致");
        assert!(long.contains(&"分配".to_string()));
        assert!(long.contains(&"一致".to_string()));
        assert!(!long.contains(&"分配器元数据与对象布局不一致".to_string()));
    }

    #[test]
    fn content_cap_helpers() {
        let (text, truncated) = cap_content("short");
        assert_eq!(text, "short");
        assert!(!truncated);
        let long = "字".repeat(MAX_CONTENT_BYTES);
        let (capped, truncated) = cap_content(&long);
        assert!(truncated);
        assert!(capped.len() <= MAX_CONTENT_BYTES);
        assert!(capped.ends_with("已截断）"));
    }

    /// 真实安装目录冒烟（需手动运行）：设置 `CCB_ZC_ROOT` 指向含 `04-Setup/knowledge` 的根目录。
    #[test]
    #[ignore = "需要真实安装目录：设置 CCB_ZC_ROOT 后手动运行"]
    fn live_knowledge_smoke() {
        let Ok(root) = std::env::var("CCB_ZC_ROOT") else {
            println!("跳过：未设置 CCB_ZC_ROOT");
            return;
        };
        let layout = Layout::resolve_with(
            &Path::new(&root)
                .join("02-Control")
                .join("app")
                .join("ccb-desktop.exe"),
            None,
        );
        let started = std::time::Instant::now();
        let st = status(&layout).unwrap();
        println!(
            "status({}ms): available={} root={} node_count={} family_count={}",
            started.elapsed().as_millis(),
            st["available"],
            st["root"],
            st["node_count"],
            st["family_count"]
        );
        assert_eq!(st["available"], true, "status={st}");
        let started = std::time::Instant::now();
        let res = search(&layout, "堆溢出 返回地址", "", 5).unwrap();
        println!(
            "search({}ms): count={} top={}",
            started.elapsed().as_millis(),
            res["count"],
            serde_json::to_string(&res["results"][0]).unwrap_or_default()
        );
        assert!(res["count"].as_u64().unwrap() >= 1, "res={res}");
        let started = std::time::Instant::now();
        let warm = search(&layout, "aes 密钥", "", 3).unwrap();
        println!(
            "search_warm({}ms): count={} top_id={}",
            started.elapsed().as_millis(),
            warm["count"],
            warm["results"][0]["id"]
        );
        let id = res["results"][0]["id"].as_str().unwrap().to_string();
        let node = read_node(&layout, &id).unwrap();
        println!(
            "read({}): title={} bytes={} truncated={}",
            id,
            node["title"],
            node["content"].as_str().unwrap().len(),
            node["meta"]["truncated"]
        );
        assert!(node["content"].as_str().unwrap().len() > 50);
    }
}
