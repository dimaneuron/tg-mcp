//! Minimal MCP (Model Context Protocol) implementation over stdio JSON-RPC.

use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::telegram::{Telegram, ToolResult};

const EMPTY_SCHEMA: &str = "{\"type\":\"object\",\"properties\":{}}";

fn tools() -> Vec<Value> {
    vec![
        json!({
            "name": "tl_search",
            "description": "Search the raw Telegram API schema (TL) for functions and types. Use it to discover what can be called via the invoke tool.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Case-insensitive substring of a function/type name, e.g. \"channel\" or \"JoinChannel\"" },
                    "limit": { "type": "integer", "description": "Max results (default 20)" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "invoke",
            "description": "Invoke ANY raw Telegram MTProto function by name with JSON parameters (schema-driven). Abstract types need \"@type\" naming the constructor, e.g. {\"id\": {\"@type\": \"InputPeerChannel\", \"channel_id\": 123, \"access_hash\": \"456\"}}. See tl_search for names and signatures. bytes/hex fields take base64/hex strings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "function": { "type": "string", "description": "Full function name, e.g. channels.InviteToChannel" },
                    "params": { "type": "object", "description": "Parameters as JSON (optional ones may be omitted)" }
                },
                "required": ["function"]
            }
        }),
        json!({
            "name": "whoami",
            "description": "Get the authorized Telegram account (id, name, username, phone).",
            "inputSchema": serde_json::from_str::<Value>(EMPTY_SCHEMA).unwrap()
        }),
        json!({
            "name": "list_dialogs",
            "description": "List recent chats (users, groups, channels) of the account.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Max dialogs to return (default 30)" }
                }
            }
        }),
        json!({
            "name": "get_history",
            "description": "Read recent messages of a chat. Peer can be a chat name, @username or numeric id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "peer": { "type": "string", "description": "Chat name, @username or numeric id" },
                    "limit": { "type": "integer", "description": "Max messages (default 20)" }
                },
                "required": ["peer"]
            }
        }),
        json!({
            "name": "send_message",
            "description": "Send a text message to a chat (user, group or channel you have access to).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "peer": { "type": "string", "description": "Chat name, @username or numeric id" },
                    "text": { "type": "string", "description": "Message text" }
                },
                "required": ["peer", "text"]
            }
        }),
        json!({
            "name": "create_channel",
            "description": "Create a broadcast channel where this account is the owner.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Channel title" },
                    "about": { "type": "string", "description": "Channel description (optional)" }
                },
                "required": ["title"]
            }
        }),
    ]
}

pub async fn run(
    client: Arc<tg_mcp_client::Client>,
    raw: Arc<crate::raw::RawInvoker>,
) -> Result<(), Box<dyn std::error::Error>> {
    let tg = Telegram::new(Arc::clone(&client));
    let stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut lines = stdin.lines();

    eprintln!("tg-mcp-server: serving MCP over stdio");

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let id = request.get("id").cloned();

        // Notifications (no id) get no response.
        if id.is_none() {
            continue;
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": request
                        .pointer("/params/protocolVersion")
                        .cloned()
                        .unwrap_or_else(|| json!("2025-06-18")),
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "tg-mcp-server", "version": env!("CARGO_PKG_VERSION") }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": tools()
                }
            }),
            "tools/call" => {
                let name = request
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let args = request
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                let result: ToolResult = match name.as_str() {
                    "tl_search" => {
                        let query = arg_str(&args, "query").unwrap_or_default();
                        Ok(raw.schema.search(&query, arg_u32(&args, "limit", 20)))
                    }
                    "invoke" => {
                        let function = arg_str(&args, "function");
                        match function {
                            Some(f) => raw
                                .invoke(&f, args.get("params").cloned().unwrap_or_else(|| json!({})))
                                .await,
                            None => Err("missing required argument: function".into()),
                        }
                    }
                    "whoami" => tg.whoami().await,
                    "list_dialogs" => {
                        tg.list_dialogs(arg_u32(&args, "limit", 30)).await
                    }
                    "get_history" => {
                        let peer = arg_str(&args, "peer");
                        let limit = arg_u32(&args, "limit", 20);
                        match peer {
                            Some(p) => tg.get_history(&p, limit).await,
                            None => Err("missing required argument: peer".into()),
                        }
                    }
                    "send_message" => {
                        let (peer, text) = (arg_str(&args, "peer"), arg_str(&args, "text"));
                        match (peer, text) {
                            (Some(p), Some(t)) => tg.send_message(&p, &t).await,
                            (None, _) => Err("missing required argument: peer".into()),
                            (_, None) => Err("missing required argument: text".into()),
                        }
                    }
                    "create_channel" => {
                        let title = arg_str(&args, "title");
                        match title {
                            Some(t) => tg.create_channel(&t, &arg_str(&args, "about").unwrap_or_default()).await,
                            None => Err("missing required argument: title".into()),
                        }
                    }
                    other => Err(format!("unknown tool: {other}")),
                };

                match result {
                    Ok(value) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": serde_json::to_string(&value)? }],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": err }],
                            "isError": true
                        }
                    }),
                }
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {other}") }
            }),
        };

        stdout.write_all(response.to_string().as_bytes()).await?;
        stdout.write_all(b"\n").await?;
        stdout.flush().await?;
    }
    Ok(())
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string())
}

fn arg_u32(args: &Value, key: &str, default: u32) -> u32 {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|v| v.min(u32::MAX as u64) as u32)
        .unwrap_or(default)
}
