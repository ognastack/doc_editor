//! `doc mcp`: the API as MCP tools, over stdin/stdout (one JSON-RPC message per line).
//!
//! An agent registers it once (`claude mcp add doc-editor -- doc mcp`); each tool forwards to
//! the editor the agent's terminal belongs to. Tools are made from [`METHODS`], so the CLI and
//! MCP never drift apart.

use std::io::{self, Write};
use std::process::ExitCode;

use doc_api::{Client, METHODS, MethodKind, MethodSpec, RpcError, codes};
use serde_json::{Map, Value, json};

/// The MCP version answered when the client asks for one we don't know.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

pub fn serve() -> ExitCode {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    let mut client: Option<Client> = None;
    let mut reader = stdin.lock();
    loop {
        let line = match doc_api::protocol::read_line(&mut reader) {
            Ok(Some(line)) => line,
            Ok(None) => return ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("doc mcp: {e}");
                return ExitCode::FAILURE;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let Some(reply) = handle(&line, &mut client) else {
            continue;
        };
        if writeln!(stdout, "{reply}")
            .and_then(|_| stdout.flush())
            .is_err()
        {
            return ExitCode::SUCCESS;
        }
    }
}

/// The answer to one message, if it needs one.
fn handle(line: &str, client: &mut Option<Client>) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(m) => m,
        Err(e) => {
            return Some(error_reply(
                Value::Null,
                codes::PARSE_ERROR,
                &format!("not JSON: {e}"),
            ));
        }
    };
    // Notifications (`notifications/initialized`, cancellations) need no answer.
    // `"id": null` is no request id either (JSON-RPC requests' ids are strings or numbers).
    let id = msg.get("id").filter(|v| !v.is_null()).cloned()?;
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let result = match msg.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| KNOWN_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSION);
            json!({
                "protocolVersion": asked,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "doc-editor", "version": env!("CARGO_PKG_VERSION") },
                "instructions": crate::guide(true),
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": METHODS.iter().map(tool).collect::<Vec<_>>() }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !METHODS.iter().any(|m| m.tool_name() == name) {
                return Some(error_reply(
                    id,
                    codes::INVALID_PARAMS,
                    &format!("no tool {name}"),
                ));
            }
            call_tool(&params, client)
        }
        other => {
            return Some(error_reply(
                id,
                codes::METHOD_NOT_FOUND,
                &format!("no method {other}"),
            ));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A method as an MCP tool.
fn tool(m: &MethodSpec) -> Value {
    let mut properties = Map::new();
    for p in m.params {
        properties.insert(
            p.name.to_owned(),
            json!({ "type": p.kind.json_type(), "description": p.doc }),
        );
    }
    let required: Vec<&str> = m
        .params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    // Every tool is listed whatever the user allows; one the user's settings can refuse says
    // so, so an agent isn't surprised (and tells the user why).
    let description = match m.kind {
        MethodKind::Write => format!(
            "{} Changes notes: refused when the user lets agents only read this vault, or \
             change notes only in some folders.",
            m.summary
        ),
        MethodKind::Ui => format!(
            "{} Changes no note, but can be refused when the user has turned agent access \
             off.",
            m.summary
        ),
        MethodKind::Read => m.summary.to_owned(),
    };
    json!({
        "name": m.tool_name(),
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
        "annotations": {
            "readOnlyHint": !m.writes(),
            // Replacing text or moving a note changes what was there; adding doesn't.
            "destructiveHint": matches!(m.name, "note.write" | "note.edit" | "note.rename"),
        },
    })
}

fn call_tool(params: &Value, client: &mut Option<Client>) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let Some(m) = METHODS.iter().find(|m| m.tool_name() == name) else {
        return tool_error(&format!("no tool {name}"));
    };
    let args = params
        .get("arguments")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(json!({}));
    // One reconnect when the connection broke before the editor took the request. A request
    // the editor may have taken is not sent again: a write would happen twice.
    for attempt in 0..2 {
        if client.is_none() {
            match Client::from_env_as(Some("doc mcp")) {
                Ok(c) => *client = Some(c),
                Err(e) => return tool_error(&crate::error_text(&e)),
            }
        }
        let c = client.as_mut().expect("connected above");
        match c.call(m.name, args.clone()) {
            Ok(v) => {
                return json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }],
                    "structuredContent": v,
                    "isError": false,
                });
            }
            Err(e) if e.code == codes::UNAVAILABLE && attempt == 0 && !m.writes() => {
                *client = None;
            }
            Err(e) if e.code == codes::UNAVAILABLE => {
                *client = None;
                return rpc_tool_error(&e);
            }
            Err(e) => return rpc_tool_error(&e),
        }
    }
    tool_error("the editor is not answering")
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// What starts a tool error the user's access settings caused, so the agent stops trying.
const FORBIDDEN_PREFIX: &str = "Refused by the user's settings (don't retry): ";

fn rpc_tool_error(e: &RpcError) -> Value {
    let text = crate::error_text(e);
    if e.code == codes::FORBIDDEN {
        let text = text.strip_prefix("doc: ").unwrap_or(&text);
        return tool_error(&format!("{FORBIDDEN_PREFIX}{text}"));
    }
    if e.code == codes::NOT_APPROVED {
        let text = text.strip_prefix("doc: ").unwrap_or(&text);
        return tool_error(&format!(
            "Not approved by the user (nothing changed): {text}"
        ));
    }
    tool_error(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(msg: Value) -> Option<Value> {
        handle(&msg.to_string(), &mut None)
    }

    #[test]
    fn it_initializes_and_lists_a_tool_per_method() {
        let init = ask(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("doc link")
        );
        assert!(ask(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        assert!(
            ask(json!({"jsonrpc":"2.0","id":null,"method":"notifications/initialized"})).is_none(),
            "a null id is a notification's"
        );
        let tools = ask(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        let tools = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), METHODS.len());
        let append = tools.iter().find(|t| t["name"] == "note_append").unwrap();
        assert_eq!(append["inputSchema"]["required"], json!(["note", "text"]));
        assert_eq!(append["annotations"]["readOnlyHint"], false);
        assert!(append["description"].as_str().unwrap().contains("refused"));
        let read = tools.iter().find(|t| t["name"] == "note_read").unwrap();
        assert!(!read["description"].as_str().unwrap().contains("refused"));
        let open = tools.iter().find(|t| t["name"] == "editor_open").unwrap();
        assert!(open["description"].as_str().unwrap().contains("refused"));
    }

    #[test]
    fn a_refusal_by_the_users_settings_says_not_to_retry() {
        let e = RpcError::new(
            codes::FORBIDDEN,
            "Agents can only read this vault. You can allow writing in the Agent panel's \
             Access settings.",
        );
        let r = rpc_tool_error(&e);
        assert_eq!(r["isError"], true);
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("Refused by the user's settings (don't retry): Agents can only"),
            "{text}"
        );
        let other = rpc_tool_error(&RpcError::new(codes::NOT_FOUND, "no note"));
        assert!(
            !other["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Refused")
        );
    }

    #[test]
    fn a_call_without_an_editor_says_how_to_get_one() {
        // SAFETY: tests in this module don't read these variables concurrently.
        unsafe {
            std::env::remove_var(doc_api::ENV_ENDPOINT);
        }
        let r = ask(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"vault_info","arguments":{}}})).unwrap();
        assert_eq!(r["result"]["isError"], true);
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("terminal")
        );
        let r = ask(json!({"jsonrpc":"2.0","id":4,"method":"nope"})).unwrap();
        assert_eq!(r["error"]["code"], codes::METHOD_NOT_FOUND);
        let r = ask(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nope"}}))
            .unwrap();
        assert_eq!(r["error"]["code"], codes::INVALID_PARAMS);
    }
}
