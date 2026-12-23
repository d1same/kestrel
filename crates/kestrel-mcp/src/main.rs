//! Kestrel Model Context Protocol (MCP) Server (JSON-RPC 2.0 over stdio).
//! Exposes safe read-only fleet diagnostics (`kestrel_list_devices`, `kestrel_get_device_metrics`,
//! `kestrel_get_event_logs`, `kestrel_get_disk_health`, `kestrel_list_patches`) plus
//! **human-in-the-loop approval** workflows (`kestrel_request_script_approval`,
//! `kestrel_request_action_approval`, `kestrel_check_approval`) so AI assistants can never run
//! mutating commands without an Admin explicitly clicking Approve in the Kestrel Dashboard.

use anyhow::Result;
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

#[derive(Parser, Debug)]
#[command(
    name = "kestrel-mcp",
    about = "MCP stdio server for Kestrel Remote Desktop & Fleet RMM (with human-in-the-loop approvals)"
)]
struct Cli {
    /// Kestrel server base URL (e.g. https://remote.example.com)
    #[arg(long, env = "KESTREL_SERVER_URL", default_value = "http://127.0.0.1:8443")]
    server: String,

    /// Scoped Kestrel API token (`ksl_tok_...`) created in Settings -> API Tokens
    #[arg(long, env = "KESTREL_API_TOKEN")]
    token: String,
}

#[derive(Debug, Deserialize)]
struct JsonRpcReq {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResp {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "kestrel_list_devices",
                "description": "List all Kestrel fleet devices with online status, OS, CPU/RAM/disk telemetry, group, and rollout channel.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
            },
            {
                "name": "kestrel_get_device_metrics",
                "description": "Fetch historical uptime, CPU, RAM, and disk metrics for a device.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string" },
                        "hours": { "type": "integer", "default": 24 }
                    },
                    "required": ["device_id"]
                }
            },
            {
                "name": "kestrel_get_event_logs",
                "description": "Fetch recent OS event logs (Windows Event Log / macOS log / Linux journald) from an online device.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string" },
                        "level": { "type": "string", "enum": ["error", "warning", "info"], "default": "error" },
                        "limit": { "type": "integer", "default": 25 }
                    },
                    "required": ["device_id"]
                }
            },
            {
                "name": "kestrel_get_disk_health",
                "description": "Inspect SMART drive health, wear level, temperature, and BitLocker/FileVault/LUKS encryption status.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "device_id": { "type": "string" } },
                    "required": ["device_id"]
                }
            },
            {
                "name": "kestrel_list_patches",
                "description": "List cached pending OS and package updates across the fleet.",
                "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
            },
            {
                "name": "kestrel_request_script_approval",
                "description": "Submit a remediation script to the Kestrel Dashboard Human Approval Queue. Does NOT execute until an Admin clicks Approve.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string" },
                        "shell": { "type": "string", "enum": ["auto", "powershell", "bash", "sh"], "default": "auto" },
                        "script": { "type": "string" },
                        "reason": { "type": "string" }
                    },
                    "required": ["device_id", "script", "reason"]
                }
            },
            {
                "name": "kestrel_request_action_approval",
                "description": "Submit a reboot or patch_install request to the Kestrel Dashboard Human Approval Queue.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string" },
                        "action": { "type": "string", "enum": ["reboot", "install_patches"] },
                        "reason": { "type": "string" }
                    },
                    "required": ["device_id", "action", "reason"]
                }
            },
            {
                "name": "kestrel_check_approval",
                "description": "Check whether a previously submitted approval request was approved, executed, or rejected, and retrieve its output.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "approval_id": { "type": "string" } },
                    "required": ["approval_id"]
                }
            }
        ]
    })
}

async fn get_json(
    client: &reqwest::Client,
    auth_header: &str,
    url: String,
) -> Result<Value, String> {
    let resp = client
        .get(&url)
        .header("Authorization", auth_header)
        .send()
        .await
        .map_err(|e| format!("HTTP error: {}", e))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("HTTP {}: {}", status, text));
    }
    serde_json::from_str::<Value>(&text).map_err(|e| format!("Invalid JSON: {}", e))
}

async fn execute_tool(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let base = base_url.trim_end_matches('/');
    let auth_header = format!("Bearer {}", token);

    match name {
        "kestrel_list_devices" => get_json(client, &auth_header, format!("{}/api/devices", base)).await,
        "kestrel_get_device_metrics" => {
            let dev = args.get("device_id").and_then(|v| v.as_str()).ok_or("missing device_id")?;
            let hours = args.get("hours").and_then(|v| v.as_u64()).unwrap_or(24);
            get_json(client, &auth_header, format!("{}/api/devices/{}/metrics?hours={}", base, dev, hours)).await
        }
        "kestrel_get_event_logs" => {
            let dev = args.get("device_id").and_then(|v| v.as_str()).ok_or("missing device_id")?;
            let level = args.get("level").and_then(|v| v.as_str()).unwrap_or("error");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25);
            get_json(
                client,
                &auth_header,
                format!("{}/api/devices/{}/event-logs?level={}&limit={}", base, dev, level, limit),
            )
            .await
        }
        "kestrel_get_disk_health" => {
            let dev = args.get("device_id").and_then(|v| v.as_str()).ok_or("missing device_id")?;
            get_json(client, &auth_header, format!("{}/api/devices/{}/disk-health", base, dev)).await
        }
        "kestrel_list_patches" => get_json(client, &auth_header, format!("{}/api/rmm/patches", base)).await,
        "kestrel_check_approval" => {
            let id = args.get("approval_id").and_then(|v| v.as_str()).ok_or("missing approval_id")?;
            get_json(client, &auth_header, format!("{}/api/approvals/{}", base, id)).await
        }
        "kestrel_request_script_approval" => {
            let dev = args.get("device_id").and_then(|v| v.as_str()).ok_or("missing device_id")?;
            let shell = args.get("shell").and_then(|v| v.as_str()).unwrap_or("auto");
            let script = args.get("script").and_then(|v| v.as_str()).ok_or("missing script")?;
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("MCP remediation");
            let payload_json = json!({ "shell": shell, "script": script, "timeout_secs": 60 }).to_string();
            let resp = client
                .post(format!("{}/api/approvals", base))
                .header("Authorization", &auth_header)
                .json(&json!({
                    "action": "run_script",
                    "device_id": dev,
                    "payload_json": payload_json,
                    "reason": reason
                }))
                .send()
                .await
                .map_err(|e| format!("HTTP error: {}", e))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(format!("HTTP {}: {}", status, text));
            }
            serde_json::from_str(&text).map_err(|e| format!("Invalid JSON: {}", e))
        }
        "kestrel_request_action_approval" => {
            let dev = args.get("device_id").and_then(|v| v.as_str()).ok_or("missing device_id")?;
            let action = args.get("action").and_then(|v| v.as_str()).ok_or("missing action")?;
            let reason = args.get("reason").and_then(|v| v.as_str()).unwrap_or("MCP action");
            let resp = client
                .post(format!("{}/api/approvals", base))
                .header("Authorization", &auth_header)
                .json(&json!({
                    "action": action,
                    "device_id": dev,
                    "payload_json": "{}",
                    "reason": reason
                }))
                .send()
                .await
                .map_err(|e| format!("HTTP error: {}", e))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(format!("HTTP {}: {}", status, text));
            }
            serde_json::from_str(&text).map_err(|e| format!("Invalid JSON: {}", e))
        }
        other => Err(format!("Unknown MCP tool: {}", other)),
    }
}

async fn handle_request(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    req: JsonRpcReq,
) -> Option<JsonRpcResp> {
    let id = req.id?; // Notifications (no id) require no response
    match req.method.as_str() {
        "initialize" => Some(JsonRpcResp {
            jsonrpc: "2.0",
            id,
            result: Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "kestrel-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            error: None,
        }),
        "tools/list" => Some(JsonRpcResp {
            jsonrpc: "2.0",
            id,
            result: Some(tool_definitions()),
            error: None,
        }),
        "tools/call" => {
            let tool_name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match execute_tool(client, base_url, token, tool_name, &args).await {
                Ok(val) => Some(JsonRpcResp {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                        }]
                    })),
                    error: None,
                }),
                Err(msg) => Some(JsonRpcResp {
                    jsonrpc: "2.0",
                    id,
                    result: Some(json!({
                        "isError": true,
                        "content": [{ "type": "text", "text": msg }]
                    })),
                    error: None,
                }),
            }
        }
        "ping" => Some(JsonRpcResp {
            jsonrpc: "2.0",
            id,
            result: Some(json!({})),
            error: None,
        }),
        other => Some(JsonRpcResp {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(json!({ "code": -32601, "message": format!("Method not found: {}", other) })),
        }),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: JsonRpcReq = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let err_resp = JsonRpcResp {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(json!({ "code": -32700, "message": format!("Parse error: {}", e) })),
                };
                let _ = writeln!(stdout, "{}", serde_json::to_string(&err_resp)?);
                let _ = stdout.flush();
                continue;
            }
        };
        if let Some(resp) = handle_request(&client, &cli.server, &cli.token, req).await {
            writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_initialize_and_tools_list_spec() {
        let client = reqwest::Client::new();
        let init = handle_request(
            &client,
            "http://127.0.0.1:8443",
            "ksl_tok_test",
            JsonRpcReq {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(1)),
                method: "initialize".into(),
                params: json!({}),
            },
        )
        .await
        .expect("initialize response");
        assert!(init.error.is_none());
        assert_eq!(
            init.result.unwrap()["serverInfo"]["name"],
            Value::String("kestrel-mcp".into())
        );

        let list = handle_request(
            &client,
            "http://127.0.0.1:8443",
            "ksl_tok_test",
            JsonRpcReq {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(2)),
                method: "tools/list".into(),
                params: json!({}),
            },
        )
        .await
        .expect("tools/list response");
        let tools = list.result.unwrap()["tools"].as_array().unwrap().len();
        assert_eq!(tools, 8);
    }
}
