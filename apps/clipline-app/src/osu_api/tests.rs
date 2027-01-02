use super::*;
use crate::osu_enrichment::{pending_path, OsuEnrichmentStatus, OsuPendingEnrichment};
use clipline_test_utils::TestDir;

#[test]
fn non_numeric_usernames_are_resolved_before_recent_score_requests() {
    assert_eq!(osu_user_lookup_segment("Dain"), "@Dain");
    assert_eq!(osu_user_lookup_segment("@Dain"), "@Dain");
    assert_eq!(osu_user_lookup_segment("3426414"), "3426414");

    let resolved = ResolvedOsuUser {
        id: "3426414".into(),
        username: Some("Dain".into()),
    };
    assert_eq!(resolved.id, "3426414");
    assert_eq!(resolved.username.as_deref(), Some("Dain"));
}

#[test]
fn normalize_score_keeps_beatmap_cover_and_star_rating() {
    let raw: RawOsuScore = serde_json::from_value(serde_json::json!({
        "id": 998877,
        "beatmap": {
            "id": 123,
            "version": "Extra",
            "total_length": 178,
            "difficulty_rating": 6.54321
        },
        "beatmapset": {
            "id": 456,
            "title": "Exit This Earth's Atomosphere",
            "artist": "Camellia",
            "creator": "Sotarks",
            "covers": {
                "list": "https://assets.ppy.sh/beatmaps/456/covers/list.jpg",
                "card": "https://assets.ppy.sh/beatmaps/456/covers/card.jpg"
            }
        },
        "mods": [{"acronym": "HD"}],
        "rank": "A",
        "passed": true,
        "accuracy": 0.9876,
        "ended_at": "2026-07-01T04:10:00Z"
    }))
    .expect("deserialize score");

    let score = normalize_score(raw).expect("normalize score");

    assert_eq!(
        score.cover_url.as_deref(),
        Some("https://assets.ppy.sh/beatmaps/456/covers/list.jpg")
    );
    assert_eq!(score.star_rating, Some(6.54321));
}

#[test]
fn blank_secret_save_reuses_existing_secret_when_target_changes() {
    let plan = plan_osu_credential_save(
        "61835",
        "Dain",
        None,
        Some("Clipline osu!:61835:3426414"),
        Some("stored-secret"),
    )
    .expect("existing secret can be reused");

    assert_eq!(plan.target, "Clipline osu!:61835:Dain");
    assert_eq!(plan.secret_to_write.as_deref(), Some("stored-secret"));
    assert_eq!(
        plan.delete_target.as_deref(),
        Some("Clipline osu!:61835:3426414")
    );
}

#[test]
fn blank_secret_save_without_existing_secret_keeps_settings_unchanged() {
    let error = plan_osu_credential_save(
        "61835",
        "Dain",
        None,
        Some("Clipline osu!:61835:3426414"),
        None,
    )
    .err().expect("missing stored secret should be actionable");

    assert!(error.contains("client secret"));
}

#[tokio::test]
async fn pending_retry_without_api_credentials_reports_no_visible_update() {
    let dir = TestDir::new("clipline-osu-api", "retry-no-credentials");
    let clip = dir.path().join("session.mp4");
    std::fs::write(&clip, b"").unwrap();
    let pending = OsuPendingEnrichment {
        schema_version: 1,
        clip_path: clip.display().to_string(),
        recording_start_unix: 1_820_000_000,
        recording_end_unix: 1_820_000_120,
        clip_duration_s: 120.0,
        status: OsuEnrichmentStatus::Pending,
        attempts: 0,
        pagination_ceiling_reached: false,
        title_events: Vec::new(),
        message: None,
        account: None,
    };
    std::fs::write(
        pending_path(&clip),
        serde_json::to_string_pretty(&pending).unwrap(),
    )
    .unwrap();

    let changed =
        retry_pending_enrichment_with_settings(&OsuApiSettings::default(), dir.path().into())
            .await
            .unwrap();

    assert!(
        !changed,
        "missing osu! API credentials should not trigger an osu-enrichment-updated refresh loop"
    );
}

#[test]
fn enrichment_pass_lease_coalesces_per_root_and_releases_on_drop() {
    let first = TestDir::new("clipline-osu-api", "single-flight-first");
    let second = TestDir::new("clipline-osu-api", "single-flight-second");

    let lease = EnrichmentPassLease::try_acquire(first.path())
        .unwrap()
        .expect("first pass owns root");
    assert!(
        EnrichmentPassLease::try_acquire(first.path())
            .unwrap()
            .is_none(),
        "overlapping pass is coalesced"
    );
    let other = EnrichmentPassLease::try_acquire(second.path())
        .unwrap()
        .expect("another root remains independent");
    drop(other);
    drop(lease);

    assert!(
        EnrichmentPassLease::try_acquire(first.path())
            .unwrap()
            .is_some(),
        "root is released after the pass"
    );
}

fn connected(id: &str, name: &str) -> OsuApiSettings {
    OsuApiSettings {
        connected_user_id: Some(id.into()),
        connected_username: Some(name.into()),
        ..OsuApiSettings::default()
    }
}

#[test]
fn a_recording_belongs_to_the_account_it_was_made_with() {
    let own_app = OsuApiSettings {
        user: Some("3426414".into()),
        last_connected_username: Some("Dain".into()),
        ..OsuApiSettings::default()
    };
    // Saved as a name before the connection was tested, as an ID after.
    for account in ["3426414", "Dain", "@dain"] {
        assert!(own_app.is_account(account), "{account}");
    }
    assert!(!own_app.is_account("2"));

    let connected = OsuApiSettings {
        connected_user_id: Some("2".into()),
        ..own_app
    };
    assert_eq!(connected.account(), Some("2"));
    assert!(connected.is_account("2"));
    assert!(!connected.is_account("3426414"), "the own application is unused");
}

#[test]
fn an_expired_sign_in_does_not_fall_back_to_the_own_application() {
    let settings = OsuApiSettings {
        client_id: Some("1".into()),
        user: Some("3426414".into()),
        credential_target: Some("Clipline osu!:1:3426414".into()),
        connection_expired: true,
        ..connected("2", "Other")
    };
    let error = access_from_settings(&settings, None).err().unwrap();
    assert!(error.contains("expired"), "{error}");
}

#[test]
fn a_recording_started_before_an_account_change_has_no_account() {
    let state = RuntimeState::new(crate::settings::AppSettings::default(), None);
    let connect = |id: &str| {
        state
            .update_osu_with(|osu| osu.connected_user_id = Some(id.into()), |_| Ok(()))
            .unwrap()
            .osu
    };
    let now = crate::util::unix_now_i64();
    let first = connect("1");
    assert_eq!(first.account_for_recording(Some(now - 60)), None, "made before connecting");
    assert_eq!(first.account_for_recording(Some(now + 60)).as_deref(), Some("1"));
    assert_eq!(connect("2").account_for_recording(Some(now - 60)), None);

    // Testing an own application replaces the name with the ID.
    let by_name = OsuApiSettings {
        user: Some("Dain".into()),
        ..OsuApiSettings::default()
    };
    let mut by_id = OsuApiSettings {
        user: Some("3426414".into()),
        last_connected_username: Some("Dain".into()),
        ..OsuApiSettings::default()
    };
    by_id.note_account_change(&by_name, now);
    assert_eq!(by_id.account_for_recording(Some(now - 60)).as_deref(), Some("3426414"));
    // Setups from before this existed have no time yet.
    assert_eq!(by_name.account_for_recording(None).as_deref(), Some("Dain"));
}

/// Without network access in tests, reaching osu! would end in `Failed`.
#[tokio::test]
async fn a_known_player_is_not_looked_up_while_waiting_for_the_next_minute() {
    remember_osu_user(
        "Waiting Player",
        &ResolvedOsuUser {
            id: "990003".into(),
            username: None,
        },
    );
    reserve_fetch("990003").unwrap();
    for user in ["990003", "@waiting player", " Waiting Player "] {
        let access = OsuAccess::OwnApp(OsuApiConfig {
            client_id: "1".into(),
            client_secret: "unused".into(),
            user: user.into(),
        });
        assert!(
            matches!(
                fetch_recent_scores(&access, None).await,
                Err(FetchError::TooSoon(_))
            ),
            "{user}"
        );
    }
}

/// A pass stops before it asks osu! when nothing is due, and reports when to
/// come back when something is.
#[tokio::test]
async fn a_pass_only_covers_recent_recordings_of_the_current_account() {
    let settings = OsuApiSettings {
        connection_expired: false,
        ..connected("990001", "Dain")
    };
    let state = RuntimeState::new(crate::settings::AppSettings::default(), None);
    reserve_fetch("990001").unwrap();
    assert!(reserve_fetch("990001").is_err(), "one fetch per minute");
    for (case, account, ended_s_ago, due) in [
        ("own", Some("990001"), 60, true),
        ("other", Some("990002"), 60, false),
        ("unassigned", None, 60, false),
        ("old", Some("990001"), 2 * 24 * 60 * 60, false),
    ] {
        let dir = TestDir::new("clipline-osu-api", &format!("account-{case}"));
        let clip = dir.path().join("session.mp4");
        std::fs::write(&clip, b"").unwrap();
        let end = crate::util::unix_now_i64() - ended_s_ago;
        let pending = OsuPendingEnrichment {
            schema_version: 1,
            clip_path: clip.display().to_string(),
            recording_start_unix: end - 60,
            recording_end_unix: end,
            clip_duration_s: 60.0,
            status: OsuEnrichmentStatus::Pending,
            attempts: 0,
            pagination_ceiling_reached: false,
            title_events: Vec::new(),
            message: None,
            account: account.map(str::to_string),
        };
        std::fs::write(pending_path(&clip), serde_json::to_vec(&pending).unwrap()).unwrap();
        let (updated, _, retry) = enrichment_pass(&settings, Some(&state), dir.path())
            .await
            .unwrap();
        assert!(!updated);
        assert_eq!(retry.is_some(), due, "{case}");
        if let Some(retry) = retry {
            assert!(retry <= FETCH_INTERVAL, "waits out the minute since the last fetch");
        }
    }
}
