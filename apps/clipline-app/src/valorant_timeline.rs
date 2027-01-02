//! VALORANT timeline markers, read from the log the game writes itself: when
//! rounds start and end, who touches the spike, the map and the player's agent.
//! The log has no kills and doesn't say who won a round.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clipline_events::{
    CardSummary, FieldUpdate, MarkerKindDef, MetadataGroup, PluginLogOp, PluginMarkerUpsert,
    PluginProducerMeta, PluginSnapshotUpdate, StoredFacet,
};
use tokio::sync::oneshot;

use crate::game_identity::VALORANT_ID;
use crate::markers::{MarkerSource, PollerMsg};
use crate::valorant_match::{log_path, state_change, LogFollower};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// A full defuse. Letting go and starting again within it is one attempt.
const SPIKE_ATTEMPT_S: f64 = 7.0;

/// Folders under `/Game/GameModes/` whose modes aren't played in rounds.
const MODES_WITHOUT_ROUNDS: &[&str] = &[
    "Deathmatch",
    "GunGame",
    "HURM",
    "NPEV2",
    "NewPlayerExperience",
    "ShootingRange",
    "SnowballFight",
];

pub(crate) fn spawn(recording_t0: Instant) -> MarkerSource {
    spawn_following(log_path(), recording_t0)
}

fn spawn_following(log: Option<PathBuf>, recording_t0: Instant) -> MarkerSource {
    let (tx, events) = mpsc::channel();
    let (stop, mut stopped) = oneshot::channel();
    let _ = tx.send(PollerMsg::Producer(producer()));
    let _ = tx.send(PollerMsg::Telemetry { t_s: 0.0, ops: marker_kinds() });
    let reader = Arc::new(Mutex::new(Reader {
        log: log.unwrap_or_default(),
        recording_t0,
        tx,
        follower: LogFollower::default(),
        timeline: Timeline::default(),
    }));
    let poll = move |reader: &Mutex<Reader>| {
        reader.lock().unwrap_or_else(PoisonError::into_inner).poll();
    };
    let background = Arc::clone(&reader);
    std::thread::Builder::new()
        .name("clipline-valorant-log".into())
        .spawn(move || {
            // Dropping the recorder's source closes the channel.
            while matches!(stopped.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                poll(&background);
                std::thread::sleep(POLL_INTERVAL);
            }
        })
        .expect("spawn VALORANT log thread");
    MarkerSource::following_a_file(events, stop, move || poll(&reader))
}

struct Reader {
    log: PathBuf,
    recording_t0: Instant,
    tx: Sender<PollerMsg>,
    follower: LogFollower,
    timeline: Timeline,
}

impl Reader {
    fn poll(&mut self) {
        let Self { log, recording_t0, tx, follower, timeline } = self;
        let recording_s = recording_t0.elapsed().as_secs_f64();
        let unix_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |now| now.as_secs_f64());
        let restarted = follower.read_new_lines(log, 0, |line| {
            let Some(logged_s) = timestamp(line) else { return };
            let t_s = recording_s - (unix_s - logged_s);
            let marker = timeline.read(line, t_s);
            // Earlier lines only tell where the match stands.
            if let Some(marker) = marker.filter(|_| t_s >= 0.0) {
                let _ = tx.send(PollerMsg::Telemetry { t_s, ops: vec![marker] });
            }
        });
        if matches!(restarted, Ok(true)) {
            timeline.start_over();
        }
        if let Some(details) = timeline.take_details() {
            let _ = tx.send(PollerMsg::Telemetry { t_s: recording_s, ops: vec![details] });
        }
    }
}

fn producer() -> PluginProducerMeta {
    PluginProducerMeta {
        game_key: VALORANT_ID.into(),
        game_name: "Valorant".into(),
        producer_id: VALORANT_ID.into(),
        producer_version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn marker_kinds() -> Vec<PluginLogOp> {
    [
        ("round_start", "info", "Round start", "●"),
        ("round_end", "info", "Round end", "○"),
        ("match_over", "info", "Match over", "■"),
        ("spike", "objective", "Spike", "◆"),
    ]
    .map(|(id, category, label, glyph)| PluginLogOp::DefineKind {
        id: id.into(),
        def: MarkerKindDef {
            category: category.into(),
            label: label.into(),
            glyph: glyph.into(),
            icon_ref: None,
        },
    })
    .into()
}

struct Timeline {
    has_rounds: bool,
    /// Counted from 1. Round ends carry the real number, so a game restarted
    /// mid-match is only off until the first one.
    round: u32,
    /// The barriers dropped and the round hasn't ended.
    round_live: bool,
    map: Option<String>,
    agent: Option<&'static str>,
    /// The player's own character, such as `Wushu_PC_C_2147428336`.
    pawn: String,
    last_spike: Option<(String, f64)>,
    details_changed: bool,
    markers: u32,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            has_rounds: true,
            round: 1,
            round_live: false,
            map: None,
            agent: None,
            pawn: String::new(),
            last_spike: None,
            details_changed: false,
            markers: 0,
        }
    }
}

impl Timeline {
    /// Keeps counting markers, so that their ids stay unique in a recording.
    fn start_over(&mut self) {
        *self = Self { markers: self.markers, ..Self::default() };
    }

    /// The marker `line` stands for, if any. `t_s` is its recording time.
    fn read(&mut self, line: &str, t_s: f64) -> Option<PluginLogOp> {
        if let Some(state) = state_change(line) {
            if !matches!(state, "InGame" | "TransitionToInGame") {
                self.start_over();
            }
            return None;
        }
        let (_, entry) = line.split_once("]Log")?;
        let (category, message) = entry.split_once(": ")?;
        match category {
            "MapLoadModel" => self.read_map(message),
            "PlayerController" => self.read_pawn(message),
            "ShooterGameState" => return self.read_round(message),
            "AbilitySystem" => return self.read_spike(message, t_s),
            _ => {}
        }
        None
    }

    fn read_map(&mut self, message: &str) {
        if !message.contains("[Local World: TRUE ") {
            return;
        }
        let Some((_, url)) = message.split_once("/Game/Maps/") else { return };
        let (path, options) = url.split_once('?').unwrap_or((url, ""));
        if let Some((_, mode)) = options.rsplit_once("game=/Game/GameModes/") {
            self.has_rounds = !MODES_WITHOUT_ROUNDS
                .contains(&mode.split('/').next().unwrap_or_default());
        }
        let map = map_name(path.rsplit('/').next().unwrap_or(path).trim_end_matches([']', '\r', '\n']));
        if self.map.as_deref() != Some(map) {
            self.map = Some(map.into());
            self.details_changed = true;
        }
    }

    fn read_pawn(&mut self, message: &str) {
        let Some((_, rest)) = message.split_once("] ClientRestart_Implementation('") else { return };
        let Some((pawn, _)) = rest.split_once('\'') else { return };
        let Some(agent) = pawn.split_once("_PC_C_").and_then(|(code, _)| agent_name(code)) else {
            return;
        };
        self.pawn = pawn.into();
        if self.agent != Some(agent) {
            self.agent = Some(agent);
            self.details_changed = true;
        }
    }

    fn read_round(&mut self, message: &str) -> Option<PluginLogOp> {
        if let Some((_, rest)) = message.split_once("Match Ended: Completion State: '") {
            self.round_live = false;
            let label = if rest.starts_with("Surrendered'") {
                "Match over (surrender)"
            } else {
                "Match over"
            };
            return Some(self.marker("match_over", Some(label.into()), None, false));
        }
        if !self.has_rounds {
            return None;
        }
        if let Some((_, rest)) = message.split_once("OnRoundEnded for round '") {
            let ended = rest.split_once('\'')?.0.parse::<u32>().ok()? + 1;
            self.round = ended + 1;
            self.round_live = false;
            self.last_spike = None;
            return Some(self.marker("round_end", Some(format!("Round {ended} end")), None, false));
        }
        // Logged when the buy phase starts, at server time 0, and again when
        // the barriers drop.
        let (_, rest) = message.split_once("Gameplay started at local time ")?;
        let (_, server_time) = rest.split_once("(server time ")?;
        let server_s = server_time.split_once(')')?.0.parse::<f64>().ok()?;
        if server_s < 1.0 || self.round_live {
            return None;
        }
        self.round_live = true;
        Some(self.marker("round_start", Some(format!("Round {}", self.round)), None, false))
    }

    fn read_spike(&mut self, message: &str, t_s: f64) -> Option<PluginLogOp> {
        let (_, rest) = message.split_once("InternalOnActiveGameplayEffectAdded ")?;
        let (pawn, effect) = rest.trim_end().split_once(' ')?;
        // Logged when a plant or defuse starts. Not which one, or whether it
        // was finished.
        if effect != "BombInteractionBuff_C" {
            return None;
        }
        if self
            .last_spike
            .as_ref()
            .is_some_and(|(last, at)| last == pawn && t_s - at < SPIKE_ATTEMPT_S)
        {
            return None;
        }
        self.last_spike = Some((pawn.into(), t_s));
        let agent = pawn.split_once("_PC_C_").and_then(|(code, _)| agent_name(code));
        let own = pawn == self.pawn;
        Some(self.marker("spike", None, agent, own))
    }

    fn marker(
        &mut self,
        kind: &str,
        label: Option<String>,
        actor: Option<&str>,
        own: bool,
    ) -> PluginLogOp {
        self.markers += 1;
        PluginLogOp::UpsertMarker(PluginMarkerUpsert {
            id: format!("{kind}-{}", self.markers),
            t_recording_s: None,
            kind: kind.into(),
            label_override: label.map_or(FieldUpdate::Unchanged, FieldUpdate::Set),
            actor: actor.map_or(FieldUpdate::Unchanged, |actor| FieldUpdate::Set(actor.into())),
            target: FieldUpdate::Unchanged,
            image_key: FieldUpdate::Unchanged,
            target_image_key: FieldUpdate::Unchanged,
            allegiance: FieldUpdate::Unchanged,
            badges: FieldUpdate::Unchanged,
            importance: Some(if own { 5 } else { 2 }),
            involves_local_player: Some(own),
            estimated: None,
        })
    }

    /// Map and agent for the clip, when they changed since the last call.
    fn take_details(&mut self) -> Option<PluginLogOp> {
        if !std::mem::take(&mut self.details_changed) {
            return None;
        }
        let map = self.map.as_deref();
        let facet = |key: &str, label: &str, value: Option<&str>| {
            value.map(|value| StoredFacet {
                key: key.into(),
                label: label.into(),
                value: value.into(),
                value_label: value.into(),
            })
        };
        Some(PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
            card: map.map_or(FieldUpdate::Unchanged, |map| {
                FieldUpdate::Set(CardSummary {
                    title: map.into(),
                    subtitle: self.agent.map(Into::into),
                    icon_ref: None,
                    stats: Vec::new(),
                    search_text: [Some(map), self.agent].into_iter().flatten().collect::<Vec<_>>().join(" "),
                })
            }),
            metadata_groups: self.agent.map_or(FieldUpdate::Unchanged, |agent| {
                FieldUpdate::Set(vec![MetadataGroup::Portrait {
                    title: agent.into(),
                    subtitle: map.map(Into::into),
                    image_ref: None,
                    stats: Vec::new(),
                }])
            }),
            facets: FieldUpdate::Set(
                [facet("map", "Map", map), facet("agent", "Agent", self.agent)]
                    .into_iter()
                    .flatten()
                    .collect(),
            ),
            match_id: FieldUpdate::Unchanged,
        }))
    }
}

/// Unix seconds from the UTC time each log entry starts with:
/// `[2027.01.02-09.35.03:503]`.
fn timestamp(line: &str) -> Option<f64> {
    let stamp = line.strip_prefix('[')?.get(..23)?;
    let number = |range: std::ops::Range<usize>| stamp.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // Days since 1970, with years counted from March so leap days come last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    let seconds = days * 86_400 + number(11..13)? * 3_600 + number(14..16)? * 60 + number(17..19)?;
    Some(seconds as f64 + number(20..23)? as f64 / 1_000.0)
}

/// Maps are logged by code name. One released later keeps its code name.
fn map_name(code: &str) -> &str {
    match code {
        "AbilityDraft" => "Gauntlet",
        "Bonsai" => "Split",
        "Canyon" => "Fracture",
        "Duality" => "Bind",
        "Foxtrot" => "Breeze",
        "HURM_Alley" => "District",
        "HURM_Bowl" => "Kasbah",
        "HURM_Helix" => "Drift",
        "HURM_HighTide" => "Glitch",
        "HURM_Yard" => "Piazza",
        "Infinity" => "Abyss",
        "Jam" => "Lotus",
        "Juliett" => "Sunset",
        "NPEV2" => "Basic Training",
        "Pitt" => "Pearl",
        "Plummet" => "Summit",
        "Port" => "Icebox",
        "Range" | "RangeV2" => "The Range",
        "Rook" => "Corrode",
        "Skirmish_A" => "Skirmish A",
        "Skirmish_B" => "Skirmish B",
        "Skirmish_C" => "Skirmish C",
        "Skirmish_D" => "Skirmish D",
        "Skirmish_E" => "Skirmish E",
        "Triad" => "Haven",
        other => other,
    }
}

/// Agents are logged by code name. Unknown ones stay out: the same lines also
/// name training bots and other characters.
fn agent_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "Aggrobot" => "Gekko",
        "BountyHunter" => "Fade",
        "Breach" => "Breach",
        "Cable" => "Deadlock",
        "Cashew" => "Tejo",
        "Clay" => "Raze",
        "Deadeye" => "Chamber",
        "Grenadier" => "KAY/O",
        "Guide" => "Skye",
        "Gumshoe" => "Cypher",
        "Hunter" => "Sova",
        "Iris" => "Miks",
        "Killjoy" => "Killjoy",
        "Mage" => "Harbor",
        "Nox" => "Vyse",
        "Pandemic" => "Viper",
        "Paprika" => "Hush",
        "Phoenix" => "Phoenix",
        "Pine" => "Veto",
        "Rift" => "Astra",
        "Sarge" => "Brimstone",
        "Sequoia" => "Iso",
        "Smonk" => "Clove",
        "Sprinter" => "Neon",
        "Stealth" => "Yoru",
        "Terra" => "Waylay",
        "Thorne" => "Sage",
        "Vampire" => "Reyna",
        "Wraith" => "Omen",
        "Wushu" => "Jett",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::{MarkerLog, ParsedPluginData, PluginDataV1};

    const LIVE: &str = "LogShooterGameState: Warning: Gameplay started at local time 30.062500 (server time 30.292187)";
    const BUY: &str = "LogShooterGameState: Warning: Gameplay started at local time 0.007812 (server time 0.000000)";
    const JETT: &str = "LogPlayerController: Warning: [77476] ClientRestart_Implementation('Wushu_PC_C_2147428336') - AcknowledgePawn('Wushu_PC_C_2147428336') - PrevPawn('None')";

    fn loaded(map: &str, mode: &str) -> String {
        format!("LogMapLoadModel: Update: [Map Name: {map} | Changed: FALSE] [Local World: TRUE | Changed: FALSE] [Match Setup: TRUE | Changed: TRUE] [Map Ready: FALSE | Changed: FALSE] [Map Complete: FALSE | Changed: FALSE] [URL: 10.0.0.1:7390/Game/Maps/{map}/{map}?Name=Player?SubjectBase64=MWQy?game=/Game/GameModes/{mode}/{mode}GameMode.{mode}GameMode_C#eden]")
    }

    fn round_end(index: u32) -> String {
        format!("LogShooterGameState: Warning: AShooterGameState::OnRoundEnded for round '{index}'")
    }

    fn spike(pawn: &str) -> String {
        format!("LogAbilitySystem: Warning: InternalOnActiveGameplayEffectAdded {pawn} BombInteractionBuff_C")
    }

    fn flow(state: &str) -> String {
        format!("LogGameFlowStateManager: [PlatformTime: 845.800292] Broadcasting state changed to {state}")
    }

    /// What a 1000-second recording saves for these `(time, log entry)` lines.
    fn recorded(lines: &[(f64, &str)]) -> PluginDataV1 {
        let mut log = MarkerLog::new();
        log.set_plugin_producer(producer());
        let log = log.plugin_log_mut().unwrap();
        log.apply_ops(&marker_kinds(), 0.0, 0.0, 5.0);
        let mut timeline = Timeline::default();
        for (t_s, entry) in lines {
            let line = format!("[2027.01.02-09.35.03:503][ 83]{entry}\r\n");
            let ops: Vec<_> = timeline.read(&line, *t_s).into_iter().chain(timeline.take_details()).collect();
            log.apply_ops(&ops, *t_s, *t_s, 5.0);
        }
        log.snapshot_plugin_data(0.0, 1000.0, false).expect("plugin data")
    }

    fn labels(data: &PluginDataV1) -> Vec<(f64, &str)> {
        data.markers
            .iter()
            .map(|m| (m.t_s, m.label_override.as_deref().or(m.actor.as_deref()).unwrap()))
            .collect()
    }

    #[test]
    fn a_match_gets_rounds_spikes_map_and_agent() {
        let data = recorded(&[
            (1.0, &loaded("Duality", "Bomb")),
            (2.0, JETT),
            (45.0, LIVE),
            (80.0, &spike("Thorne_PC_C_2147430194")),
            (90.0, &round_end(0)),
            (91.0, BUY),
            (121.0, LIVE),
            (150.0, &spike("Wushu_PC_C_2147428336")),
            (160.0, &round_end(1)),
            (160.1, "LogShooterGameState: Match Ended: Completion State: 'Surrendered'. Winning Team: 'Red' (Defender)"),
        ]);
        assert_eq!(
            labels(&data),
            [
                (45.0, "Round 1"),
                (80.0, "Sage"),
                (90.0, "Round 1 end"),
                (121.0, "Round 2"),
                (150.0, "Jett"),
                (160.0, "Round 2 end"),
                (160.1, "Match over (surrender)"),
            ]
        );
        let own: Vec<_> = data.markers.iter().filter(|m| m.involves_local_player).map(|m| m.t_s).collect();
        assert_eq!(own, [150.0]);
        let card = data.card.as_ref().unwrap();
        assert_eq!((card.title.as_str(), card.subtitle.as_deref()), ("Bind", Some("Jett")));
        let facets: Vec<_> = data.facets.iter().map(|f| (f.key.as_str(), f.value.as_str())).collect();
        assert_eq!(facets, [("map", "Bind"), ("agent", "Jett")]);
        assert!(data.markers.iter().all(|m| data.kinds.contains_key(&m.kind)));
    }

    #[test]
    fn round_numbers_follow_the_log_after_rejoining() {
        let data = recorded(&[(5.0, &round_end(6)), (36.0, LIVE)]);
        assert_eq!(labels(&data), [(5.0, "Round 7 end"), (36.0, "Round 8")]);
    }

    #[test]
    fn letting_go_of_the_spike_and_trying_again_is_one_attempt() {
        let (sage, jett) = (spike("Thorne_PC_C_1"), spike("Wushu_PC_C_2"));
        let data = recorded(&[(10.0, &sage), (12.0, &sage), (13.0, &jett), (60.0, &jett)]);
        let times: Vec<_> = data.markers.iter().map(|m| m.t_s).collect();
        assert_eq!(times, [10.0, 13.0, 60.0]);
    }

    #[test]
    fn modes_without_rounds_get_no_round_markers() {
        let data = recorded(&[
            (1.0, &loaded("NPEV2", "NPEV2")),
            (10.0, LIVE),
            (700.0, &round_end(19)),
            (700.1, "LogShooterGameState: Match Ended: Completion State: 'Completed'. Winning Team: 'Red' (Defender)"),
        ]);
        assert_eq!(labels(&data), [(700.1, "Match over")]);
        assert_eq!(data.card.unwrap().title, "Basic Training");
    }

    #[test]
    fn the_next_match_starts_over() {
        let data = recorded(&[
            (1.0, &loaded("NPEV2", "NPEV2")),
            (2.0, &flow("TransitionToMainMenu")),
            (3.0, &flow("TransitionToInGame")),
            (4.0, &loaded("Triad", "QuickBomb")),
            (30.0, LIVE),
        ]);
        assert_eq!(labels(&data), [(30.0, "Round 1")]);
        assert_eq!(data.card.unwrap().title, "Haven");
    }

    #[test]
    fn log_times_are_utc() {
        assert_eq!(timestamp("[1970.01.01-00.00.00:000][  0]Log"), Some(0.0));
        assert_eq!(timestamp("[2024.02.29-12.00.00:000][  0]Log"), Some(1_709_208_000.0));
        assert_eq!(timestamp("[2027.01.02-09.35.03:503][ 83]Log"), Some(1_798_882_503.503));
        assert_eq!(timestamp("\tRound 19 Performance:"), None);
        assert_eq!(timestamp("[é"), None);
    }

    #[test]
    fn saved_data_reads_back() {
        let data = recorded(&[(45.0, LIVE)]);
        let raw = clipline_events::encode_plugin_data_v1(&data).unwrap();
        assert!(matches!(clipline_events::parse_plugin_data(Some(&raw)), ParsedPluginData::V1(_)));
    }
    #[test]
    fn a_save_contains_what_the_game_just_logged() {
        let dir = clipline_test_utils::TestDir::new("clipline-valorant-timeline", "catch-up");
        let log = dir.path().join("ShooterGame.log");
        std::fs::write(&log, "Log file open\r\n").unwrap();
        let recording_t0 = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        let source = spawn_following(Some(log.clone()), recording_t0);
        std::thread::sleep(Duration::from_millis(100));
        let mut markers = MarkerLog::new();
        source.catch_up(&mut markers);

        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        let now = jiff::Timestamp::now().strftime("%Y.%m.%d-%H.%M.%S:%3f");
        write!(file, "[{now}][ 83]{}\r\n", round_end(4)).unwrap();
        source.catch_up(&mut markers);
        let data = markers.plugin_log().unwrap().snapshot_plugin_data(0.0, 60.0, false).unwrap();
        assert_eq!(data.markers[0].label_override.as_deref(), Some("Round 5 end"));
        assert!((4.0..30.0).contains(&data.markers[0].t_s), "{}", data.markers[0].t_s);
    }
}
