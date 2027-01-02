//! Worker plugins that ship with Clipline. They run in the same sandbox as
//! installed ones, but need no approval and are on by default.

use std::collections::BTreeMap;

use clipline_plugin_protocol::{HostPresentationCapabilities, PluginTrust, WorkerPluginManifest};

use crate::game_plugins::WorkerPluginPackage;
use crate::plugin_assets::PluginAssetPolicy;

pub(crate) fn packages() -> Vec<WorkerPluginPackage> {
    vec![package(
        include_str!("../plugins/valorant/clipline-plugin.json"),
        include_str!("../plugins/valorant/transform.js"),
    )]
}

fn package(manifest_json: &str, bundle_js: &str) -> WorkerPluginPackage {
    let id = serde_json::from_str::<serde_json::Value>(manifest_json)
        .ok()
        .and_then(|manifest| manifest["id"].as_str().map(str::to_owned))
        .expect("a bundled plugin has an id");
    let trust = PluginTrust::BundledFirstParty;
    let manifest = WorkerPluginManifest::from_json(
        manifest_json,
        trust,
        &HostPresentationCapabilities::for_first_party(&id),
    )
    .unwrap_or_else(|error| panic!("bundled plugin {id} is invalid: {error}"));
    WorkerPluginPackage {
        manifest,
        bundle_js: bundle_js.into(),
        trust,
        asset_policy: PluginAssetPolicy::bundled(BTreeMap::new(), [])
            .expect("a policy without assets is valid"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boa_engine::{Context, Source};
    use clipline_events::{MarkerLog, PluginDataV1, PluginLogOp, PluginProducerMeta};
    use clipline_plugin_protocol::StepOutputOp;
    use serde_json::json;

    /// `[2027.01.02-09.35.03:503]` in Unix milliseconds.
    const LOGGED_MS: i64 = 1_798_882_503_503;
    const LIVE: &str = "LogShooterGameState: Warning: Gameplay started at local time 30.062500 (server time 30.292187)";
    const BUY: &str = "LogShooterGameState: Warning: Gameplay started at local time 0.007812 (server time 0.000000)";
    const JETT: &str = "LogPlayerController: Warning: [77476] ClientRestart_Implementation('Wushu_PC_C_2147428336') - AcknowledgePawn('Wushu_PC_C_2147428336') - PrevPawn('None')";

    fn loaded(map: &str, mode: &str) -> String {
        format!("LogMapLoadModel: Update: [Map Name: {map} | Changed: FALSE] [Local World: TRUE | Changed: FALSE] [Match Setup: TRUE | Changed: TRUE] [Map Ready: FALSE | Changed: FALSE] [Map Complete: FALSE | Changed: FALSE] [URL: 10.0.0.1:7390/Game/Maps/{map}/{map}?Name=Player One ?SubjectBase64=MWQy?game=/Game/GameModes/{mode}/{mode}GameMode.{mode}GameMode_C#eden]")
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

    fn logged(entry: &str) -> String {
        format!("[2027.01.02-09.35.03:503][ 83]{entry}")
    }

    /// The VALORANT plugin in a 1000-second recording.
    struct Valorant {
        js: Context,
        log: MarkerLog,
        matches: Vec<&'static str>,
    }

    impl Valorant {
        fn new() -> Self {
            let package = packages().remove(0);
            let mut js = Context::default();
            js.eval(Source::from_bytes(&package.bundle_js)).unwrap();
            js.eval(Source::from_bytes("var plugin = createPlugin({}); var state = plugin.init();")).unwrap();
            let mut log = MarkerLog::new();
            log.set_plugin_producer(PluginProducerMeta {
                game_key: package.manifest.game_key,
                game_name: package.manifest.game_name,
                producer_id: package.manifest.id,
                producer_version: package.manifest.version,
            });
            Self { js, log, matches: Vec::new() }
        }

        fn step(&mut self, event: serde_json::Value, t_s: f64) {
            let meta = json!({ "obs_recording_s": t_s, "now_unix_ms": LOGGED_MS });
            let result = self
                .js
                .eval(Source::from_bytes(&format!(
                    "var result = plugin.step(JSON.parse(JSON.stringify(state)), {event}, {meta}); state = result.state; JSON.stringify(result.outputs)"
                )))
                .unwrap();
            let json = result.as_string().unwrap().to_std_string_escaped();
            let outputs: Vec<StepOutputOp> = serde_json::from_str(&json).unwrap();
            let ops: Vec<_> = outputs.into_iter().map(StepOutputOp::into_log_op).collect();
            self.matches.extend(ops.iter().filter_map(|op| match op {
                PluginLogOp::StartMatch => Some("start"),
                PluginLogOp::EndMatch => Some("end"),
                _ => None,
            }));
            self.log.plugin_log_mut().unwrap().apply_ops(&ops, t_s, t_s, 5.0);
        }

        fn lines(mut self, lines: &[(f64, &str)]) -> Self {
            for (t_s, entry) in lines {
                self.step(json!({ "lines": [logged(entry)] }), *t_s);
            }
            self
        }

        fn data(&self) -> PluginDataV1 {
            self.log.plugin_log().unwrap().snapshot_plugin_data(0.0, 1000.0, false).expect("plugin data")
        }
    }

    /// What a recording saves that starts in a match.
    fn recorded(lines: &[(f64, &str)]) -> PluginDataV1 {
        Valorant::new().lines(&[(0.5, &flow("InGame"))]).lines(lines).data()
    }

    fn labels(data: &PluginDataV1) -> Vec<(f64, &str)> {
        data.markers
            .iter()
            .map(|m| (m.t_s, m.label_override.as_deref().or(m.actor.as_deref()).unwrap()))
            .collect()
    }

    #[test]
    fn valorant_gets_rounds_spikes_map_and_agent() {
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
    fn valorant_reports_matches_but_no_menus_or_loading() {
        let played = Valorant::new().lines(&[
            (1.0, &flow("MainMenu")),
            (2.0, &flow("Pregame")),
            (3.0, &flow("TransitionToInGame")),
            (4.0, &loaded("Triad", "Bomb")),
        ]);
        assert_eq!(played.matches, ["end"], "it says once that no match is running");
        let played = played.lines(&[
            (5.0, &flow("InGame")),
            // Back into the same match.
            (6.0, &flow("TransitionToInGame")),
            (7.0, &flow("InGame")),
            (8.0, "LogGameFlowStateManager: [PlatformTime: 9.1] Reconcile called with the current state: MainMenu."),
            (900.0, &flow("TransitionToMainMenu")),
            (901.0, &flow("MainMenu")),
            (950.0, &flow("InGame")),
        ]);
        assert_eq!(played.matches, ["end", "start", "end", "start"]);
        // Nothing decisive yet.
        assert!(Valorant::new().lines(&[(1.0, &round_end(2)), (2.0, &flow("TransitionToInGame"))]).matches.is_empty());
    }

    #[test]
    fn valorant_knows_a_match_that_was_running_already() {
        let mut joined = Valorant::new();
        // In file order, and the newest of each kind only.
        let state: Vec<_> = [loaded("Duality", "Bomb"), flow("InGame"), round_end(6), JETT.into()]
            .iter()
            .map(|entry| logged(entry))
            .collect();
        joined.step(json!({ "lines": [], "state_lines": state }), 1.0);
        assert_eq!(joined.matches, ["start"]);
        let joined = joined.lines(&[(30.0, LIVE), (31.0, &spike("Wushu_PC_C_2147428336"))]);
        let data = joined.data();
        assert_eq!(labels(&data), [(30.0, "Round 8"), (31.0, "Jett")]);
        assert!(data.markers[1].involves_local_player);
        let card = data.card.unwrap();
        assert_eq!((card.title.as_str(), card.subtitle.as_deref()), ("Bind", Some("Jett")));
    }

    #[test]
    fn valorant_ignores_what_an_earlier_match_left_in_the_log() {
        let mut menu = Valorant::new();
        let state = [round_end(12), loaded("Duality", "Bomb"), flow("MainMenu")].map(|entry| logged(&entry));
        menu.step(json!({ "lines": [], "state_lines": state }), 1.0);
        assert_eq!(menu.matches, ["end"]);

        // That round is from the match before.
        let joined = joining(&[flow("InGame"), round_end(12), flow("MainMenu"), loaded("Triad", "Bomb"), flow("InGame")]);
        assert_eq!(labels(&joined.lines(&[(30.0, LIVE)]).data()), [(30.0, "Round 1")]);
    }

    #[test]
    fn valorant_markers_use_the_time_of_their_line() {
        let mut game = Valorant::new().lines(&[(1.0, &flow("InGame"))]);
        let late = logged(LIVE).replace("09.35.03:503", "09.35.04:753");
        let before = logged(&round_end(0)).replace("09.35.03", "09.34.03");
        game.step(json!({ "lines": [before, late] }), 20.0);
        assert_eq!(labels(&game.data()), [(21.25, "Round 2")], "one was logged before the recording");
    }

    #[test]
    fn valorant_round_numbers_follow_the_log_after_rejoining() {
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
    fn valorant_modes_without_rounds_get_no_round_markers() {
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
    fn the_next_valorant_match_starts_over() {
        let data = recorded(&[
            (1.0, &loaded("NPEV2", "NPEV2")),
            (2.0, &flow("TransitionToMainMenu")),
            (3.0, &flow("TransitionToInGame")),
            (4.0, &loaded("Triad", "QuickBomb")),
            (5.0, &flow("InGame")),
            (30.0, LIVE),
        ]);
        assert_eq!(labels(&data), [(30.0, "Round 1")]);
        assert_eq!(data.card.unwrap().title, "Haven");
    }

    /// What the plugin makes of a log when Clipline starts after all of it.
    fn joining(entries: &[String]) -> Valorant {
        use crate::plugin_connectors::log_tail::TailPoller;
        let dir = clipline_test_utils::TestDir::new("clipline-valorant", "state");
        let path = dir.path().join("ShooterGame.log");
        let log: String = entries.iter().map(|entry| logged(entry) + "\r\n").collect();
        std::fs::write(&path, log).unwrap();
        let telemetry = packages().remove(0).manifest.telemetry().unwrap();
        let clipline_plugin_protocol::CanonicalTelemetry::LogFileTail(spec) = telemetry else {
            panic!("VALORANT follows a log")
        };
        let mut poller = TailPoller::new(path, spec, None);
        poller.poll(&mut Default::default()).unwrap();
        let mut game = Valorant::new();
        if let Some((event, _)) = poller.take_state() {
            game.step(serde_json::from_str(&event).unwrap(), 1.0);
        }
        game
    }

    #[test]
    fn valorant_finds_the_running_match_among_similar_lines() {
        let time = "LogGameFlowStateManager: [PlatformTime: 9.1]";
        let into_match = [
            flow("MainMenu"),
            flow("Pregame"),
            flow("TransitionToInGame"),
            loaded("Duality", "Bomb"),
            flow("InGame"),
            format!("{time} Transitioning from TransitionToInGame to InGame"),
            format!("{time} Current state InGame entering from TransitionToInGame"),
            "LogGameFlowStateManager: Reconcile called with the current state: InGame. No action taken.".into(),
            JETT.into(),
            round_end(3),
        ];
        let game = joining(&into_match);
        assert_eq!(game.matches, ["start"]);
        assert_eq!(labels(&game.lines(&[(30.0, LIVE)]).data()), [(30.0, "Round 5")]);

        // Reconnecting to it.
        let reconnecting = [&into_match[..], &[flow("TransitionToInGame")]].concat();
        assert_eq!(joining(&reconnecting).matches, ["start"]);
        let back = joining(&[&reconnecting[..], &[flow("InGame")]].concat());
        assert_eq!(labels(&back.lines(&[(30.0, LIVE)]).data()), [(30.0, "Round 5")]);

        // On the way into the next one.
        for after in [
            vec![flow("TransitionToMainMenu")],
            vec![flow("TransitionToMainMenu"), flow("MainMenu"), flow("Pregame"), flow("TransitionToInGame")],
        ] {
            assert!(joining(&[&into_match[..], &after].concat()).matches.ends_with(&["end"]), "{after:?}");
        }
    }
}
