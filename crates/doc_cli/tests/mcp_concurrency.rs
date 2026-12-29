//! `doc mcp` against a real editor API server: tool calls run side by side, and
//! `notifications/cancelled` gives up on one, which the editor sees as its caller gone.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use doc_api::{Call, ENV_ENDPOINT, ENV_TOKEN, Server};
use serde_json::{Value, json};

fn next_call(server: &Server) -> Call {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(call) = server.try_recv() {
            return call;
        }
        assert!(Instant::now() < deadline, "no call arrived");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_held_call_doesnt_block_others_and_cancelling_it_withdraws_it() {
    let server = Server::start(Arc::new(|| {})).unwrap();
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_doc"))
        .arg("mcp")
        .env(ENV_ENDPOINT, server.endpoint())
        .env(ENV_TOKEN, server.token())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = mcp.stdin.take().unwrap();
    let mut stdout = BufReader::new(mcp.stdout.take().unwrap());
    let mut send = move |msg: Value| {
        stdin.write_all(format!("{msg}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
    };
    let call = |id: i64, name: &str, args: Value| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": name, "arguments": args}})
    };
    send(call(1, "note_append", json!({"note": "Plan", "text": "x"})));
    let held = next_call(&server);
    assert_eq!(held.method, "note.append");
    held.hold();
    // A read meanwhile is answered.
    send(call(2, "vault_info", json!({})));
    let read = next_call(&server);
    assert_eq!(read.method, "vault.info");
    read.reply(Ok(json!({"name": "v"})));
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 2);
    assert_eq!(reply["result"]["isError"], false);
    // The agent gives up on the held one: its connection goes, so the editor sees it (where
    // the platform lets the editor tell a hung-up client).
    send(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 1}}),
    );
    #[cfg(unix)]
    let deadline = Instant::now() + Duration::from_secs(10);
    #[cfg(unix)]
    while !held.is_cancelled() {
        assert!(Instant::now() < deadline, "never withdrawn");
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(not(unix))]
    held.reply(Ok(json!({})));
    drop(send);
    let _ = mcp.wait();
}

/// `doc mcp` as the Agent panel starts it: with a token made for the session (not the launch
/// token). Its calls reach the editor named by that token; where the vault is read only, the
/// tools that change notes aren't listed; once the token is taken back, its calls are refused.
#[test]
fn with_a_session_token_it_lists_what_the_vault_allows_and_stops_when_revoked() {
    let server = Server::start(Arc::new(|| {})).unwrap();
    let scoped = server.mint_token("Gemini CLI").unwrap();
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_doc"))
        .arg("mcp")
        .env(ENV_ENDPOINT, server.endpoint())
        .env(ENV_TOKEN, scoped.token())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = mcp.stdin.take().unwrap();
    let mut stdout = BufReader::new(mcp.stdout.take().unwrap());
    let mut ask = move |msg: Value| -> Value {
        stdin.write_all(format!("{msg}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let list = |id: i64| json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});
    let names = |reply: &Value| -> Vec<String> {
        reply["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // tools/list asks the editor what the vault allows: read only.
    let lister = std::thread::scope(|scope| {
        let handle = scope.spawn(|| ask(list(1)));
        let info = next_call(&server);
        assert_eq!(info.method, "vault.info");
        assert_eq!(info.scope.as_deref(), Some("Gemini CLI"));
        assert_eq!(info.client.as_deref(), Some("doc mcp"));
        info.reply(Ok(json!({"access": "read_only"})));
        handle.join().unwrap()
    });
    let read_only = names(&lister);
    assert!(read_only.contains(&"note_read".to_owned()));
    assert!(
        read_only.contains(&"editor_open".to_owned()),
        "showing a note changes no file"
    );
    for write in doc_api::METHODS.iter().filter(|m| m.writes()) {
        assert!(!read_only.contains(&write.tool_name()), "{}", write.name);
    }
    let all = std::thread::scope(|scope| {
        let handle = scope.spawn(|| ask(list(2)));
        next_call(&server).reply(Ok(json!({"access": "read_write"})));
        handle.join().unwrap()
    });
    assert_eq!(names(&all).len(), doc_api::METHODS.len());

    server.revoke_token(scoped.id());
    let refused = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "vault_info", "arguments": {}}}));
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(server.try_recv().is_none(), "the editor never saw it");
    drop(ask);
    let _ = mcp.wait();
}
