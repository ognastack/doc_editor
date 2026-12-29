//! The editor API's protocol, shared by the app (server) and the `doc` CLI (client).
//!
//! JSON-RPC 2.0, one JSON object per line, over a local socket: a Unix socket in a directory
//! only the user can open, or a named pipe on Windows. The first request on a connection must
//! be `hello` with the token the app made at launch; anything else is refused.
//!
//! The app hands each request to its UI thread ([`server::Call`]); this crate knows nothing of
//! vaults or notes. [`METHODS`] describes every method once, for the CLI's help, the MCP
//! server's tool list and the app's dispatch.
//!
//! Like `doc_agent` and `doc_terminal`, this crate depends on no other workspace crate.

pub mod client;
pub mod endpoint;
pub mod methods;
pub mod protocol;
pub mod server;
pub mod untrusted;

pub use client::Client;
pub use endpoint::{ENV_ENDPOINT, ENV_TOKEN, new_token};
pub use methods::{METHODS, MethodKind, MethodSpec, ParamKind, ParamSpec, method};
pub use protocol::{RpcError, codes};
pub use server::{Call, ScopedToken, Server};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A server whose "app" answers on a thread: echoes params, or refuses `fail`.
    fn running_server() -> (Server, Arc<AtomicUsize>) {
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let server = Server::start(Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }))
        .unwrap();
        (server, woken)
    }

    fn answer_one(server: &Server) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(call) = server.try_recv() {
                let result = if call.method == "fail" {
                    Err(RpcError::new(codes::NOT_FOUND, "nope").with_data(json!({"x": 1})))
                } else {
                    Ok(json!({ "method": call.method, "params": call.params }))
                };
                call.reply(result);
                return;
            }
            assert!(std::time::Instant::now() < deadline, "no call arrived");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_client_with_the_token_reaches_the_app() {
        let (server, woken) = running_server();
        let (endpoint, token) = (server.endpoint().to_owned(), server.token().to_owned());
        let client = std::thread::spawn(move || {
            let mut c = Client::connect(&endpoint, &token).unwrap();
            let a = c.call("note.read", json!({"note": "A"})).unwrap();
            let b = c.call("fail", json!({})).unwrap_err();
            (a, b)
        });
        answer_one(&server);
        answer_one(&server);
        let (a, b) = client.join().unwrap();
        assert_eq!(a, json!({"method": "note.read", "params": {"note": "A"}}));
        assert_eq!(b.code, codes::NOT_FOUND);
        assert_eq!(b.data, Some(json!({"x": 1})));
        assert!(woken.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn a_wrong_token_or_no_hello_is_refused() {
        let (server, _) = running_server();
        let err = Client::connect(server.endpoint(), "not the token")
            .err()
            .unwrap();
        assert_eq!(err.code, codes::UNAUTHORIZED);

        // Skipping hello: refused, and the app never sees the request.
        use interprocess::local_socket::prelude::*;
        use std::io::{BufRead, BufReader, Write};
        let stream = interprocess::local_socket::Stream::connect(
            endpoint::endpoint_name(server.endpoint()).unwrap(),
        )
        .unwrap();
        let mut stream = BufReader::new(stream);
        stream
            .get_mut()
            .write_all(protocol::request_line(1, "note.read", &json!({})).as_bytes())
            .unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let (_, result) = protocol::parse_response(line.trim()).unwrap();
        assert_eq!(result.unwrap_err().code, codes::UNAUTHORIZED);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(server.try_recv().is_none());
    }

    fn raw_connection(server: &Server) -> interprocess::local_socket::Stream {
        use interprocess::local_socket::prelude::*;
        interprocess::local_socket::Stream::connect(
            endpoint::endpoint_name(server.endpoint()).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn a_long_line_before_hello_closes_the_connection() {
        use std::io::{Read, Write};
        let (server, _) = running_server();
        let mut stream = raw_connection(&server);
        // The server stops reading partway and hangs up; the rest may not be accepted.
        let _ = stream.write_all(&vec![b'x'; 64 * 1024]);
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(rest.is_empty(), "no answer to a line that long");
        assert!(server.try_recv().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_connection_that_never_says_hello_is_dropped() {
        use std::io::Read;
        let (server, _) = running_server();
        let mut stream = raw_connection(&server);
        let start = std::time::Instant::now();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(start.elapsed() < std::time::Duration::from_secs(30));
    }

    /// The next call the app is sent, waiting up to a few seconds.
    fn next_call(server: &Server) -> Call {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(call) = server.try_recv() {
                return call;
            }
            assert!(std::time::Instant::now() < deadline, "no call arrived");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A raw connection past `hello`.
    fn said_hello(server: &Server) -> std::io::BufReader<interprocess::local_socket::Stream> {
        use std::io::{BufRead, BufReader, Write};
        let mut stream = BufReader::new(raw_connection(server));
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
            "params": {"token": server.token()}});
        stream
            .get_mut()
            .write_all(format!("{hello}\n").as_bytes())
            .unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        assert!(line.contains("doc-editor"), "{line}");
        stream
    }

    /// A call the app holds for the user is cancelled when its client hangs up (where the
    /// platform can tell), and the app is woken to see it.
    #[cfg(unix)]
    #[test]
    fn a_held_call_whose_client_hangs_up_is_cancelled() {
        use std::io::Write;
        let (server, woken) = running_server();
        let mut stream = said_hello(&server);
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "note.append", "params": {}});
        stream
            .get_mut()
            .write_all(format!("{call}\n").as_bytes())
            .unwrap();
        let call = next_call(&server);
        call.hold();
        assert!(!call.is_cancelled());
        let wakes = woken.load(Ordering::SeqCst);
        drop(stream);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !call.is_cancelled() {
            assert!(std::time::Instant::now() < deadline, "never cancelled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(woken.load(Ordering::SeqCst) > wakes);
    }

    /// A client that sends its next request and then hangs up while its call is held is
    /// still seen to be gone (what it sent doesn't keep the call alive).
    #[cfg(unix)]
    #[test]
    fn a_held_call_is_cancelled_when_its_client_hangs_up_after_sending_more() {
        use std::io::Write;
        let (server, _) = running_server();
        let mut stream = said_hello(&server);
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "note.append", "params": {}});
        stream
            .get_mut()
            .write_all(format!("{call}\n").as_bytes())
            .unwrap();
        let call = next_call(&server);
        call.hold();
        // Give the connection time to look (and read ahead) before the next line.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let next = json!({"jsonrpc": "2.0", "id": 2, "method": "m2"});
        stream
            .get_mut()
            .write_all(format!("{next}\n").as_bytes())
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!call.is_cancelled());
        drop(stream);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !call.is_cancelled() {
            assert!(std::time::Instant::now() < deadline, "never cancelled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// While a call is held, the connection keeps what its client sends next, in order.
    #[test]
    fn a_held_call_keeps_the_next_request_waiting_in_order() {
        use std::io::{BufRead, Write};
        let (server, _) = running_server();
        let mut stream = said_hello(&server);
        for id in [1, 2] {
            let call = json!({"jsonrpc": "2.0", "id": id, "method": format!("m{id}")});
            stream
                .get_mut()
                .write_all(format!("{call}\n").as_bytes())
                .unwrap();
        }
        let first = next_call(&server);
        assert_eq!(first.method, "m1");
        first.hold();
        // Long enough for the connection to look at its client a few times.
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(!first.is_cancelled(), "the client is still there");
        assert!(server.try_recv().is_none(), "one request at a time");
        first.reply(Ok(json!("one")));
        let second = next_call(&server);
        assert_eq!(second.method, "m2");
        second.reply(Ok(json!("two")));
        for want in ["one", "two"] {
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            let (_, result) = protocol::parse_response(line.trim()).unwrap();
            assert_eq!(result.unwrap(), json!(want));
        }
    }

    /// A client that sends a byte now and then, but never `hello`, still loses its slot.
    #[cfg(unix)]
    #[test]
    fn a_trickling_connection_is_dropped_too() {
        use std::io::Write;
        let (server, _) = running_server();
        let mut stream = raw_connection(&server);
        let start = std::time::Instant::now();
        let closed = loop {
            // Each byte arrives well inside the per-read timeout.
            if stream
                .write_all(b" ")
                .and_then(|()| stream.flush())
                .is_err()
            {
                break true;
            }
            if start.elapsed() > std::time::Duration::from_secs(15) {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        };
        assert!(closed, "the connection was kept past the hello deadline");
        assert!(start.elapsed() < std::time::Duration::from_secs(12));
    }

    #[test]
    fn junk_before_hello_closes_the_connection() {
        use std::io::{BufRead, BufReader, Read, Write};
        let (server, _) = running_server();
        let mut stream = BufReader::new(raw_connection(&server));
        stream.get_mut().write_all(b"not json\n").unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let (_, result) = protocol::parse_response(line.trim()).unwrap();
        assert_eq!(result.unwrap_err().code, codes::PARSE_ERROR);
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(rest.is_empty());
    }

    /// `hello` may name the client; each of its calls carries the name (the first hello's).
    /// A client that names none (an older `doc`) still connects, and its calls carry none.
    #[test]
    fn calls_carry_the_client_name_from_hello() {
        let (server, _) = running_server();
        let (endpoint, token) = (server.endpoint().to_owned(), server.token().to_owned());
        let client = std::thread::spawn(move || {
            let mut named = Client::connect_as(&endpoint, &token, Some(" doc\u{7} mcp ")).unwrap();
            // A second hello can't rename the connection.
            named
                .call("hello", json!({ "token": token, "client": "You" }))
                .unwrap();
            named.call("one", json!({})).unwrap();
            let mut plain = Client::connect(&endpoint, &token).unwrap();
            plain.call("two", json!({})).unwrap();
        });
        let mut seen = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while seen.len() < 2 {
            if let Some(call) = server.try_recv() {
                seen.push((call.method.clone(), call.client.clone()));
                call.reply(Ok(json!({})));
            }
            assert!(std::time::Instant::now() < deadline, "no call arrived");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        client.join().unwrap();
        assert_eq!(
            seen,
            vec![
                ("one".to_owned(), Some("doc mcp".to_owned())),
                ("two".to_owned(), None)
            ]
        );
        let long = "x".repeat(200);
        assert_eq!(
            server::client_name(&json!({ "client": long })).map(|n| n.len()),
            Some(server::MAX_CLIENT_NAME)
        );
        assert_eq!(server::client_name(&json!({ "client": "  " })), None);
        assert_eq!(server::client_name(&json!({ "client": 3 })), None);
    }

    /// A token made for one client works like the launch token, and its calls carry the name
    /// the app gave it (whatever the client calls itself); the launch token's carry none.
    #[test]
    fn a_minted_token_connects_and_its_calls_carry_its_scope() {
        let (server, _) = running_server();
        let scoped = server
            .mint_token("Agent panel (Gemini CLI) via MCP")
            .unwrap();
        assert!(!format!("{scoped:?}").contains(scoped.token()));
        assert_ne!(scoped.token(), server.token());
        let endpoint = server.endpoint().to_owned();
        let (token, launch) = (scoped.token().to_owned(), server.token().to_owned());
        let client = std::thread::spawn(move || {
            let mut c = Client::connect_as(&endpoint, &token, Some("You")).unwrap();
            c.call("one", json!({})).unwrap();
            let mut plain = Client::connect(&endpoint, &launch).unwrap();
            plain.call("two", json!({})).unwrap();
        });
        let one = next_call(&server);
        assert_eq!(
            (
                one.method.as_str(),
                one.client.as_deref(),
                one.scope.as_deref()
            ),
            ("one", Some("You"), Some("Agent panel (Gemini CLI) via MCP"))
        );
        assert!(server.call_allowed(&one));
        one.reply(Ok(json!({})));
        let two = next_call(&server);
        assert_eq!(two.scope, None);
        two.reply(Ok(json!({})));
        client.join().unwrap();
    }

    /// Token ids are the process's, not a server's: a call with a token of one server never
    /// passes for a call of another server's token (as after a vault is closed and another
    /// opened, each with its server), nor once its own server has taken it back.
    #[test]
    fn a_call_of_one_servers_token_is_not_another_servers() {
        let (first, _) = running_server();
        let (second, _) = running_server();
        let old = first.mint_token("agent").unwrap();
        let new = second.mint_token("agent").unwrap();
        assert_ne!(old.id(), new.id());
        let endpoint = first.endpoint().to_owned();
        let token = old.token().to_owned();
        let client = std::thread::spawn(move || {
            let _ = Client::connect(&endpoint, &token)
                .unwrap()
                .call("one", json!({}));
        });
        let call = next_call(&first);
        assert_eq!(call.scope_id(), Some(old.id()));
        assert!(first.call_allowed(&call));
        assert!(!second.call_allowed(&call), "another server's token");
        first.revoke_token(old.id());
        assert!(!first.call_allowed(&call));
        call.reply(Ok(json!({})));
        client.join().unwrap();
    }

    /// A revoked token is refused on `hello`, on the next request of a connection already
    /// past hello (even a repeated hello), and a call of its in the queue may not run. The
    /// launch token, and other minted tokens, go on working.
    #[test]
    fn a_revoked_token_is_refused_everywhere() {
        use std::io::{BufRead, Write};
        let (server, _) = running_server();
        let scoped = server.mint_token("agent").unwrap();
        let other = server.mint_token("other").unwrap();
        let endpoint = server.endpoint().to_owned();
        let token = scoped.token().to_owned();
        let mut open = Client::connect(&endpoint, &token).unwrap();
        // A raw connection past hello, to try a repeated hello after revoking.
        let mut raw = std::io::BufReader::new(raw_connection(&server));
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
            "params": {"token": token}});
        raw.get_mut()
            .write_all(format!("{hello}\n").as_bytes())
            .unwrap();
        let mut line = String::new();
        raw.read_line(&mut line).unwrap();
        assert!(line.contains("doc-editor"), "{line}");
        // A call queued before the token goes, picked up after.
        let queued = std::thread::spawn({
            let (endpoint, token) = (endpoint.clone(), token.clone());
            move || {
                let mut c = Client::connect(&endpoint, &token).unwrap();
                c.call("queued", json!({}))
            }
        });
        let call = next_call(&server);
        server.revoke_token(scoped.id());
        assert!(
            !server.call_allowed(&call),
            "a queued call of a revoked token"
        );
        call.reply(Err(RpcError::new(codes::UNAUTHORIZED, "revoked")));
        let _ = queued.join().unwrap();

        let err = Client::connect(&endpoint, &token).err().unwrap();
        assert_eq!(err.code, codes::UNAUTHORIZED);
        let err = open.call("vault.info", json!({})).unwrap_err();
        assert_eq!(err.code, codes::UNAUTHORIZED);
        assert!(server.try_recv().is_none(), "the app never saw it");
        raw.get_mut()
            .write_all(format!("{hello}\n").as_bytes())
            .unwrap();
        let mut line = String::new();
        raw.read_line(&mut line).unwrap();
        let (_, result) = protocol::parse_response(line.trim()).unwrap();
        assert_eq!(result.unwrap_err().code, codes::UNAUTHORIZED);
        // Revoking again is harmless; the others still work.
        server.revoke_token(scoped.id());
        for good in [server.token().to_owned(), other.token().to_owned()] {
            let endpoint = endpoint.clone();
            let c = std::thread::spawn(move || {
                Client::connect(&endpoint, &good)
                    .unwrap()
                    .call("still", json!({}))
                    .unwrap()
            });
            next_call(&server).reply(Ok(json!("ok")));
            assert_eq!(c.join().unwrap(), json!("ok"));
        }
    }

    /// A call held for the user is given up (and marked cancelled) when its token is taken
    /// back, so a change the user approves later never runs.
    #[test]
    fn a_held_call_of_a_revoked_token_is_cancelled() {
        let (server, woken) = running_server();
        let scoped = server.mint_token("agent").unwrap();
        let (endpoint, token) = (server.endpoint().to_owned(), scoped.token().to_owned());
        let client = std::thread::spawn(move || {
            Client::connect(&endpoint, &token)
                .unwrap()
                .call("note.append", json!({}))
                .unwrap_err()
        });
        let call = next_call(&server);
        call.hold();
        let wakes = woken.load(Ordering::SeqCst);
        server.revoke_token(scoped.id());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !call.is_cancelled() {
            assert!(std::time::Instant::now() < deadline, "never cancelled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(woken.load(Ordering::SeqCst) > wakes);
        assert_eq!(client.join().unwrap().code, codes::UNAUTHORIZED);
    }

    #[test]
    fn a_cancelled_call_says_so() {
        let (call, _rx) = Call::for_test("note.append", json!({}));
        assert!(!call.is_cancelled());
        call.cancel();
        assert!(call.is_cancelled());
    }

    #[test]
    fn an_unanswered_call_is_reported() {
        let (server, _) = running_server();
        let (endpoint, token) = (server.endpoint().to_owned(), server.token().to_owned());
        let client = std::thread::spawn(move || {
            let mut c = Client::connect(&endpoint, &token).unwrap();
            c.call("x", json!({})).unwrap_err()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let call = loop {
            if let Some(call) = server.try_recv() {
                break call;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        drop(call);
        assert_eq!(client.join().unwrap().code, codes::UNAVAILABLE);
    }

    #[cfg(unix)]
    #[test]
    fn dropping_the_server_removes_its_socket() {
        let (server, _) = running_server();
        let path = std::path::PathBuf::from(server.endpoint());
        assert!(path.exists());
        drop(server);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while path.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "socket file left behind"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
