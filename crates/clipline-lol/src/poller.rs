use std::time::Instant;

use clipline_events::{recording_offset_s, ClockAnchor, GameEvent};

use crate::client::{Error, LiveClient};
use crate::normalize::normalize;
use crate::tracker::EventTracker;

/// A normalized poll plus the continuity signal needed by the owning app to
/// order match boundaries before the first event of a new match.
#[derive(Debug)]
pub struct PollBatch {
    pub events: Vec<GameEvent>,
    pub new_match: bool,
    pub game_time_s: f64,
}

/// One poll of the Live Client Data API (ddoc §5a, poll cadence ~1–2 Hz):
/// samples a fresh clock anchor, fetches events, dedupes by EventID,
/// normalizes, and stamps each new event's recording offset.
pub async fn poll_once(
    client: &LiveClient,
    tracker: &mut EventTracker,
    local_player: &str,
    recording_t0: Instant,
    emit_latency_s: f64,
) -> Result<Vec<GameEvent>, Error> {
    Ok(
        poll_once_with_continuity(client, tracker, local_player, recording_t0, emit_latency_s)
            .await?
            .events,
    )
}

/// Variant of [`poll_once`] that also reports a reliable new-match signal.
/// The tracker survives request failures because it is only updated after
/// both Live Client responses have completed successfully.
pub async fn poll_once_with_continuity(
    client: &LiveClient,
    tracker: &mut EventTracker,
    local_player: &str,
    recording_t0: Instant,
    emit_latency_s: f64,
) -> Result<PollBatch, Error> {
    // Anchor first, paired with the wall clock at the moment of sampling.
    // Re-sampling every poll lets game-clock pauses self-correct (ddoc §5).
    let game_time_s = client.game_time_s().await?;
    let anchor = ClockAnchor {
        game_time_s,
        sampled_at: Instant::now(),
    };
    // Reject an impossible wall-clock relation before fetching events or
    // advancing the cumulative tracker watermark.
    recording_offset_s(game_time_s, anchor, recording_t0, 0.0)
        .map_err(|error| Error::InvalidResponse(error.to_string()))?;

    let data = client.event_data().await?;
    let new_match = tracker.prepare_poll(game_time_s, &data.events);
    let events = tracker
        .fresh(&data.events)
        .into_iter()
        .map(|raw| -> Result<GameEvent, Error> {
            let mut ev = normalize(raw, local_player);
            ev.recording_offset_s = Some(
                recording_offset_s(raw.event_time, anchor, recording_t0, emit_latency_s)
                    .map_err(|error| Error::InvalidResponse(error.to_string()))?,
            );
            Ok(ev)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PollBatch {
        events,
        new_match,
        game_time_s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    #[tokio::test]
    async fn summary_reuses_the_ticks_game_time() {
        let server = MockServer::start_async().await;
        let stats = server
            .mock_async(|when, then| {
                when.path("/liveclientdata/gamestats");
                then.json_body(serde_json::json!({"gameTime": 123.5}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.path("/liveclientdata/eventdata");
                then.json_body(serde_json::json!({"Events": []}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.path("/liveclientdata/playerlist");
                then.json_body(serde_json::json!([{"summonerName": "Me", "championName": "Ahri"}]));
            })
            .await;
        let client = LiveClient::new(server.base_url()).unwrap();
        let batch = poll_once_with_continuity(
            &client,
            &mut EventTracker::default(),
            "Me",
            Instant::now(),
            0.0,
        )
        .await
        .unwrap();
        let summary = client
            .player_summary_at("Me", batch.game_time_s)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(summary.game_time_s, Some(123));
        stats.assert_calls_async(1).await;
    }
}
