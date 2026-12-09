use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::{Duration, Instant};

const TOKEN: &str = "abcdef0123456789ABCDEF";

fn token() -> GsiToken {
    GsiToken::parse(TOKEN).unwrap()
}

fn test_limits() -> GsiLimits {
    GsiLimits {
        read_timeout: Duration::from_millis(300),
        ..GsiLimits::default()
    }
}

fn start(capacity: usize, limits: GsiLimits) -> (GsiListener, Receiver<GsiPost>) {
    let (tx, rx) = sync_channel(capacity);
    let listener = GsiListener::start_on_free_port(token(), limits, tx).expect("bind loopback");
    (listener, rx)
}

fn payload(token: Option<&str>) -> String {
    let auth = token
        .map(|t| format!(r#""auth":{{"token":"{t}"}},"#))
        .unwrap_or_default();
    format!(r#"{{{auth}"map":{{"phase":"live","round":3}},"provider":{{"steamid":"1"}}}}"#)
}

/// Send one raw request and return the status code (None if the server
/// closed without answering).
fn send(port: u16, request: &[u8]) -> Option<u16> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let _ = stream.write_all(request);
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let text = String::from_utf8_lossy(&response);
    text.strip_prefix("HTTP/1.1 ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse().ok())
}

fn post(port: u16, body: &str, extra_headers: &str) -> Option<u16> {
    let request = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    send(port, request.as_bytes())
}

#[test]
fn authorized_post_is_acked_and_forwarded_without_auth() {
    let (listener, rx) = start(8, test_limits());

    assert_eq!(post(listener.port(), &payload(Some(TOKEN)), ""), Some(200));

    let forwarded = rx.recv_timeout(Duration::from_secs(2)).expect("forwarded post");
    assert!(!forwarded.json.contains("auth"), "{}", forwarded.json);
    assert!(!forwarded.json.contains(TOKEN), "{}", forwarded.json);
    let value: serde_json::Value = serde_json::from_str(&forwarded.json).unwrap();
    assert_eq!(value["map"]["round"], 3);
    assert!(!forwarded.dropped_before);
    assert_eq!(listener.stats().forwarded, 1);
    listener.shutdown();
}

#[test]
fn http_ingress_captures_both_clocks_before_ack() {
    let (listener, rx) = start(1, test_limits());
    let before = (Instant::now(), crate::util::unix_now_ms_i64());
    assert_eq!(post(listener.port(), &payload(Some(TOKEN)), ""), Some(200));
    let after = (Instant::now(), crate::util::unix_now_ms_i64());

    let forwarded = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!((before.0..=after.0).contains(&forwarded.received_at));
    assert!((before.1..=after.1).contains(&forwarded.received_unix_ms));
    listener.shutdown();
}

#[test]
fn requests_with_an_origin_or_a_non_loopback_host_are_forbidden() {
    let (listener, rx) = start(8, test_limits());
    let port = listener.port();
    let body = payload(Some(TOKEN));

    assert_eq!(post(port, &body, "Origin: https://evil.example\r\n"), Some(403));
    let rebinding = format!(
        "POST / HTTP/1.1\r\nHost: evil.example:{port}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert_eq!(send(port, rebinding.as_bytes()), Some(403));
    let no_host = format!("POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    assert_eq!(send(port, no_host.as_bytes()), Some(403));
    assert_eq!(
        send(port, format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()),
        Some(405)
    );

    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert_eq!(listener.stats().forwarded, 0);
    listener.shutdown();
}

#[test]
fn missing_or_wrong_token_is_acked_but_never_forwarded() {
    let (listener, rx) = start(8, test_limits());
    let port = listener.port();

    assert_eq!(post(port, &payload(None), ""), Some(200));
    assert_eq!(post(port, &payload(Some("wrongtoken0123456789")), ""), Some(200));
    assert_eq!(post(port, "[1,2,3]", ""), Some(200));

    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    assert_eq!(listener.stats().unauthorized, 3);
    listener.shutdown();
}

#[test]
fn a_full_consumer_never_delays_the_ack_and_flags_the_gap() {
    let (listener, rx) = start(1, test_limits());
    let port = listener.port();

    let started = Instant::now();
    for _ in 0..5 {
        assert_eq!(post(port, &payload(Some(TOKEN)), ""), Some(200));
    }
    assert!(started.elapsed() < Duration::from_secs(2), "acks must not wait on the consumer");
    assert_eq!(listener.stats().dropped, 4);

    assert!(!rx.recv().unwrap().dropped_before, "first post queued cleanly");
    assert_eq!(post(port, &payload(Some(TOKEN)), ""), Some(200));
    let next = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(next.dropped_before, "the post after a gap carries telemetry_dropped");
    listener.shutdown();
}

#[test]
fn oversized_bodies_and_headers_are_rejected() {
    let (listener, rx) = start(8, test_limits());
    let port = listener.port();

    let huge = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY_BYTES + 1
    );
    assert_eq!(send(port, huge.as_bytes()), Some(413));

    let big_header = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Pad: {}\r\nContent-Length: 2\r\n\r\n{{}}",
        "a".repeat(MAX_HEADER_BYTES)
    );
    assert_eq!(send(port, big_header.as_bytes()), Some(431));

    let no_length = format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n{{}}");
    assert_eq!(send(port, no_length.as_bytes()), Some(411));

    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    listener.shutdown();
}

#[test]
fn a_silent_client_is_dropped_after_the_read_timeout() {
    let (listener, _rx) = start(8, test_limits());
    let mut idle = TcpStream::connect(("127.0.0.1", listener.port())).unwrap();
    idle.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 64];
    let read = idle.read(&mut buf).unwrap_or(0);
    assert_eq!(read, 0, "server closes a silent connection without answering");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    listener.shutdown();
}

#[test]
fn connections_beyond_the_cap_are_refused_while_others_hang() {
    let limits = GsiLimits {
        read_timeout: Duration::from_secs(2),
        max_connections: 2,
        ..GsiLimits::default()
    };
    let (listener, _rx) = start(8, limits);
    let port = listener.port();
    let _hold_a = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _hold_b = TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::thread::sleep(Duration::from_millis(100));

    assert_eq!(
        post(port, &payload(Some(TOKEN)), ""),
        None,
        "a connection over the cap is closed without an answer"
    );
    assert_eq!(listener.stats().refused_connections, 1);
    assert_eq!(listener.stats().forwarded, 0);
    listener.shutdown();
}

#[test]
fn posts_over_the_rate_cap_are_acked_and_dropped() {
    let limits = GsiLimits {
        max_posts_per_second: 3,
        ..test_limits()
    };
    let (listener, rx) = start(64, limits);
    let port = listener.port();

    for _ in 0..8 {
        assert_eq!(post(port, &payload(Some(TOKEN)), ""), Some(200));
    }

    let forwarded = rx.try_iter().count();
    assert!(forwarded <= 4, "rate cap let {forwarded} posts through");
    assert!(listener.stats().rate_limited >= 4);
    listener.shutdown();
}

#[test]
fn an_occupied_port_reports_a_conflict_and_a_free_port_rebind_works() {
    let (first, _rx) = start(8, test_limits());
    let (tx, _rx2) = sync_channel(8);

    match GsiListener::start(first.port(), token(), test_limits(), tx.clone()) {
        Err(BindError::PortInUse(port)) => assert_eq!(port, first.port()),
        Err(other) => panic!("expected PortInUse, got {other:?}"),
        Ok(_) => panic!("expected PortInUse, got a listener"),
    }

    let rebound = GsiListener::start_on_free_port(token(), test_limits(), tx).unwrap();
    assert_ne!(rebound.port(), first.port());
    rebound.shutdown();
    first.shutdown();
}

#[test]
fn shutdown_is_prompt_and_releases_the_port() {
    let (listener, _rx) = start(8, test_limits());
    let port = listener.port();
    let started = Instant::now();
    listener.shutdown();
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    std::net::TcpListener::bind(("127.0.0.1", port)).expect("port released");
}

#[test]
fn token_never_appears_in_debug_output() {
    let (listener, _rx) = start(8, test_limits());
    let debug = format!("{listener:?}");
    assert!(!debug.contains(TOKEN), "{debug}");
    listener.shutdown();
}

#[test]
fn tokens_are_alphanumeric_bounded_and_redacted_in_debug() {
    let generated = GsiToken::generate();
    assert_eq!(GsiToken::parse(generated.as_str()), Ok(generated.clone()));
    assert!(generated.as_str().len() >= 32);
    assert_ne!(GsiToken::generate(), generated, "tokens are random");

    for bad in ["", "short", "has space 0123456789", "quote\"0123456789ab", "{}0123456789abcdef"] {
        assert!(GsiToken::parse(bad).is_err(), "{bad:?} must be rejected");
    }
    assert!(GsiToken::parse(&"a".repeat(65)).is_err());

    let debug = format!("{:?}", GsiToken::parse(TOKEN).unwrap());
    assert!(!debug.contains("abcdef0123456789"), "{debug}");
}
