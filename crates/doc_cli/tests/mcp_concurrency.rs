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
