use super::*;
use clipline_plugin_protocol::{CanonicalTelemetry, HttpPushAuthMode, TelemetryManifestSpec};

#[test]
fn dota_gsi_posts_reach_worker_and_clip_sidecar_without_the_token() {
    let mut package = game_plugins::test_cs2_worker_plugin();
    package.manifest.id = "dota_test".into();
    package.manifest.game_key = "dota2".into();
    package.manifest.game_name = "Dota 2".into();
    package.manifest.executable_names = vec!["dota2.exe".into()];
    package.manifest.telemetry_source = None;
    package.manifest.telemetry = Some(TelemetryManifestSpec::LoopbackHttpPush {
        auth_mode: HttpPushAuthMode::BodyToken,
        body_token_pointer: Some("/auth/token".into()),
        ack_unauthorized_200: true,
        setup_hint: None,
    });
    package.bundle_js = r#"
        function createPlugin() {
            return {
                init() { return {}; },
                step(state, event) {
                    return { state, outputs: [{
                        op: "upsert_marker", id: event.map, kind: "map",
                        label_override: JSON.stringify(event)
                    }] };
                }
            };
        }
    "#
    .into();
    let CanonicalTelemetry::LoopbackHttpPush(spec) = package.manifest.telemetry().unwrap() else {
        panic!("Dota fixture must use the shared HTTP listener");
    };
    let host = PluginHttpPushHost::default();
    let mut settings = crate::settings::games::PluginHttpPushSettings::default();
    host.configure(&mut settings, [("dota_test".into(), spec)].into(), |_| {
        Ok(())
    })
    .unwrap();
    let session_clock = PluginSessionClock::now();
    let mut controller = PluginSessionController::start_with_config(
        PluginDriverConfig {
            package,
            detection_generation: 42,
            session_clock,
            worker_location: WorkerLocation::Found(find_built_worker_exe()),
            settings_json: "{}".into(),
            timeouts: SupervisorTimeouts {
                init_wall_timeout: Duration::from_secs(10),
                ..SupervisorTimeouts::default()
            },
            custom_launcher: None,
            status_callback: None,
            log_callback: None,
        },
        None,
    );
    controller.attach_http_push(&host);
    let port = settings.port.unwrap();
    let secret = &settings.tokens["dota_test"];
    let post = |token: &str, map: &str, headers: &str| {
        let body =
            serde_json::json!({"auth": {"token": token, "other": 7}, "map": map}).to_string();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(stream, "POST /p/dota_test HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response.split_whitespace().nth(1).unwrap().to_owned()
    };
    assert_eq!(post("incorrect", "wrong-token", ""), "200");
    assert_eq!(
        post(secret, "browser", "Origin: http://localhost\r\n"),
        "403"
    );
    assert_eq!(post(secret, "live", ""), "200");
    let end = session_clock.t0.elapsed().as_secs_f64() + 1.0;
    let flush = controller.request_save_flush(0.0, end, Duration::from_secs(8), false);
    let mut markers = clipline_events::MarkerLog::new().clip_markers(0.0, end);
    await_and_attach_plugin_data(&mut markers, Some(flush));
    let dir = TestDir::new("clipline-http-push", "dota-sidecar");
    let sidecar_path = dir.path().join("match.markers.json");
    std::fs::write(&sidecar_path, serde_json::to_vec(&markers).unwrap()).unwrap();
    let sidecar = std::fs::read_to_string(sidecar_path).unwrap();
    let markers: ClipMarkers = serde_json::from_str(&sidecar).unwrap();
    let ParsedPluginData::V1(data) = parse_plugin_data(markers.plugin_data.as_deref()) else {
        panic!("expected a PluginDataV1 sidecar");
    };
    assert_eq!(data.game_key, "dota2");
    assert_eq!(data.markers.len(), 1);
    assert!(!data.partial);
    assert!(!sidecar.contains(secret));
    assert!(!sidecar.contains("wrong-token"));
    assert!(!sidecar.contains("browser"));
    assert!(!sidecar.contains("token"));
    assert!(sidecar.contains(r#"\"other\":7"#));
    assert!(sidecar.contains("live"));
}
