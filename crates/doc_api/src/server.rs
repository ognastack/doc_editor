//! The app's side: accept connections, check the token, and hand each request to the app.
//!
//! One thread accepts; each connection gets a thread that reads requests one at a time,
//! passes them to the app through a channel (waking it), and writes the answer back. The app
//! answers on its own thread, so requests see and change exactly what the user sees.
//!
//! Besides the token it made at launch (for the user's own shells), the server can make a
//! token for one client ([`Server::mint_token`]), such as the Agent panel's agent, and take
//! it back ([`Server::revoke_token`]): from then on `hello` with it is refused, and so is the
//! next request on any connection that said hello with it. Calls made with such a token carry
//! the name the app gave it ([`Call::scope`]), which, unlike the name a client gives itself
//! in `hello`, the client can't choose.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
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
    /// The name the app gave the token this call was made with, when it was one the app made
    /// for a single client ([`Server::mint_token`]); `None` for the launch token. Set by the
    /// app, so it can be trusted, unlike [`Call::client`].
    pub scope: Option<String>,
    /// The id of that token.
    scope_id: Option<u64>,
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
                scope: None,
                scope_id: None,
                reply,
                cancelled: Arc::new(AtomicBool::new(false)),
                held: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }

    /// [`Call::for_test`] for a call made with a token the app made for one client, named
    /// `scope`, whose id is `scope_id`.
    pub fn for_test_scoped(
        method: &str,
        params: Value,
        scope: &str,
        scope_id: u64,
    ) -> (Call, Receiver<Result<Value, RpcError>>) {
        let (mut call, rx) = Call::for_test(method, params);
        call.scope = Some(scope.to_owned());
        call.scope_id = Some(scope_id);
        (call, rx)
    }

    /// The id of the token the app made that the call was made with ([`ScopedToken::id`]);
    /// `None` for the launch token. Unique in the process, whichever server made it.
    pub fn scope_id(&self) -> Option<u64> {
        self.scope_id
    }
}

/// The next [`ScopedToken`] id. Process-wide, so a call from one server never passes for a
/// call with a token of another (a later one, once a vault is closed and another opened).
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);

/// A token the app made for one client ([`Server::mint_token`]). It is good until
/// [`Server::revoke_token`] takes it back, or the server stops. Its `Debug` leaves the token
/// out, so it never reaches a log by accident.
pub struct ScopedToken {
    id: u64,
    token: String,
}

impl ScopedToken {
    /// Its id, to take it back with.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The token itself, for the one client it is for.
    pub fn token(&self) -> &str {
        &self.token
    }
}

impl fmt::Debug for ScopedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedToken")
            .field("id", &self.id)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// A token made for one client: the token, and the name its calls carry.
struct Scope {
    token: String,
    label: String,
}

/// The tokens made for one client each, by id.
type Scopes = Arc<Mutex<HashMap<u64, Scope>>>;

fn lock_scopes(scopes: &Scopes) -> std::sync::MutexGuard<'_, HashMap<u64, Scope>> {
    scopes.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the token made for one client with id `id` is still good.
fn scope_live(scopes: &Scopes, id: u64) -> bool {
    lock_scopes(scopes).contains_key(&id)
}

/// The token made for one client that `given` is, if any: its id and name. Every token is
/// compared (in constant time), so how long it takes says nothing about which matched.
fn scope_for(scopes: &Scopes, given: &str) -> Option<(u64, String)> {
    let mut found = None;
    for (id, scope) in lock_scopes(scopes).iter() {
        if tokens_match(given, &scope.token) {
            found = Some((*id, scope.label.clone()));
        }
    }
    found
}

/// The listening server. Dropping it stops accepting connections.
pub struct Server {
    endpoint: String,
    token: String,
    calls: Receiver<Call>,
    stop: Arc<AtomicBool>,
    scopes: Scopes,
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
        let scopes: Scopes = Arc::default();
        {
            let token = token.clone();
            let stop = stop.clone();
            let scopes = scopes.clone();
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
                        let scopes = scopes.clone();
                        let _ = std::thread::Builder::new()
                            .name("doc-api-conn".into())
                            .spawn(move || {
                                let _slot = slot;
                                let auth = Auth {
                                    token: &token,
                                    scopes: &scopes,
                                };
                                let _ = serve(conn, &tx, &auth, &wake);
                            });
                    }
                })?;
        }
        Ok(Server {
            endpoint,
            token,
            calls,
            stop,
            scopes,
        })
    }

    /// Make a token for one client, whose calls carry `label` ([`Call::scope`]). It works
    /// alongside the launch token, until [`Server::revoke_token`] takes it back.
    pub fn mint_token(&self, label: &str) -> io::Result<ScopedToken> {
        let token = new_token()?;
        let id = NEXT_SCOPE.fetch_add(1, Ordering::Relaxed);
        lock_scopes(&self.scopes).insert(
            id,
            Scope {
                token: token.clone(),
                label: label.to_owned(),
            },
        );
        Ok(ScopedToken { id, token })
    }

    /// Take back a token [`Server::mint_token`] made: `hello` with it is refused from now on,
    /// and so is the next request on a connection that said hello with it; a call of its
    /// still waiting for an answer is given up (and marked cancelled). Taking back one that
    /// is gone already does nothing.
    pub fn revoke_token(&self, id: u64) {
        lock_scopes(&self.scopes).remove(&id);
    }

    /// Whether `call` may still run: it was made with the launch token, or with a token made
    /// for one client that hasn't been taken back since. (A call can be waiting in the queue
    /// when its token is taken back.)
    pub fn call_allowed(&self, call: &Call) -> bool {
        call.scope_id.is_none_or(|id| scope_live(&self.scopes, id))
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

/// What a connection checks `hello`'s token against.
struct Auth<'a> {
    /// The launch token.
    token: &'a str,
    /// The tokens made for one client each.
    scopes: &'a Scopes,
}

/// What a connection that said hello with a token made for one client keeps of it.
struct ConnScope {
    id: u64,
    label: String,
}

/// Serve one connection until it closes.
fn serve(conn: Stream, calls: &Sender<Call>, auth: &Auth<'_>, wake: &Wake) -> io::Result<()> {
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
    let mut scope: Option<ConnScope> = None;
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
        // Its token was taken back: nothing more, not even a repeated hello.
        let revoked = scope
            .as_ref()
            .is_some_and(|s| !scope_live(auth.scopes, s.id));
        let answer = if revoked {
            Err(RpcError::new(codes::UNAUTHORIZED, "this token was revoked"))
        } else if method == "hello" {
            let given = params.get("token").and_then(Value::as_str).unwrap_or("");
            let matched = if authorized {
                None
            } else if tokens_match(given, auth.token) {
                Some(None)
            } else {
                scope_for(auth.scopes, given).map(Some)
            };
            if authorized || matched.is_some() {
                if !authorized {
                    reader.get_mut().deadline = None;
                    let _ = conn.set_recv_timeout(None);
                    // The name is the first hello's: a repeated hello answers the same but
                    // can't rename the connection mid-way.
                    client = client_name(&params);
                    scope = matched.flatten().map(|(id, label)| ConnScope { id, label });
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
            let request = Request {
                method,
                params,
                client: client.clone(),
                scope: scope.as_ref().map(|s| (s.id, s.label.clone())),
            };
            let scope_id = scope.as_ref().map(|s| s.id);
            let revoked = || scope_id.is_some_and(|id| !scope_live(auth.scopes, id));
            ask_app(calls, wake, request, &revoked, &mut || {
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

/// A request for the app, as a connection read it.
struct Request<'a> {
    method: &'a str,
    params: Value,
    /// The name the client gave in `hello`.
    client: Option<String>,
    /// The id and name of the token made for one client it said hello with, if it was one.
    scope: Option<(u64, String)>,
}

/// Hand a request to the app and wait for its answer: up to [`ANSWER_TIMEOUT`], or
/// [`HELD_ANSWER_TIMEOUT`] once the app holds it for the user, while `connected` says the
/// client is still there and `revoked` says its token is still good. A call given up on is
/// marked cancelled (and the app woken to see it), so the app never runs it late.
fn ask_app(
    calls: &Sender<Call>,
    wake: &Wake,
    request: Request<'_>,
    revoked: &dyn Fn() -> bool,
    connected: &mut dyn FnMut() -> bool,
) -> Result<Value, RpcError> {
    let unavailable = || RpcError::new(codes::UNAVAILABLE, "the editor is not answering");
    let (reply, answer) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let held = Arc::new(AtomicBool::new(false));
    calls
        .send(Call {
            method: request.method.to_owned(),
            params: request.params,
            client: request.client,
            scope_id: request.scope.as_ref().map(|(id, _)| *id),
            scope: request.scope.map(|(_, label)| label),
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
                if revoked() {
                    // The app may still have it; it won't run it now.
                    let _ = give_up();
                    return Err(RpcError::new(codes::UNAUTHORIZED, "this token was revoked"));
                }
                if is_held && !connected() {
                    return Err(give_up());
                }
            }
        }
    }
}
