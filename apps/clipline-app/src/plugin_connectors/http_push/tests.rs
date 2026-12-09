#[test]
fn http_push_rejects_spoofed_requests_and_strips_body_token() {
    use clipline_plugin_protocol::{CanonicalLoopbackHttpPush, HttpPushAuthMode};
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let host = crate::plugin_connectors::http_push::PluginHttpPushHost::default();
    let mut settings = super::PluginHttpPushSettings::default();
    let spec = CanonicalLoopbackHttpPush {
        auth_mode: HttpPushAuthMode::BodyToken,
        body_token_pointer: Some("/auth/token".into()),
        ack_unauthorized_200: true,
        setup_hint: None,
    };
    host.configure(&mut settings, [("dota_test".into(), spec)].into(), |_| {
        Ok(())
    })
    .unwrap();
    let port = settings.port.unwrap();
    let token = settings.tokens["dota_test"].clone();
    assert_eq!(token.len(), 64);
    let (tx, rx) = std::sync::mpsc::channel();
    let _attachment = host.attach("dota_test", move |_, _, _, json| tx.send(json).is_ok());
    let post = |method: &str, path: &str, extra: &str, token: &str| {
        let body = serde_json::json!({"auth":{"token":token,"keep":42},"map":"live"}).to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap()
    };
    assert_eq!(post("GET", "/p/dota_test", "", &token), 405);
    assert_eq!(post("POST", "/p/dota_test?x=1", "", &token), 404);
    assert_eq!(
        post(
            "POST",
            "/p/dota_test",
            "Origin: http://localhost\r\n",
            &token
        ),
        403
    );
    assert_eq!(
        post("POST", "/p/dota_test", "Host: example.org\r\n", &token),
        403
    );
    assert_eq!(post("POST", "/p/dota_test", "", "wrong"), 200);
    assert!(rx.try_recv().is_err());
    assert_eq!(post("POST", "/p/dota_test", "", &token), 200);
    let delivered: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
    assert_eq!(
        delivered,
        serde_json::json!({"auth":{"keep":42},"map":"live"})
    );
}

#[test]
fn http_push_preserves_live_port_and_token_when_rebind_cannot_be_saved() {
    use super::*;

    let host = PluginHttpPushHost::default();
    let mut settings = PluginHttpPushSettings::default();
    let specs: BTreeMap<_, _> = [(
        "fixture".into(),
        CanonicalLoopbackHttpPush {
            auth_mode: HttpPushAuthMode::BearerHeader,
            body_token_pointer: None,
            ack_unauthorized_200: false,
            setup_hint: None,
        },
    )]
    .into();
    host.configure(&mut settings, specs.clone(), |_| Ok(()))
        .unwrap();
    let port = settings.port.unwrap();
    let original_token = settings.tokens["fixture"].clone();
    let mut requested = settings.clone();
    requested.port = None;
    requested.rotate_token("fixture").unwrap();
    assert_eq!(
        host.configure(&mut requested, specs, |_| Err("disk full".into())),
        Err("disk full".into())
    );
    assert_eq!(host.status(), (Some(port), None));
    assert_eq!(
        lock(&lock(&host.0).routes).routes["fixture"].token,
        original_token
    );
    host.stop();
    assert_eq!(host.status(), (None, None));
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
}
