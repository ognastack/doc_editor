//! The client side, for the `doc` CLI and tests.

use std::io::{BufRead, BufReader, Write};

use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use serde_json::{Value, json};

use crate::endpoint::{ENV_ENDPOINT, ENV_TOKEN, endpoint_name};
use crate::protocol::{MAX_MESSAGE, RpcError, codes, parse_response, request_line};

pub struct Client {
    /// The connection, buffered for reading (`&Stream` writes too).
    conn: BufReader<Stream>,
    next_id: u64,
}

impl Client {
    /// Connect and say hello with `token`.
    pub fn connect(endpoint: &str, token: &str) -> Result<Client, RpcError> {
        Client::connect_as(endpoint, token, None)
    }

    /// Connect and say hello with `token`, naming this client (`doc`, `doc mcp`) so the
    /// editor's agent activity log can say who made a change. The name is informational.
    pub fn connect_as(
        endpoint: &str,
        token: &str,
        client_name: Option<&str>,
    ) -> Result<Client, RpcError> {
        let unavailable = |e: std::io::Error| {
            RpcError::new(
                codes::UNAVAILABLE,
                format!("can't reach the editor ({e}); is it still open?"),
            )
        };
        let name = endpoint_name(endpoint).map_err(unavailable)?;
        let stream = Stream::connect(name).map_err(unavailable)?;
        let mut client = Client {
            conn: BufReader::new(stream),
            next_id: 1,
        };
        let mut hello = json!({ "token": token });
        if let Some(name) = client_name {
            hello["client"] = json!(name);
        }
        client.call("hello", hello)?;
        Ok(client)
    }

    /// Connect to the editor this process was started from (its terminal sets the variables).
    pub fn from_env() -> Result<Client, RpcError> {
        Client::from_env_as(None)
    }

    /// [`Client::from_env`], naming this client in `hello` (see [`Client::connect_as`]).
    pub fn from_env_as(client_name: Option<&str>) -> Result<Client, RpcError> {
        let endpoint = std::env::var(ENV_ENDPOINT).ok().filter(|e| !e.is_empty());
        let token = std::env::var(ENV_TOKEN).ok().filter(|t| !t.is_empty());
        match (endpoint, token) {
            (Some(endpoint), Some(token)) => Client::connect_as(&endpoint, &token, client_name),
            _ => Err(RpcError::new(
                codes::UNAVAILABLE,
                format!(
                    "not connected to an editor: run this in Doc Editor's terminal \
                     (it sets {ENV_ENDPOINT} and {ENV_TOKEN})"
                ),
            )),
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.call_until(method, params, &|| false)
    }

    /// [`Client::call`], given up when `stop` says so (it is asked a few times a second
    /// while the editor hasn't answered): then the answer is [`codes::CANCELLED`], and the
    /// connection should be dropped, which tells the editor its caller is gone (a change
    /// waiting for the user is withdrawn). Where the platform can't wait on the connection
    /// with a timeout, `stop` isn't asked.
    pub fn call_until(
        &mut self,
        method: &str,
        params: Value,
        stop: &dyn Fn() -> bool,
    ) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let io = |e: std::io::Error| {
            RpcError::new(
                codes::UNAVAILABLE,
                format!("the editor connection broke: {e}"),
            )
        };
        let mut writer = self.conn.get_ref();
        writer
            .write_all(request_line(id, method, &params).as_bytes())
            .map_err(io)?;
        writer.flush().map_err(io)?;
        let polled = self
            .conn
            .get_ref()
            .set_recv_timeout(Some(STOP_POLL))
            .is_ok();
        let mut line = Vec::new();
        loop {
            match read_line_into(&mut self.conn, &mut line) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(RpcError::new(
                        codes::UNAVAILABLE,
                        "the editor closed the connection",
                    ));
                }
                Err(e)
                    if polled
                        && matches!(
                            e.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    if stop() {
                        return Err(RpcError::new(codes::CANCELLED, "the call was cancelled"));
                    }
                    continue;
                }
                Err(e) => return Err(io(e)),
            }
            let text = String::from_utf8(std::mem::take(&mut line)).map_err(|_| {
                RpcError::new(codes::UNAVAILABLE, "the editor sent text that isn't UTF-8")
            })?;
            let (got, result) = parse_response(text.trim_end_matches(['\r', '\n']))?;
            if got == json!(id) {
                if polled {
                    let _ = self.conn.get_ref().set_recv_timeout(None);
                }
                return result;
            }
        }
    }
}

/// How often a call waiting for its answer asks whether to give up.
const STOP_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// Read the rest of a line into `line` (what an earlier timed-out read got stays there).
/// `Ok(true)` once `line` holds a whole line (with its newline), `Ok(false)` at the end of the
/// stream.
fn read_line_into(reader: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(false);
        }
        let (taken, done) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        line.extend_from_slice(&available[..taken]);
        reader.consume(taken);
        if line.len() > MAX_MESSAGE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "message too large",
            ));
        }
        if done {
            return Ok(true);
        }
    }
}
