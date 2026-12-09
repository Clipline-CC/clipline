use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use clipline_plugin_protocol::{CanonicalLoopbackHttpPush, HttpPushAuthMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use subtle::ConstantTimeEq;

use crate::cs2_gsi::{MAX_BODY_BYTES, MAX_HEADER_BYTES};

const SOCKET_POLL: Duration = Duration::from_millis(25);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
const RATE_LIMIT: u8 = 30;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginHttpPushSettings {
    pub port: Option<u16>,
    pub tokens: BTreeMap<String, String>,
}

impl fmt::Debug for PluginHttpPushSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginHttpPushSettings")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl PluginHttpPushSettings {
    #[cfg(windows)]
    pub fn is_default(&self) -> bool {
        self.port.is_none() && self.tokens.is_empty()
    }

    pub(crate) fn ensure_token(&mut self, producer: &str) -> Result<(), String> {
        if !self
            .tokens
            .get(producer)
            .is_some_and(|token| valid_token(token))
        {
            self.rotate_token(producer)?;
        }
        Ok(())
    }

    pub(crate) fn rotate_token(&mut self, producer: &str) -> Result<(), String> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| "could not generate a connection token")?;
        let mut token = String::with_capacity(64);
        for byte in bytes {
            write!(token, "{byte:02x}").expect("writing to a String cannot fail");
        }
        self.tokens.insert(producer.to_owned(), token);
        Ok(())
    }
}

fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

type Consumer = Arc<dyn Fn(Instant, i64, bool, String) -> bool + Send + Sync>;
type Connections = Arc<Mutex<Routing>>;

#[derive(Default)]
struct Routing {
    routes: BTreeMap<String, Route>,
    consumers: BTreeMap<String, Consumer>,
}

struct Route {
    spec: CanonicalLoopbackHttpPush,
    token: String,
    window: Instant,
    count: u8,
    dropped: bool,
}

#[derive(Clone, Default)]
pub(crate) struct PluginHttpPushHost(Arc<Mutex<HostState>>);

#[derive(Default)]
struct HostState {
    listener: Option<Listener>,
    routes: Connections,
    error: Option<String>,
}

pub(crate) struct Attachment {
    routes: Connections,
    producer: String,
    consumer: Consumer,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        let mut routing = lock(&self.routes);
        if routing
            .consumers
            .get(&self.producer)
            .is_some_and(|current| Arc::ptr_eq(current, &self.consumer))
        {
            routing.consumers.remove(&self.producer);
        }
    }
}

impl PluginHttpPushHost {
    pub(crate) fn configure(
        &self,
        requested: &mut PluginHttpPushSettings,
        specs: BTreeMap<String, CanonicalLoopbackHttpPush>,
        persist: impl FnOnce(&PluginHttpPushSettings) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut state = lock(&self.0);
        let mut next = requested.clone();
        for producer in specs.keys() {
            next.ensure_token(producer)?;
        }
        let needs_listener = !specs.is_empty();
        let same_port = state
            .listener
            .as_ref()
            .is_some_and(|l| Some(l.port) == next.port);
        let replacement = if needs_listener && !same_port {
            match Listener::bind(next.port.unwrap_or(0), Arc::clone(&state.routes)) {
                Ok(listener) => {
                    next.port = Some(listener.port);
                    Some(listener)
                }
                Err(error) => {
                    if state.listener.is_none() {
                        state.error = Some(error.clone());
                    }
                    return Err(error);
                }
            }
        } else {
            None
        };
        // While the settings transaction commits, block delivery and keep
        // the old listener and credentials intact if persistence fails.
        {
            let mut routing = lock(&state.routes);
            persist(&next)?;
            routing
                .routes
                .retain(|producer, _| specs.contains_key(producer));
            for (producer, spec) in specs {
                let token = next.tokens[&producer].clone();
                let route = routing.routes.entry(producer).or_insert_with(|| Route {
                    spec: spec.clone(),
                    token: token.clone(),
                    window: Instant::now(),
                    count: 0,
                    dropped: false,
                });
                route.spec = spec;
                route.token = token;
            }
            if replacement.is_some() || !needs_listener {
                if let Some(listener) = &state.listener {
                    listener.stop.store(true, Ordering::Relaxed);
                }
            }
        }
        *requested = next;
        if let Some(listener) = replacement {
            listener.ready.store(true, Ordering::Relaxed);
            state.listener = Some(listener);
        } else if !needs_listener {
            state.listener = None;
        }
        state.error = None;
        Ok(())
    }

    pub(crate) fn status(&self) -> (Option<u16>, Option<String>) {
        let state = lock(&self.0);
        (state.listener.as_ref().map(|l| l.port), state.error.clone())
    }

    pub(crate) fn stop(&self) {
        let mut state = lock(&self.0);
        {
            let mut routing = lock(&state.routes);
            routing.routes.clear();
            routing.consumers.clear();
        }
        state.listener = None;
    }

    pub(crate) fn attach(
        &self,
        producer: &str,
        accept: impl Fn(Instant, i64, bool, String) -> bool + Send + Sync + 'static,
    ) -> Attachment {
        let routes = Arc::clone(&lock(&self.0).routes);
        let consumer: Consumer = Arc::new(accept);
        lock(&routes)
            .consumers
            .insert(producer.to_owned(), Arc::clone(&consumer));
        Attachment {
            routes,
            producer: producer.to_owned(),
            consumer,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Listener {
    port: u16,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    fn bind(port: u16, routes: Connections) -> Result<Self, String> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|e| format!("Could not listen on 127.0.0.1:{port}: {e}"))?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = socket.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&stop);
        let active = Arc::clone(&ready);
        let thread = thread::Builder::new()
            .name("clipline-plugin-http-push".into())
            .spawn(move || {
                while !cancellation.load(Ordering::Relaxed) {
                    if !active.load(Ordering::Relaxed) {
                        thread::park_timeout(SOCKET_POLL);
                        continue;
                    }
                    if let Ok((stream, _)) = socket.accept() {
                        handle(stream, port, &routes, &cancellation);
                    } else {
                        thread::park_timeout(SOCKET_POLL);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            port,
            stop,
            ready,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn handle(mut stream: TcpStream, port: u16, routes: &Connections, stop: &AtomicBool) {
    if stream.set_read_timeout(Some(SOCKET_POLL)).is_err()
        || stream.set_write_timeout(Some(SOCKET_POLL)).is_err()
    {
        return;
    }
    let code = handle_request(&mut stream, port, routes, stop).unwrap_or_else(|code| code);
    let status = match code {
        200 => "200 OK",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        408 => "408 Request Timeout",
        413 => "413 Payload Too Large",
        429 => "429 Too Many Requests",
        431 => "431 Request Header Fields Too Large",
        _ => "400 Bad Request",
    };
    let allow = if code == 405 { "Allow: POST\r\n" } else { "" };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{allow}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    if code >= 400 && stream.shutdown(Shutdown::Write).is_ok() {
        // Closing with unread request bytes can reset the socket before
        // the peer receives an early rejection.
        let until = Instant::now() + SOCKET_POLL;
        let mut discard = [0; 4096];
        while read_chunk(&mut stream, &mut discard, until, stop).is_ok() {}
    }
}

struct RequestHead {
    producer: String,
    content_length: usize,
    bearer: Option<String>,
}

fn parse_head(bytes: &[u8], port: u16) -> Result<Option<(usize, RequestHead)>, u16> {
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut request = httparse::Request::new(&mut headers);
    let header_len = match request.parse(bytes).map_err(|_| 400u16)? {
        httparse::Status::Partial => return Ok(None),
        httparse::Status::Complete(len) if len <= MAX_HEADER_BYTES => len,
        _ => return Err(431),
    };
    let mut host = None;
    let mut bearer = None;
    let mut length = None;
    for header in request.headers {
        let name = header.name;
        if name.eq_ignore_ascii_case("origin") {
            return Err(403);
        }
        let value = std::str::from_utf8(header.value).map_err(|_| 400u16)?;
        if name.eq_ignore_ascii_case("host") && host.replace(value).is_some() {
            return Err(403);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(400);
        }
        if name.eq_ignore_ascii_case("authorization") && bearer.replace(value).is_some() {
            return Err(400);
        }
        if name.eq_ignore_ascii_case("content-length")
            && (value.is_empty()
                || !value.bytes().all(|b| b.is_ascii_digit())
                || length.replace(value).is_some())
        {
            return Err(400);
        }
    }
    if !host.is_some_and(|value| loopback_host(value, port)) {
        return Err(403);
    }
    if request.method != Some("POST") {
        return Err(405);
    }
    let producer = request
        .path
        .and_then(|path| path.strip_prefix("/p/"))
        .filter(|id| clipline_plugin_protocol::validate_plugin_id(id).is_ok())
        .ok_or(404u16)?;
    let content_length = length.unwrap_or("0").parse::<usize>().map_err(|_| 413u16)?;
    if content_length > MAX_BODY_BYTES {
        return Err(413);
    }
    let bearer = bearer.and_then(|value| {
        let (scheme, token) = value.split_once(' ')?;
        scheme
            .eq_ignore_ascii_case("bearer")
            .then(|| token.to_owned())
    });
    Ok(Some((
        header_len,
        RequestHead {
            producer: producer.to_owned(),
            content_length,
            bearer,
        },
    )))
}

fn loopback_host(value: &str, port: u16) -> bool {
    let (hostname, valid_port) = value.split_once(':').map_or((value, true), |(host, raw)| {
        (host, raw.parse::<u16>() == Ok(port))
    });
    valid_port && (hostname == "127.0.0.1" || hostname.eq_ignore_ascii_case("localhost"))
}

fn read_chunk(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    until: Instant,
    stop: &AtomicBool,
) -> Result<usize, u16> {
    while Instant::now() < until && !stop.load(Ordering::Relaxed) {
        match stream.read(buffer) {
            Ok(0) => return Err(400),
            Ok(n) => return Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(400),
        }
    }
    Err(408)
}

fn handle_request(
    stream: &mut TcpStream,
    port: u16,
    routes: &Connections,
    stop: &AtomicBool,
) -> Result<u16, u16> {
    let until = Instant::now() + REQUEST_TIMEOUT;
    let mut bytes = Vec::with_capacity(4096);
    let mut chunk = [0; 4096];
    let (header_len, head) = loop {
        let n = read_chunk(stream, &mut chunk, until, stop)?;
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(parsed) = parse_head(&bytes, port)? {
            break parsed;
        }
        if bytes.len() >= MAX_HEADER_BYTES {
            return Err(431);
        }
    };
    let (spec, token, consumer) = {
        let routing = lock(routes);
        let route = routing.routes.get(&head.producer).ok_or(404u16)?;
        (
            route.spec.clone(),
            route.token.clone(),
            routing.consumers.get(&head.producer).cloned(),
        )
    };
    let length = header_len + head.content_length;
    while bytes.len() < length {
        let n = read_chunk(stream, &mut chunk, until, stop)?;
        bytes.extend_from_slice(&chunk[..n]);
    }
    let (received_at, unix_ms) = super::ingress_time();
    let unauthorized = if spec.ack_unauthorized_200 { 200 } else { 401 };
    let authentic = |candidate: Option<&str>| {
        candidate.is_some_and(|value| bool::from(token.as_bytes().ct_eq(value.as_bytes())))
    };
    if spec.auth_mode == HttpPushAuthMode::BearerHeader && !authentic(head.bearer.as_deref()) {
        return Ok(unauthorized);
    }
    let parsed = serde_json::from_slice::<Value>(&bytes[header_len..length]);
    let mut event = match parsed {
        Ok(Value::Object(object)) => Value::Object(object),
        _ if spec.auth_mode == HttpPushAuthMode::BodyToken => return Ok(unauthorized),
        _ => return Err(400),
    };
    if spec.auth_mode == HttpPushAuthMode::BodyToken {
        let Some((parent, leaf)) = spec
            .body_token_pointer
            .as_deref()
            .and_then(|p| p.rsplit_once('/'))
        else {
            return Ok(unauthorized);
        };
        let leaf = leaf.replace("~1", "/").replace("~0", "~");
        let Some(parent) = event.pointer_mut(parent) else {
            return Ok(unauthorized);
        };
        let removed = match parent {
            Value::Object(map) => map.remove(&leaf),
            Value::Array(array) => leaf
                .parse::<usize>()
                .ok()
                .filter(|i| i.to_string() == leaf && *i < array.len())
                .map(|i| array.remove(i)),
            _ => None,
        };
        if !authentic(removed.as_ref().and_then(Value::as_str)) {
            return Ok(unauthorized);
        }
    }
    let mut routing = lock(routes);
    let current = routing.consumers.get(&head.producer).cloned();
    let route = routing.routes.get_mut(&head.producer).ok_or(404u16)?;
    if !bool::from(route.token.as_bytes().ct_eq(token.as_bytes()))
        || route.spec != spec
        || stop.load(Ordering::Relaxed)
    {
        return Ok(unauthorized);
    }
    if received_at.saturating_duration_since(route.window) >= Duration::from_secs(1) {
        route.count = 0;
        route.window = received_at;
    }
    if route.count >= RATE_LIMIT {
        route.dropped = true;
        return Err(429);
    }
    route.count += 1;
    if let (Some(consumer), Some(current)) = (consumer, current) {
        if Arc::ptr_eq(&consumer, &current) {
            let json = event.to_string();
            if json.len() > clipline_plugin_protocol::MAX_EVENT_BYTES {
                route.dropped = true;
                return Err(413);
            }
            if consumer(received_at, unix_ms, route.dropped, json) {
                route.dropped = false;
            }
        }
    }
    Ok(200)
}

#[cfg(test)]
mod tests;
