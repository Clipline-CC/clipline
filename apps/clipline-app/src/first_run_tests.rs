//! Run the actual classic wizard scripts in their HTML load order. In particular,
//! never evaluate the module entrypoint as a classic script. Its declarations
//! would leak into the global scope and mask missing dependencies.
use boa_engine::{Context, Source};
use std::{fs, path::Path};

fn eval(ctx: &mut Context, code: &str) -> String {
    ctx.eval(Source::from_bytes(code))
        .unwrap_or_else(|e| panic!("wizard JS: {e}"))
        .to_string(ctx)
        .unwrap()
        .to_std_string_escaped()
}

fn wizard(scenario: &str, result: &str) -> String {
    let mut ctx = Context::default();
    let html = include_str!("../ui/index.html");
    let markup = serde_json::to_string(html).unwrap();
    eval(&mut ctx, &format!("const markup = {markup};"));
    #[cfg(windows)]
    let defaults = serde_json::to_string(&crate::settings::AppSettings::default()).unwrap();
    #[cfg(not(windows))]
    let defaults = "{}";
    eval(&mut ctx, &format!("const defaults = {defaults};"));
    eval(&mut ctx, include_str!("../tests/fixtures/first-run.js"));
    for tag in html.split("<script src=\"").skip(1) {
        let name = tag.split('"').next().unwrap();
        if name.ends_with("-core.js")
            || name.starts_with("first-run")
            || matches!(
                name,
                "settings.js"
                    | "settings-capture.js"
                    | "settings-ffmpeg-games.js"
                    | "settings-game-plugins.js"
            )
        {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(name);
            let code = fs::read_to_string(path).unwrap();
            ctx.eval(Source::from_bytes(&code))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    let script = format!(
        "(async () => {{ {scenario} }})().then(() => finished = true, e => failure = String(e));"
    );
    eval(&mut ctx, &script);
    ctx.run_jobs().unwrap();
    assert_eq!(eval(&mut ctx, "failure"), "");
    assert_eq!(eval(&mut ctx, "finished"), "true");
    #[cfg(windows)]
    if eval(&mut ctx, "!!submitted") == "true" {
        let json = eval(&mut ctx, "JSON.stringify(submitted)");
        let settings: crate::settings::AppSettings = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("invalid wizard command: {e}\n{json}"));
        settings.validate().expect("wizard produced valid settings");
    }
    eval(&mut ctx, result)
}

#[test]
fn fresh_setup_saves_before_starting_the_recorder() {
    assert_eq!(
        wizard(
            "start(false); await manualReview(); await click('finish');",
            "[field('error').textContent, field('setup').hidden, ...calls].join()"
        ),
        ",true,save_settings,set_recording"
    );
}

#[test]
fn fps_changes_match_the_estimate_review_and_saved_preset() {
    assert_eq!(
        wizard(
            r#"start(false);
            field("resolution").value = "1080p";
            field("quality").value = "1";
            field("fps").value = "3";
            field("fps").input();
            globalThis.estimate = field("replay-label").querySelector("b").textContent;
            await manualReview(); await click("finish");"#,
            r#"[estimate, field("summary-quality").textContent, submitted.fps, submitted.bitrate_mbps].join()"#
        ),
        "~57.2 MB,Balanced (16 Mbps),120,16"
    );
}

#[test]
fn replay_setup_shows_disk_storage_until_recommendations_choose_memory() {
    assert_eq!(
        wizard(
            r#"start(true, { replay_storage: {mode: "disk"} });
            globalThis.before = field("replay-label").querySelector("small").textContent;
            await click("auto-setup"); await click("back");"#,
            r#"[before, field("replay-label").querySelector("small").textContent].join()"#
        ),
        "Replay buffer on disk,Replay RAM ~17.9 MB · 64 MB budget"
    );
}

#[test]
fn recommended_games_match_the_rows_after_back() {
    assert_eq!(
        wizard(
            r#"start(false);
        candidates.push({id_hint:"steam-1", name:"One", exe_name:"one.exe"});
        await click("auto-setup"); await click("back");
        const row = field("detected-games").querySelector("input");
        if (!row.checked) throw Error("game appears unchecked");
        row.checked = false; row.change();
        await click("next"); await click("finish");"#,
            "[submitted.games.custom_games.length, ...calls].join()"
        ),
        "0,detect_installed_games,save_settings,set_recording"
    );
}

#[test]
fn replay_never_starts_recording() {
    assert_eq!(
        wizard(
            "start(true); await manualReview(); await click('finish');",
            "[field('setup').hidden, ...calls].join()"
        ),
        "true,save_settings"
    );
}

#[test]
fn rejected_save_keeps_the_draft_for_one_retry() {
    assert_eq!(
        wizard(
            r#"start(false);
        candidates.push({id_hint:"steam-1", name:"One", exe_name:"one.exe"});
        await click("auto-setup");
        save = () => { throw Error("disk full"); };
        await click("finish");
        if (field("setup").hidden || !field("error").textContent.includes("disk full")
            || customGames.length || calls.includes("set_recording")) throw Error("failed save committed");
        save = s => (submitted = s);
        await click("finish");"#,
            "[submitted.games.custom_games.length, ...calls].join()"
        ),
        "1,detect_installed_games,save_settings,save_settings,set_recording"
    );
}

#[test]
fn replay_preserves_a_region_and_empty_output_list() {
    assert_eq!(
        wizard(
            r#"start(true, {capture_mode:"display_region", audio:{output_enabled:true, playback_sources:[]}});
        await manualReview(); await click("finish");"#,
            "[submitted.capture_mode, submitted.audio.playback_sources.length].join()"
        ),
        "display_region,0"
    );
}

#[test]
fn recommended_replay_preserves_the_window_and_audio_devices() {
    assert_eq!(wizard(
        r#"start(true, {capture_mode:"window_title", window_title:"Match", audio:{
            playback_sources:[{device_id:"A",volume:1},{device_id:"B",volume:0.5}],
            mic_enabled:false, mic_device_id:"usb"
        }});
        audioDevices.inputs = [{id:"usb",name:"USB"}];
        await click("auto-setup"); await click("finish");"#,
        "[submitted.capture_mode, submitted.window_title, submitted.audio.playback_sources.map(s=>s.device_id).join('+'), submitted.audio.mic_enabled, submitted.audio.mic_device_id].join()"
    ), "window_title,Match,A+B,false,usb");
}

#[test]
fn bookmark_conflict_stays_on_basics() {
    assert_eq!(
        wizard(
            r#"start(false); await click("start-setup"); field("hotkey").value="F7"; await click("next");"#,
            "[firstRunStep, !!field('error').textContent, calls.length].join()"
        ),
        "0,true,0"
    );
}

#[test]
fn escape_and_duplicate_finish_cannot_interrupt_a_save() {
    assert_eq!(
        wizard(
            r#"start(true); await manualReview();
        let release;
        save = s => new Promise(resolve => { release = () => resolve(s); });
        const pending = click("finish");
        for (let i=0; !release && i<10; i++) await Promise.resolve();
        field("setup").keydown({key:"Escape", preventDefault(){}});
        const duplicate = finishFirstRunSetup();
        await Promise.resolve();
        if (field("setup").hidden) throw Error("canceled during save");
        release(); await Promise.all([pending, duplicate]);"#,
            "calls.join()"
        ),
        "save_settings"
    );
}

#[test]
fn queued_steam_addition_is_not_duplicated_or_overwritten() {
    assert_eq!(
        wizard(
            r#"start(false);
        candidates.push({id_hint:"steam-1", name:"One", exe_name:"one.exe"});
        await click("auto-setup");
        let unblock;
        const barrier = new Promise(resolve => { unblock = resolve; });
        queueSettingsWrite(async () => {
            await barrier;
            mergeSavedCustomGame({id:"custom-existing", name:"One", exe_name:"one.exe"});
        });
        const finishing = click("finish");
        await Promise.resolve();
        unblock();
        await finishing;"#,
            "submitted.games.custom_games.map(g => g.id).join()"
        ),
        "custom-existing"
    );
}

#[test]
fn steam_executables_are_independently_selectable() {
    assert_eq!(
        wizard(
            r#"start(false);
        for (const name of ["A","B"]) {
            candidates.push({id_hint:"steam-1", name, exe_name:name+".exe", process_path:"C:\\"+name+".exe"});
        }
        await click("start-setup"); await click("next"); await click("next"); await click("detect-games");
        const row = field("detected-games").querySelectorAll("input")[1];
        row.checked = true; row.change();
        await click("next"); await click("finish");"#,
            "submitted.games.custom_games.map(g => g.name).join()"
        ),
        "B"
    );
}

#[test]
fn manual_setup_cannot_interrupt_recommendations() {
    assert_eq!(
        wizard(
            r#"start(false);
        const pending = click("auto-setup");
        if (!field("start-setup").disabled) throw Error("manual setup still enabled");
        field("start-setup").click();
        if (field("intro").hidden) throw Error("entered a second setup");
        await pending;"#,
            "firstRunStep"
        ),
        "3"
    );
}

#[test]
fn fresh_pause_enables_steam_launch_detection() {
    assert_eq!(wizard(
        "start(false); await manualReview(); await click('finish');",
        "[submitted.games.auto_detect, submitted.games.pause_when_no_game, submitted.games.auto_detect_steam_launches].join()"
    ), "true,true,true");
}

#[test]
fn manual_replay_keeps_dormant_pause_preference_but_shows_it_as_off() {
    assert_eq!(
        wizard(
            r#"start(true, {games:{auto_detect:false, pause_when_no_game:true}});
            await manualReview(); await click("finish");"#,
            "[field('summary-pause').textContent, submitted.games.auto_detect, submitted.games.pause_when_no_game, submitted.games.auto_detect_steam_launches].join()"
        ),
        "Off,false,true,false"
    );
}

#[test]
fn enabling_pause_on_replay_turns_detection_back_on() {
    assert_eq!(
        wizard(
            r#"start(true, {games:{auto_detect:false, pause_when_no_game:true}});
            await click("start-setup"); await click("next"); await click("next");
            const pause = field("pause-no-game");
            pause.checked = true; pause.change();
            await click("next"); await click("finish");"#,
            "[submitted.games.auto_detect, submitted.games.pause_when_no_game, submitted.games.auto_detect_steam_launches].join()"
        ),
        "true,true,true"
    );
}

#[test]
fn explicitly_switching_pause_back_off_clears_the_saved_preference() {
    assert_eq!(
        wizard(
            r#"start(true, {games:{auto_detect:false, pause_when_no_game:true}});
            await click("start-setup"); await click("next"); await click("next");
            const pause = field("pause-no-game");
            pause.checked = true; pause.change();
            pause.checked = false; pause.change();
            await click("next"); await click("finish");"#,
            "[submitted.games.auto_detect, submitted.games.pause_when_no_game].join()"
        ),
        "false,false"
    );
}

#[test]
fn recommended_replay_activates_a_dormant_pause_preference() {
    assert_eq!(
        wizard(
            r#"start(true, {games:{auto_detect:false, pause_when_no_game:true}});
            await click("auto-setup"); await click("finish");"#,
            "[submitted.games.auto_detect, submitted.games.pause_when_no_game, submitted.games.auto_detect_steam_launches].join()"
        ),
        "true,true,true"
    );
}

#[test]
fn replay_keeps_unlimited_storage_and_advanced_recording() {
    assert_eq!(wizard(
        r#"start(true, {disk_quota_gb:0, advanced_recording:{
            enabled:true, output_width:1920, output_height:1080, fps:90, bitrate_mbps:18
        }});
        await manualReview(); await click("finish");"#,
        "[submitted.disk_quota_gb, field('summary-quota').textContent, field('summary-fps').textContent, submitted.advanced_recording.fps].join()"
    ), "0,Unlimited,90 FPS,90");
}

#[test]
fn recommended_replay_avoids_reserved_secondary_hotkey() {
    assert_eq!(
        wizard(
            r#"start(true, {hotkey:"F8",hotkey_secondary:"F6"});
        await click("auto-setup"); await click("finish");"#,
            "[submitted.hotkey, submitted.hotkey_secondary].join()"
        ),
        "F8,F6"
    );
}

#[test]
fn catalog_loss_does_not_reenable_an_unchecked_plugin() {
    assert_eq!(
        wizard(
            r#"start(false); await click("start-setup"); await click("next"); await click("next");
        pluginInputs()[0].checked = false; await click("next");
        syncGamePluginCatalog([]); await click("finish");"#,
            "submitted.games.plugins.test.enabled"
        ),
        "false"
    );
}

#[test]
fn recommended_setup_never_enables_unreviewed_plugins_implicitly() {
    assert_eq!(
        wizard(
            r#"start(true, {}, [{id:"local", name:"Local", unreviewed_local:true, default_enabled:false}]);
            await click("auto-setup"); await click("finish");"#,
            "submitted.games.plugins.local.enabled"
        ),
        "false"
    );
}

#[test]
fn manual_replay_keeps_original_levels_when_sliders_round() {
    assert_eq!(
        wizard(
            r#"start(true, {audio:{mic_volume:1.12, playback_sources:[{device_id:"A",volume:0.83}]}});
            await click("start-setup");
            // Simulate the browser snapping the seeded values to the nearest 5%.
            field("mic-volume").value = "1.1";
            field("output-volume").value = "0.85";
            await click("next"); await click("next"); await click("next"); await click("finish");"#,
            "[submitted.audio.mic_volume, submitted.audio.playback_sources[0].volume].join()"
        ),
        "1.12,0.83"
    );
}

#[test]
fn replay_keeps_an_explicit_volume_edit() {
    assert_eq!(
        wizard(
            r#"start(true); await click("start-setup"); await click("next");
            field("mic-volume").value = "0.6"; field("mic-volume").input();
            await click("next"); await click("next"); await click("finish");"#,
            "submitted.audio.mic_volume"
        ),
        "0.6"
    );
}
