//! The client side, for the `doc` CLI and tests.

use std::io::{BufReader, Write};

use interprocess::local_socket::Stream;
use interprocess::local_socket::prelude::*;
use serde_json::{Value, json};

use crate::endpoint::{ENV_ENDPOINT, ENV_TOKEN, endpoint_name};
use crate::protocol::{RpcError, codes, parse_response, read_line, request_line};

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
        loop {
            let line = read_line(&mut self.conn).map_err(io)?.ok_or_else(|| {
                RpcError::new(codes::UNAVAILABLE, "the editor closed the connection")
            })?;
            let (got, result) = parse_response(&line)?;
            if got == json!(id) {
                return result;
            }
        }
    }
}
