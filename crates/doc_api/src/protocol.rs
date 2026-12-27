//! JSON-RPC 2.0 messages, one per line.

use std::fmt;
use std::io::{self, BufRead};

use serde_json::{Value, json};

/// The largest message either side accepts, in bytes.
pub const MAX_MESSAGE: usize = 8 * 1024 * 1024;

/// Error codes: JSON-RPC's own, and the API's (`-32001`…).
pub mod codes {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    /// The connection hasn't said `hello` with the right token.
    pub const UNAUTHORIZED: i64 = -32001;
    pub const NO_VAULT: i64 = -32002;
    pub const NOT_FOUND: i64 = -32004;
    /// A name matches several notes; `data.matches` lists them.
    pub const AMBIGUOUS: i64 = -32005;
    /// The note changed since `base_hash`; `data.current_hash` is its hash now.
    pub const CONFLICT: i64 = -32009;
    pub const EXISTS: i64 = -32010;
    pub const INVALID_PATH: i64 = -32011;
    /// The edit can't be applied (heading or text not found, text not unique).
    pub const EDIT_FAILED: i64 = -32012;
    /// The note's unsaved edits clash with a change on disk; the user must resolve it.
    pub const DISK_CONFLICT: i64 = -32013;
    /// The editor didn't answer in time, or is closing.
    pub const UNAVAILABLE: i64 = -32014;
    /// The user's settings for this vault don't let agents do this (access is off, read only,
    /// or writes are limited to some folders), or the user rejected this change when asked
    /// (the error's data says `"refusal": "rejected"`). Only the user can change it; a caller
    /// shouldn't retry. `doc` exits with code 4.
    pub const FORBIDDEN: i64 = -32015;
    /// The vault asks the user before each change, and this one wasn't approved — not
    /// rejected either: the user didn't answer in time, the vault closed or the editor quit
    /// first, too many changes were waiting already, or it was too large to show. Nothing was
    /// changed. A caller should ask the user before trying again. `doc` exits with code 4.
    pub const NOT_APPROVED: i64 = -32016;
    /// The caller itself gave up on the call before the editor answered (an MCP client's
    /// `notifications/cancelled`). Never sent by the editor.
    pub const CANCELLED: i64 = -32017;
}

/// An error answer.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> RpcError {
        self.data = Some(data);
        self
    }

    pub fn invalid_params(message: impl Into<String>) -> RpcError {
        RpcError::new(codes::INVALID_PARAMS, message)
    }

    fn to_json(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(data) = &self.data {
            e["data"] = data.clone();
        }
        e
    }

    fn from_json(v: &Value) -> RpcError {
        RpcError {
            code: v
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or(codes::INTERNAL),
            message: v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_owned(),
            data: v.get("data").cloned(),
        }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RpcError {}

/// A request line.
pub fn request_line(id: u64, method: &str, params: &Value) -> String {
    let mut line =
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    line.push('\n');
    line
}

/// A response line for request `id`.
pub fn response_line(id: &Value, result: &Result<Value, RpcError>) -> String {
    let mut msg = json!({ "jsonrpc": "2.0", "id": id });
    match result {
        Ok(v) => msg["result"] = v.clone(),
        Err(e) => msg["error"] = e.to_json(),
    }
    let mut line = msg.to_string();
    line.push('\n');
    line
}

/// The result or error a response line carries.
pub fn parse_response(line: &str) -> Result<(Value, Result<Value, RpcError>), RpcError> {
    let msg: Value = serde_json::from_str(line)
        .map_err(|e| RpcError::new(codes::PARSE_ERROR, format!("bad response: {e}")))?;
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    if let Some(err) = msg.get("error") {
        return Ok((id, Err(RpcError::from_json(err))));
    }
    Ok((id, Ok(msg.get("result").cloned().unwrap_or(Value::Null))))
}

/// Read one line of at most [`MAX_MESSAGE`] bytes. `Ok(None)` at the end of the stream. A
/// line that isn't UTF-8 is an error (JSON is UTF-8; replacing bytes would change the text).
pub fn read_line(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    read_line_within(reader, MAX_MESSAGE)
}

/// [`read_line`], refusing a line longer than `max` bytes.
pub fn read_line_within(reader: &mut impl BufRead, max: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return if buf.is_empty() {
                Ok(None)
            } else {
                utf8(buf).map(Some)
            };
        }
        let (taken, done) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        buf.extend_from_slice(&available[..taken]);
        reader.consume(taken);
        if buf.len() > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message too large",
            ));
        }
        if done {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return utf8(buf).map(Some);
        }
    }
}

fn utf8(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "message is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        let ok = response_line(&json!(3), &Ok(json!({"a": 1})));
        assert_eq!(
            parse_response(ok.trim()).unwrap(),
            (json!(3), Ok(json!({"a": 1})))
        );
        let err =
            RpcError::new(codes::CONFLICT, "changed").with_data(json!({"current_hash": "ab"}));
        let line = response_line(&json!(4), &Err(err.clone()));
        assert_eq!(parse_response(line.trim()).unwrap().1, Err(err));
    }

    #[test]
    fn long_lines_are_refused() {
        let mut big = vec![b'x'; MAX_MESSAGE + 10];
        big.push(b'\n');
        let mut r = io::BufReader::new(&big[..]);
        assert!(read_line(&mut r).is_err());
        let mut r = io::BufReader::new(&b"one\r\ntwo"[..]);
        assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("one"));
        assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("two"));
        assert_eq!(read_line(&mut r).unwrap(), None);
        let mut r = io::BufReader::new(&b"{\"text\": \"\xff\"}\n"[..]);
        assert!(read_line(&mut r).is_err(), "not UTF-8");
    }
}
