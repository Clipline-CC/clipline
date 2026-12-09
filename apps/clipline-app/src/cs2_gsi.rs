//! Host-owned CS2 Game State Integration loopback listener.
//!
//! CS2 POSTs JSON snapshots to `http://127.0.0.1:<port>/`. The listener:
//! - only answers `POST` with a loopback `Host` and no `Origin` (403
//!   otherwise), so web pages cannot reach it via DNS rebinding or CORS;
//! - ACKs every well-formed post with an immediate `200` before any
//!   downstream work, even when the consumer is slow or full, and also ACKs
//!   unauthorized posts (without forwarding) so CS2 never enters a retry storm;
//! - strips `auth` before forwarding, so the token never reaches plugins,
//!   logs, or fixtures;
//! - bounds headers, body, read time, concurrent connections, and post rate.
//!
//! Silence is normal (CS2 can stay quiet for minutes in menus); window
//! detection stays the liveness authority.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const TOKEN_MIN_LEN: usize = 16;
const TOKEN_MAX_LEN: usize = 64;

/// Shared secret CS2 echoes back in every GSI post. Restricted to ASCII
/// alphanumerics so it can never inject KeyValues syntax into the cfg.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct GsiToken(String);

impl GsiToken {
    pub(crate) fn generate() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let valid_len = (TOKEN_MIN_LEN..=TOKEN_MAX_LEN).contains(&raw.len());
        if !valid_len || !raw.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!(
                "CS2 GSI token must be {TOKEN_MIN_LEN}-{TOKEN_MAX_LEN} ASCII letters or digits"
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GsiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GsiToken(<redacted>)")
    }
}

impl TryFrom<String> for GsiToken {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<GsiToken> for String {
    fn from(token: GsiToken) -> Self {
        token.0
    }
}

pub(crate) const MAX_BODY_BYTES: usize = 256 * 1024;
pub(crate) const MAX_HEADER_BYTES: usize = 8 * 1024;

/// Whether a loopback port can be bound right now (bind, then release).
#[cfg(windows)]
pub(crate) fn loopback_port_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// A loopback port that was free a moment ago, for one-click rebind.
#[cfg(windows)]
pub(crate) fn free_loopback_port() -> Result<u16, String> {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|e| format!("could not find a free loopback port: {e}"))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GsiLimits {
    pub(crate) read_timeout: Duration,
    pub(crate) max_connections: usize,
    pub(crate) max_posts_per_second: u32,
}

impl Default for GsiLimits {
    fn default() -> Self {
        Self {
            read_timeout: Duration::from_secs(2),
            max_connections: 4,
            // CS2 throttles to ~10 posts/s; anything far beyond is not CS2.
            max_posts_per_second: 40,
        }
    }
}

/// One authorized snapshot with `auth` removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GsiPost {
    pub(crate) json: String,
    pub(crate) received_at: Instant,
    pub(crate) received_unix_ms: i64,
    /// At least one authorized post was dropped (full queue or rate cap)
    /// since the previous forwarded post: the consumer must re-baseline.
    pub(crate) dropped_before: bool,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GsiStats {
    pub(crate) forwarded: u64,
    pub(crate) dropped: u64,
    pub(crate) rate_limited: u64,
    pub(crate) unauthorized: u64,
    pub(crate) rejected: u64,
    pub(crate) refused_connections: u64,
}

#[derive(Debug)]
pub(crate) enum BindError {
    /// Another process holds the port: offer a one-click rebind.
    PortInUse(u16),
    Other(String),
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PortInUse(port) => write!(f, "port {port} is already in use"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

#[derive(Default)]
struct Counters {
    forwarded: AtomicU64,
    dropped: AtomicU64,
    rate_limited: AtomicU64,
    unauthorized: AtomicU64,
    rejected: AtomicU64,
    refused_connections: AtomicU64,
}

struct Shared {
    token: GsiToken,
    limits: GsiLimits,
    sink: SyncSender<GsiPost>,
    counters: Counters,
    dropped_pending: AtomicBool,
    active_connections: AtomicUsize,
    rate: Mutex<RateWindow>,
}

struct RateWindow {
    window_start: Instant,
    count: u32,
}

pub(crate) struct GsiListener {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
    accept_thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for GsiListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GsiListener")
            .field("addr", &self.addr)
            .field("token", &self.shared.token)
            .finish_non_exhaustive()
    }
}

impl GsiListener {
    /// Bind the persisted port on loopback.
    pub(crate) fn start(
        port: u16,
        token: GsiToken,
        limits: GsiLimits,
        sink: SyncSender<GsiPost>,
    ) -> Result<Self, BindError> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
            if e.kind() == io::ErrorKind::AddrInUse
                // WSAEACCES: the port is reserved/excluded by Windows.
                || e.raw_os_error() == Some(10013)
            {
                BindError::PortInUse(port)
            } else {
                BindError::Other(format!("could not listen on 127.0.0.1:{port}: {e}"))
            }
        })?;
        Self::serve(listener, token, limits, sink)
    }

    /// Bind a free loopback port (one-click rebind after a conflict). The
    /// caller then rewrites the cfg and persists the new port.
    pub(crate) fn start_on_free_port(
        token: GsiToken,
        limits: GsiLimits,
        sink: SyncSender<GsiPost>,
    ) -> Result<Self, BindError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| BindError::Other(format!("could not listen on loopback: {e}")))?;
        Self::serve(listener, token, limits, sink)
    }

    fn serve(
        listener: TcpListener,
        token: GsiToken,
        limits: GsiLimits,
        sink: SyncSender<GsiPost>,
    ) -> Result<Self, BindError> {
        let addr = listener
            .local_addr()
            .map_err(|e| BindError::Other(format!("could not read listener address: {e}")))?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            token,
            limits,
            sink,
            counters: Counters::default(),
            dropped_pending: AtomicBool::new(false),
            active_connections: AtomicUsize::new(0),
            rate: Mutex::new(RateWindow {
                window_start: Instant::now(),
                count: 0,
            }),
        });
        let accept_thread = {
            let stop = stop.clone();
            let shared = shared.clone();
            thread::Builder::new()
                .name("clipline-cs2-gsi".into())
                .spawn(move || accept_loop(&listener, &stop, &shared))
                .map_err(|e| BindError::Other(format!("could not start GSI listener: {e}")))?
        };
        Ok(Self {
            addr,
            stop,
            shared,
            accept_thread: Some(accept_thread),
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.addr.port()
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> GsiStats {
        let c = &self.shared.counters;
        GsiStats {
            forwarded: c.forwarded.load(Ordering::Relaxed),
            dropped: c.dropped.load(Ordering::Relaxed),
            rate_limited: c.rate_limited.load(Ordering::Relaxed),
            unauthorized: c.unauthorized.load(Ordering::Relaxed),
            rejected: c.rejected.load(Ordering::Relaxed),
            refused_connections: c.refused_connections.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept so it observes `stop`.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for GsiListener {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn accept_loop(listener: &TcpListener, stop: &AtomicBool, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else { continue };
        let limits = shared.limits;
        let _ = stream.set_read_timeout(Some(limits.read_timeout));
        let _ = stream.set_write_timeout(Some(limits.read_timeout));
        let active = shared.active_connections.fetch_add(1, Ordering::SeqCst);
        if active >= limits.max_connections {
            shared.active_connections.fetch_sub(1, Ordering::SeqCst);
            shared.counters.refused_connections.fetch_add(1, Ordering::Relaxed);
            // Close without answering: a response written over unread request
            // bytes races a TCP reset, and draining would let a flood stall
            // this accept loop. CS2 simply retries the next snapshot.
            drop(stream);
            continue;
        }
        let conn_shared = shared.clone();
        let spawned = thread::Builder::new()
            .name("clipline-cs2-gsi-conn".into())
            .spawn(move || {
                handle_connection(stream, &conn_shared);
                conn_shared.active_connections.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            // The closure (and its stream) was dropped unrun: release the slot.
            shared.active_connections.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

fn respond(stream: &mut TcpStream, code: u16) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {code} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        status_text(code)
    )?;
    stream.flush()
}

fn unix_now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn handle_connection(mut stream: TcpStream, shared: &Shared) {
    let code = match read_request(&mut stream) {
        Ok(Some(body)) => {
            let received_at = Instant::now();
            let received_unix_ms = unix_now_ms_i64();
            // ACK first: downstream handling never delays CS2.
            let _ = respond(&mut stream, 200);
            accept_body(&body, shared, received_at, received_unix_ms);
            return;
        }
        Ok(None) => return, // silent or truncated client: just close
        Err(code) => code,
    };
    shared.counters.rejected.fetch_add(1, Ordering::Relaxed);
    let _ = respond(&mut stream, code);
    // Half-close, then briefly drain unread request bytes so closing does not
    // reset the connection before the client reads the status. Bounded in
    // time and bytes; this runs on the per-connection thread.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = io::copy(&mut (&stream).take(MAX_BODY_BYTES as u64), &mut io::sink());
}

/// `Ok(Some(body))` for a valid request, `Ok(None)` when the client went
/// silent or hung up, `Err(status)` to reject.
fn read_request(stream: &mut TcpStream) -> Result<Option<Vec<u8>>, u16> {
    let mut buf = Vec::with_capacity(1024);
    let header_end = loop {
        if let Some(end) = find_header_end(&buf) {
            break end;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(431);
        }
        let mut chunk = [0u8; 2048];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Ok(None),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    if header_end > MAX_HEADER_BYTES {
        return Err(431);
    }
    let head = std::str::from_utf8(&buf[..header_end]).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let method = parts.next().unwrap_or_default();

    let mut host = None;
    let mut origin = false;
    let mut content_length = None;
    let mut chunked = false;
    for line in lines.filter(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return Err(400);
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "host" => host = Some(value.to_owned()),
            "origin" => origin = true,
            "content-length" => content_length = Some(value.parse::<usize>().map_err(|_| 400u16)?),
            "transfer-encoding" => chunked = true,
            _ => {}
        }
    }

    if origin || !host.as_deref().is_some_and(is_loopback_host) {
        return Err(403);
    }
    if method != "POST" {
        return Err(405);
    }
    if chunked {
        return Err(411);
    }
    let length = content_length.ok_or(411u16)?;
    if length > MAX_BODY_BYTES {
        return Err(413);
    }

    let body_start = header_end + 4;
    let mut body = buf.split_off(body_start.min(buf.len()));
    while body.len() < length {
        let mut chunk = vec![0u8; (length - body.len()).min(16 * 1024)];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Ok(None),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    Ok(Some(body))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn is_loopback_host(host: &str) -> bool {
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host.rsplit_once(':').map_or(host, |(name, port)| {
            if port.bytes().all(|b| b.is_ascii_digit()) {
                name
            } else {
                host
            }
        })
    };
    name.eq_ignore_ascii_case("127.0.0.1")
        || name.eq_ignore_ascii_case("localhost")
        || name == "::1"
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |acc, (l, r)| acc | (l ^ r))
            == 0
}

fn accept_body(body: &[u8], shared: &Shared, received_at: Instant, received_unix_ms: i64) {
    let Ok(serde_json::Value::Object(mut snapshot)) = serde_json::from_slice(body) else {
        shared.counters.unauthorized.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let authorized = snapshot
        .get("auth")
        .and_then(|auth| auth.get("token"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|token| constant_time_eq(token.as_bytes(), shared.token.as_str().as_bytes()));
    if !authorized {
        shared.counters.unauthorized.fetch_add(1, Ordering::Relaxed);
        return;
    }
    snapshot.remove("auth");

    if !take_rate_slot(shared) {
        shared.counters.rate_limited.fetch_add(1, Ordering::Relaxed);
        shared.dropped_pending.store(true, Ordering::SeqCst);
        return;
    }
    let Ok(json) = serde_json::to_string(&snapshot) else {
        return;
    };
    let dropped_before = shared.dropped_pending.swap(false, Ordering::SeqCst);
    let post = GsiPost {
        json,
        received_at,
        received_unix_ms,
        dropped_before,
    };
    match shared.sink.try_send(post) {
        Ok(()) => {
            shared.counters.forwarded.fetch_add(1, Ordering::Relaxed);
        }
        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
            shared.counters.dropped.fetch_add(1, Ordering::Relaxed);
            shared.dropped_pending.store(true, Ordering::SeqCst);
        }
    }
}

fn take_rate_slot(shared: &Shared) -> bool {
    let Ok(mut rate) = shared.rate.lock() else {
        return false;
    };
    let now = Instant::now();
    if now.duration_since(rate.window_start) >= Duration::from_secs(1) {
        rate.window_start = now;
        rate.count = 0;
    }
    if rate.count >= shared.limits.max_posts_per_second {
        return false;
    }
    rate.count += 1;
    true
}

#[cfg(test)]
mod tests;
