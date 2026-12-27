//! The app's side: accept connections, check the token, and hand each request to the app.
//!
//! One thread accepts; each connection gets a thread that reads requests one at a time,
//! passes them to the app through a channel (waking it), and writes the answer back. The app
//! answers on its own thread, so requests see and change exactly what the user sees.

use std::io::{self, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::time::{Duration, Instant};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Stream};
use serde_json::{Value, json};

use crate::endpoint::{endpoint_name, new_endpoint, new_token, tokens_match};
use crate::protocol::{RpcError, codes, read_line, read_line_within, response_line};

/// How long a connection waits for the app to answer a request.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a connection waits for a request the app holds for the user to approve
/// ([`Call::hold`]). The app answers well before: it gives up on its own, sooner.
const HELD_ANSWER_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// How often a connection waiting for an answer checks the app's answer, and (for a held
/// request, where the platform allows) that its client is still connected.
const ANSWER_CHECK: Duration = Duration::from_millis(250);
/// How long a new connection has to say `hello`, in all (where the platform has read
/// timeouts).
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest line read before `hello` succeeds.
const MAX_HELLO: usize = 4096;
/// The most connections served at once.
const MAX_CONNECTIONS: usize = 32;
/// The protocol's version, sent in `hello`'s answer.
pub const PROTOCOL_VERSION: u32 = 1;
/// The longest client name kept from `hello` (in characters).
pub const MAX_CLIENT_NAME: usize = 64;

/// Called after a request is queued, to wake the app's event loop.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A request for the app to answer.
pub struct Call {
    pub method: String,
    pub params: Value,
    /// The name the connection gave in `hello`'s optional `client` (`doc`, `doc mcp`), if
    /// any. Self-declared, so only informational: any program with the token may say anything.
    pub client: Option<String>,
    reply: SyncSender<Result<Value, RpcError>>,
    cancelled: Arc<AtomicBool>,
    held: Arc<AtomicBool>,
}

impl Call {
    /// Tell the connection the app is keeping this request for the user to answer: it waits
    /// longer than usual (up to an hour; the app answers sooner), and, where the platform
    /// allows (Unix), marks the call cancelled if its client disconnects in the meantime.
    pub fn hold(&self) {
        self.held.store(true, Ordering::Release);
    }

    /// Whether the caller stopped waiting (it was told the editor isn't answering). Such a
    /// call must not run: a caller that tries again would otherwise change the vault twice.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Mark it abandoned, as a connection does when it stops waiting for the answer.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Answer it. (Dropping a call unanswered answers "unavailable".)
    pub fn reply(self, result: Result<Value, RpcError>) {
        let _ = self.reply.send(result);
    }

    /// A call for tests, and the receiver its answer arrives on.
    pub fn for_test(method: &str, params: Value) -> (Call, Receiver<Result<Value, RpcError>>) {
        let (reply, rx) = mpsc::sync_channel(1);
        (
            Call {
                method: method.to_owned(),
                params,
                client: None,
                reply,
                cancelled: Arc::new(AtomicBool::new(false)),
                held: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }
}

/// The listening server. Dropping it stops accepting connections.
pub struct Server {
    endpoint: String,
    token: String,
    calls: Receiver<Call>,
    stop: Arc<AtomicBool>,
}

impl Server {
    /// Listen on a new private endpoint with a new token.
    pub fn start(wake: Wake) -> io::Result<Server> {
        let endpoint = new_endpoint()?;
        let token = new_token()?;
        let options = ListenerOptions::new().name(endpoint_name(&endpoint)?);
        #[cfg(windows)]
        let options = {
            use interprocess::os::windows::local_socket::ListenerOptionsExt;
            options.security_descriptor(crate::endpoint::only_this_user()?)
        };
        let listener = options.create_sync()?;
        let (tx, calls) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let open = Arc::new(AtomicUsize::new(0));
        {
            let token = token.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("doc-api-accept".into())
                .spawn(move || {
                    for conn in listener.incoming() {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        let Ok(conn) = conn else {
                            // A lasting failure (out of file descriptors) mustn't spin.
                            std::thread::sleep(Duration::from_millis(50));
                            continue;
                        };
                        if open.load(Ordering::Acquire) >= MAX_CONNECTIONS {
                            continue;
                        }
                        // Frees the slot when the connection ends, even by a panic.
                        let slot = Slot::take(&open);
                        let (tx, token, wake) = (tx.clone(), token.clone(), wake.clone());
                        let _ = std::thread::Builder::new()
                            .name("doc-api-conn".into())
                            .spawn(move || {
                                let _slot = slot;
                                let _ = serve(conn, &tx, &token, &wake);
                            });
                    }
                })?;
        }
        Ok(Server {
            endpoint,
            token,
            calls,
            stop,
        })
    }

    /// Where clients connect (a socket path, or a pipe name on Windows).
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The next request waiting, if any.
    pub fn try_recv(&self) -> Option<Call> {
        self.calls.try_recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake the accept loop so it sees `stop` and drops the listener (and its socket file).
        if let Ok(name) = endpoint_name(&self.endpoint) {
            let _ = Stream::connect(name);
        }
    }
}

/// One of the [`MAX_CONNECTIONS`] slots, given back when dropped.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>) -> Slot {
        open.fetch_add(1, Ordering::AcqRel);
        Slot(open.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Reads a connection. With a deadline (before `hello`), every read must end by then, so a
/// client can't hold a slot by sending a byte now and then.
struct ConnReader<'a> {
    conn: &'a Stream,
    deadline: Option<Instant>,
    /// Bytes read ahead while checking the client is still there (see
    /// [`client_connected`]), served before anything new.
    ahead: std::collections::VecDeque<u8>,
    /// The client hung up after sending `ahead`.
    ended: bool,
}

/// Most bytes read ahead of the request being answered (its client's next requests).
const MAX_READ_AHEAD: usize = 64 * 1024;

impl Read for ConnReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.ahead.is_empty() {
            let n = buf.len().min(self.ahead.len());
            for (slot, b) in buf.iter_mut().zip(self.ahead.drain(..n)) {
                *slot = b;
            }
            return Ok(n);
        }
        if self.ended {
            return Ok(0);
        }
        if let Some(deadline) = self.deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no hello in time"));
            }
            let _ = self.conn.set_recv_timeout(Some(left));
        }
        let mut conn = self.conn;
        conn.read(buf)
    }
}

/// Serve one connection until it closes.
fn serve(conn: Stream, calls: &Sender<Call>, token: &str, wake: &Wake) -> io::Result<()> {
    // Until `hello`, a connection gets a short line and (where possible) a few seconds.
    let mut reader = BufReader::new(ConnReader {
        conn: &conn,
        deadline: Some(Instant::now() + HELLO_TIMEOUT),
        ahead: Default::default(),
        ended: false,
    });
    let mut send = &conn;
    let mut authorized = false;
    let mut client: Option<String> = None;
    loop {
        let line = if authorized {
            read_line(&mut reader)?
        } else {
            read_line_within(&mut reader, MAX_HELLO)?
        };
        let Some(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                let err = RpcError::new(codes::PARSE_ERROR, format!("not JSON: {e}"));
                send.write_all(response_line(&Value::Null, &Err(err)).as_bytes())?;
                if !authorized {
                    break;
                }
                continue;
            }
        };
        // A notification (no id) needs no answer, and none of ours do anything.
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        let answer = if method == "hello" {
            let given = params.get("token").and_then(Value::as_str).unwrap_or("");
            if authorized || tokens_match(given, token) {
                if !authorized {
                    reader.get_mut().deadline = None;
                    let _ = conn.set_recv_timeout(None);
                    // The name is the first hello's: a repeated hello answers the same but
                    // can't rename the connection mid-way.
                    client = client_name(&params);
                }
                authorized = true;
                Ok(json!({ "server": "doc-editor", "protocol": PROTOCOL_VERSION }))
            } else {
                Err(RpcError::new(codes::UNAUTHORIZED, "wrong token"))
            }
        } else if !authorized {
            Err(RpcError::new(
                codes::UNAUTHORIZED,
                "say hello with the token first",
            ))
        } else if method.is_empty() {
            Err(RpcError::new(codes::INVALID_REQUEST, "no method"))
        } else {
            ask_app(calls, wake, method, params, client.clone(), &mut || {
                client_connected(&mut reader)
            })
        };
        let refused = matches!(&answer, Err(e) if e.code == codes::UNAUTHORIZED);
        send.write_all(response_line(&id, &answer).as_bytes())?;
        send.flush()?;
        if refused {
            break;
        }
    }
    Ok(())
}

/// The client name a `hello` gives, cleaned up for showing: control characters dropped,
/// spaces trimmed, at most [`MAX_CLIENT_NAME`] characters. `None` without one (older clients).
pub fn client_name(hello_params: &Value) -> Option<String> {
    let raw = hello_params.get("client").and_then(Value::as_str)?;
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_CLIENT_NAME)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

/// Whether the client of a connection waiting for an answer is still there: it hasn't hung
/// up, even after sending more (its next request). What it sent meanwhile is read ahead (up
/// to [`MAX_READ_AHEAD`]) and kept for the next read. Only Unix sockets can be checked
/// without blocking; elsewhere it is taken to be there.
fn client_connected(reader: &mut BufReader<ConnReader<'_>>) -> bool {
    if !cfg!(unix) {
        return true;
    }
    let r = reader.get_mut();
    if r.ended {
        return false;
    }
    if r.conn.set_nonblocking(true).is_err() {
        return true;
    }
    let mut conn = r.conn;
    let mut chunk = [0u8; 4096];
    let connected = loop {
        if r.ahead.len() >= MAX_READ_AHEAD {
            break true;
        }
        match conn.read(&mut chunk) {
            Ok(0) => {
                r.ended = true;
                break false;
            }
            Ok(n) => r.ahead.extend(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => {
                break matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                );
            }
        }
    };
    let _ = conn.set_nonblocking(false);
    connected
}

/// Hand a request to the app and wait for its answer: up to [`ANSWER_TIMEOUT`], or
/// [`HELD_ANSWER_TIMEOUT`] once the app holds it for the user, while `connected` says the
/// client is still there. A call given up on is marked cancelled (and the app woken to see
/// it), so the app never runs it late.
fn ask_app(
    calls: &Sender<Call>,
    wake: &Wake,
    method: &str,
    params: Value,
    client: Option<String>,
    connected: &mut dyn FnMut() -> bool,
) -> Result<Value, RpcError> {
    let unavailable = || RpcError::new(codes::UNAVAILABLE, "the editor is not answering");
    let (reply, answer) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let held = Arc::new(AtomicBool::new(false));
    calls
        .send(Call {
            method: method.to_owned(),
            params,
            client,
            reply,
            cancelled: cancelled.clone(),
            held: held.clone(),
        })
        .map_err(|_| unavailable())?;
    wake();
    let start = Instant::now();
    let give_up = || {
        // The app may still pick it up (or hold it); it will see this and not run it.
        cancelled.store(true, Ordering::Release);
        wake();
        unavailable()
    };
    loop {
        let is_held = held.load(Ordering::Acquire);
        let limit = if is_held {
            HELD_ANSWER_TIMEOUT
        } else {
            ANSWER_TIMEOUT
        };
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(give_up());
        }
        match answer.recv_timeout(left.min(ANSWER_CHECK)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(unavailable()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if is_held && !connected() {
                    return Err(give_up());
                }
            }
        }
    }
}
