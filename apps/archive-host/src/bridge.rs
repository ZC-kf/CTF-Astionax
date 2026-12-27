//! Local MCP stdio transport. Commands from the wire are data, never operator commands.
use super::*;
use std::io::{BufRead, Read, Write};
fn error(id: Value, code: i32, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}
fn catalog() -> Value {
    let empty = json!({"type":"object","properties":{},"additionalProperties":false});
    let cursor = json!({"type":"string","pattern":"^[0-9a-f]{32}$","description":"上页返回的 next_cursor，仅在当前会话中有效。失效后重新读取第一页。"});
    json!({"tools":[
        {"name":"contest_status","description":"已授权赛事的本机时间和题目数","inputSchema":empty},
        {"name":"tasks_list","description":"按本地题号升序读取复核状态，每页最多 100 项。续读只需 cursor。manual 为未结束的人工复核，receipt 为回执待核。","inputSchema":{"type":"object","properties":{"filter":{"type":"string","enum":["all","manual","receipt"]},"cursor":cursor,"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}},
        {"name":"billing_summary","description":"已归属用量与按币种区分的百万分之一原币金额","inputSchema":empty},
        {"name":"task_timeline","description":"按修订号从新到旧，每页最多 50 条元数据。续读需相同 task 和 cursor，无正文。","inputSchema":{"type":"object","properties":{"task":{"type":"string","pattern":"^[a-z0-9_-]{1,48}$"},"cursor":cursor,"limit":{"type":"integer","minimum":1,"maximum":50}},"required":["task"],"additionalProperties":false}}
    ]})
}
pub(super) async fn run(id: &str) -> Result<()> {
    win::pipe_name(id)?;
    let stdin = std::io::stdin();
    let mut lines = stdin.lock();
    let mut token: Option<String> = None;
    let mut ready = false;
    let mut count = 0;
    loop {
        let mut bytes = vec![];
        let n = Read::by_ref(&mut lines)
            .take(65537)
            .read_until(b'\n', &mut bytes)?;
        if n == 0 || n > 65536 {
            break;
        }
        let wire: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                println!("{}", error(Value::Null, -32700, "Invalid JSON"));
                continue;
            }
        };
        if wire["jsonrpc"] != "2.0" || !wire["method"].is_string() {
            println!("{}", error(Value::Null, -32600, "Invalid request"));
            continue;
        }
        let method = wire["method"].as_str().unwrap_or("");
        if wire.get("id").is_none() {
            if method == "notifications/initialized"
                && !ready
                && let Some(secret) = token.as_ref()
            {
                request(id, "bridge-ready", std::slice::from_ref(secret)).await?;
                ready = true
            }
            continue;
        }
        let msg_id = wire["id"].clone();
        if !(msg_id.is_number() || msg_id.is_string()) {
            println!("{}", error(Value::Null, -32600, "Invalid id"));
            continue;
        }
        count += 1;
        if count > 10000 {
            break;
        }
        let params = &wire["params"];
        let result = match method {
            "initialize" if token.is_none() => {
                let Some(name) = params["clientInfo"]["name"].as_str() else {
                    println!("{}", error(msg_id, -32602, "Missing clientInfo"));
                    continue;
                };
                let protocol = params["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"].contains(v)
                    })
                    .unwrap_or("2025-11-25");
                let grant = request(
                    id,
                    "bridge-register",
                    &[
                        name.chars().take(60).collect(),
                        params["clientInfo"]["version"]
                            .as_str()
                            .unwrap_or("")
                            .chars()
                            .take(30)
                            .collect(),
                        protocol.to_string(),
                    ],
                )
                .await?;
                token = Some(grant["token"].as_str().ok_or("未注册")?.to_owned());
                json!({"protocolVersion":protocol,"capabilities":{"tools":{"listChanged":false}},
                    "serverInfo":{"name":"ccb-archive","version":env!("CARGO_PKG_VERSION")},
                    "instructions":format!("请在本机档案台设置中核对会话 {} 后授权，只能读取已批准赛事的摘要。",grant["code"])})
            }
            "ping" => json!({}),
            _ if !ready => {
                println!("{}", error(msg_id, -32002, "Complete initialization first"));
                continue;
            }
            "tools/list" => catalog(),
            "tools/call" => {
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let op = params["name"].as_str().unwrap_or("");
                if !matches!(
                    op,
                    "contest_status" | "billing_summary" | "task_timeline" | "tasks_list"
                ) || !args.is_object()
                {
                    if let Some(t) = token.as_ref() {
                        // Audit a fixed reason without forwarding untrusted names or arguments.
                        let _ = request(
                            id,
                            "bridge-read",
                            &[t.clone(), "unsupported".into(), "{}".into()],
                        )
                        .await;
                    }
                    println!(
                        "{}",
                        error(msg_id, -32602, "Unknown tool or invalid arguments")
                    );
                    continue;
                }
                let t = token.as_ref().ok_or("会话未初始化")?;
                match request(
                    id,
                    "bridge-read",
                    &[t.clone(), op.to_owned(), args.to_string()],
                )
                .await
                {
                    Ok(v) => {
                        json!({"content":[{"type":"text","text":v.to_string()}],"isError":false})
                    }
                    Err(e) if e.to_string() == pages::PAGE_ERROR => {
                        json!({"content":[{"type":"text","text":"分页已失效或资料已更新。请清除 cursor，从第一页重新读取。"}],"isError":true})
                    }
                    Err(_) => {
                        json!({"content":[{"type":"text","text":"未授权、已过期、限流或资料不可用，请在本机核查。"}],"isError":true})
                    }
                }
            }
            _ => {
                println!("{}", error(msg_id, -32601, "Method not found"));
                continue;
            }
        };
        println!("{}", json!({"jsonrpc":"2.0","id":msg_id,"result":result}));
        std::io::stdout().flush()?;
    }
    if let Some(t) = token {
        let _ = request(id, "bridge-close", &[t]).await;
    }
    Ok(())
}
