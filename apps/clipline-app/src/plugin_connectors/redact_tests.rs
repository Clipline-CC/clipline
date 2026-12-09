use super::redact;

#[test]
fn redacts_realistic_log_credentials_without_removing_event_ids() {
    for (line, secrets) in [
        (r#"LogShooter: MatchId=b6e1c581-27c2-45ab-a789-10dad69e7eb6 {"puuid": "8b0d70f6-7b84-4f03-8994-5b715a09b7e1"}"#, &["8b0d70f6"][..]),
        ("LogHttp: authorization: Bearer headerSecret x-riot-entitlements-jwt: entitlementSecret", &["headerSecret", "entitlementSecret"]),
        ("LogHttp: Authorization: Basic dXNlcjpwYXNz x-next: ok", &["dXNlcjpwYXNz"]),
        ("LogHttp: Authorization: Token tokSecret", &["tokSecret"]),
        (r#"LogHttp: Authorization: Token bareCred, nonce="bareNonce" x-next: ok"#, &["bareCred", "bareNonce"]),
        (r#"LogHttp: Authorization: Token token="railsSecret", nonce="nonceSecret" x-next: ok"#, &["railsSecret", "nonceSecret"]),
        (r#"LogHttp: Authorization: Digest username="u", response="digestSecret""#, &["digestSecret"]),
        ("LogHttp: Authorization: rawSecret next=1", &["rawSecret"]),
        (r#"LogHttp: token: Bearer "quotedBearerSecret""#, &["quotedBearerSecret"]),
        (r#"LogHttp: {"headers": "Authorization: Bearer bearerSecret", "token": "adjacentJsonSecret"}"#, &["bearerSecret", "adjacentJsonSecret"]),
        ("LogNet: https://example.test/?access_token=querySecret&password=passSecret&entitlement=xyz", &["querySecret", "passSecret", "xyz"]),
        ("COMBAT_LOG_EVENT subject=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA jwt=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJhIn0.signature", &["AAAAAAAAAAAA", "eyJhbGci"]),
    ] {
        let redacted = redact(line);
        assert!(redacted.contains("[REDACTED]"));
        for secret in secrets {
            assert!(!redacted.contains(secret));
        }
        if line.contains("MatchId") {
            assert!(redacted.contains("b6e1c581-27c2-45ab-a789-10dad69e7eb6"));
        }
    }
    let preserved = redact("LogMatch: Authorization: Bearer headerSecret, match_id=42");
    assert_eq!(preserved, "LogMatch: Authorization: Bearer [REDACTED], match_id=42");
}

#[test]
fn scanner_handles_a_long_near_match_without_repeated_suffix_scans() {
    let line = format!("LogHttp: eyJ{}?token=secret", "eyJ".repeat(100_000));
    assert!(redact(&line).ends_with("?token=[REDACTED]"));
}
